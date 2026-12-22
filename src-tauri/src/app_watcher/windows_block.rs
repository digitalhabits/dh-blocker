//! Explicit Windows blocklists. The sweep owns all timers and refreshes the
//! process and window snapshots before acting. Allow mode never enters here.
use super::{block_window_app_pid, is_block_window, BlockWindowTraits, POSTQUIT_GRACE};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND, LPARAM, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, ShowWindowAsync, GWL_EXSTYLE, GWL_STYLE,
    GW_OWNER, SW_MINIMIZE, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

const VERIFY: Duration = Duration::from_millis(500);
const RETRY: Duration = Duration::from_secs(1);

/// A window through which an explicitly blocked app can be used.
pub(super) struct BlockWindow {
    hwnd: HWND,
    /// Process that owns the HWND: ApplicationFrameHost.exe for Store apps.
    window_pid: u32,
    /// Process the window belongs to as far as the user is concerned.
    app_pid: u32,
    iconic: bool,
}

pub(super) fn collect_block_windows() -> Vec<BlockWindow> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let windows = &mut *(lparam.0 as *mut Vec<BlockWindow>);
        if is_target(hwnd) {
            let window_pid = window_pid(hwnd);
            let class = class_name(hwnd);
            let core_pid = if class == "ApplicationFrameWindow" {
                core_window_pid(hwnd, window_pid)
            } else {
                None
            };
            if let Some(app_pid) = block_window_app_pid(window_pid, &class, core_pid) {
                windows.push(BlockWindow {
                    hwnd,
                    window_pid,
                    app_pid,
                    iconic: IsIconic(hwnd).as_bool(),
                });
            }
        }
        BOOL(1)
    }
    let mut windows = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(collect),
            LPARAM(&mut windows as *mut Vec<BlockWindow> as isize),
        );
    }
    windows
}

unsafe fn is_target(hwnd: HWND) -> bool {
    if !IsWindowVisible(hwnd).as_bool() || super::is_windows_cloaked_window(hwnd) {
        return false;
    }
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect).is_err() {
        return false; // The window is already gone.
    }
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
    is_block_window(BlockWindowTraits {
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
        iconic: IsIconic(hwnd).as_bool(),
        covered_by_owner: owner != HWND::default()
            && !IsIconic(owner).as_bool()
            && is_target(owner),
        tool_or_noactivate: ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0,
        caption_or_taskbar: style & WS_CAPTION.0 == WS_CAPTION.0
            || ex_style & WS_EX_APPWINDOW.0 != 0,
    })
}

unsafe fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    pid
}

unsafe fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = GetClassNameW(hwnd, &mut buf).max(0) as usize;
    String::from_utf16_lossy(&buf[..len])
}

/// The app inside a Store-style frame, if its CoreWindow is attached.
unsafe fn core_window_pid(frame: HWND, frame_pid: u32) -> Option<u32> {
    struct Search {
        frame_pid: u32,
        found: Option<u32>,
    }
    unsafe extern "system" fn visit(child: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam.0 as *mut Search);
        let pid = window_pid(child);
        if pid != 0 && pid != search.frame_pid && class_name(child) == "Windows.UI.Core.CoreWindow"
        {
            search.found = Some(pid);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search {
        frame_pid,
        found: None,
    };
    let _ = EnumChildWindows(
        Some(frame),
        Some(visit),
        LPARAM(&mut search as *mut Search as isize),
    );
    search.found
}

#[derive(Debug)]
pub(super) enum Stage {
    Watching,
    Verifying(Instant),
    Grace(Instant, Taskkill),
    Forced(Instant, Taskkill),
    Retry(Instant),
}

#[derive(Debug, PartialEq)]
enum Action {
    Watch,
    Minimize,
    Wait,
    Close,
    Force,
    Terminate,
}

impl Stage {
    pub(super) fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Watching => None,
            Self::Verifying(at) | Self::Grace(at, _) | Self::Forced(at, _) | Self::Retry(at) => {
                Some(*at)
            }
        }
    }

    fn action(&self, now: Instant, accessible: bool, denied: bool) -> Action {
        // No regular window (including a tray-only process) is not evidence
        // of a failed minimize. Keep watching for a window without killing
        // background helpers. A fresh snapshot can also cancel escalation.
        if !accessible {
            return Action::Watch;
        }
        if !denied && self.deadline().is_some_and(|at| now < at) {
            return Action::Wait;
        }
        match self {
            Self::Watching => Action::Minimize,
            Self::Verifying(_) => Action::Close,
            Self::Grace(..) => Action::Force,
            Self::Forced(..) | Self::Retry(_) => Action::Terminate,
        }
    }

    pub(super) fn advance(&mut self, process: &sysinfo::Process, windows: &[BlockWindow]) {
        let pid = process.pid().as_u32();
        // iconic comes from IsIconic in this sweep's EnumWindows callback.
        // Confirm ownership again before using a possibly recycled HWND.
        let targets = || {
            windows.iter().filter(|w| {
                w.app_pid == pid && !w.iconic && unsafe { window_pid(w.hwnd) } == w.window_pid
            })
        };
        let denied = match self {
            Self::Grace(_, cmd) | Self::Forced(_, cmd) => cmd.denied(),
            _ => false,
        };
        *self = match self.action(Instant::now(), targets().next().is_some(), denied) {
            Action::Watch => Self::Watching,
            Action::Minimize => {
                let mut refused = false;
                for w in targets() {
                    if !unsafe { ShowWindowAsync(w.hwnd, SW_MINIMIZE) }.as_bool() {
                        refused |= std::io::Error::last_os_error().raw_os_error()
                            == Some(ERROR_ACCESS_DENIED.0 as i32);
                    }
                }
                if refused {
                    Self::close(pid)
                } else {
                    Self::Verifying(Instant::now() + VERIFY)
                }
            }
            Action::Close => Self::close(pid),
            Action::Force => Self::Forced(Instant::now() + VERIFY, Taskkill::start(pid, true)),
            Action::Terminate => {
                let success = terminate_matching_process(process);
                log::debug!("app_watcher: TerminateProcess pid={pid} requested={success}");
                Self::Retry(Instant::now() + RETRY)
            }
            Action::Wait => return,
        }
    }

    fn close(pid: u32) -> Self {
        Self::Grace(Instant::now() + POSTQUIT_GRACE, Taskkill::start(pid, false))
    }
}

// Don't block all other PIDs while taskkill waits on an unresponsive app.
// Cancel outstanding commands when a policy changes or their deadline passes.
#[derive(Debug)]
pub(super) struct Taskkill(Option<Child>);

impl Taskkill {
    fn start(pid: u32, force: bool) -> Self {
        let mut command = crate::windows_process::hidden_command("taskkill");
        command.args(["/PID", &pid.to_string()]);
        if force {
            command.arg("/F");
        }
        log::debug!("app_watcher: taskkill pid={pid} force={force}");
        Self(
            command
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| log::warn!("app_watcher: taskkill pid={pid}: {e}"))
                .ok(),
        )
    }

    fn denied(&mut self) -> bool {
        let Some(child) = self.0.as_mut() else {
            return false;
        };
        let Ok(Some(status)) = child.try_wait() else {
            return false;
        };
        self.0 = None;
        // Never infer access denial from a generic failure or localized text.
        // Preserve the save grace unless we actually get ERROR_ACCESS_DENIED.
        status.code() == Some(ERROR_ACCESS_DENIED.0 as i32)
    }
}
impl Drop for Taskkill {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
        }
    }
}

/// taskkill /F can fail even when Windows grants
/// PROCESS_TERMINATE. Use only the caller's existing rights. Recheck the
/// image on the same handle we terminate so a recycled PID cannot redirect
/// this fallback to a different executable. Skip it if identity is unknown.
fn terminate_matching_process(proc_: &sysinfo::Process) -> bool {
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };

    let Some(expected) = proc_.exe() else {
        return false;
    };
    unsafe {
        let Ok(handle) = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            proc_.pid().as_u32(),
        ) else {
            return false;
        };
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let same_image = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
            && std::path::Path::new(&std::ffi::OsString::from_wide(&buf[..len as usize]))
                == expected;
        let killed = same_image && TerminateProcess(handle, 1).is_ok();
        let _ = CloseHandle(handle);
        killed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Run with an interactive desktop and a local build of the WinForms
    // fixture (see testing.md). Only ever act on the spawned child's PID.
    #[test]
    #[ignore = "requires a Windows desktop and the hosted WinForms probe"]
    fn windows_block_desktop() {
        use windows::Win32::UI::WindowsAndMessaging::SW_RESTORE;
        let binary = std::path::PathBuf::from(
            std::env::var_os("DH_WINDOWS_PROBE").expect("set DH_WINDOWS_PROBE"),
        );
        struct Fixture(Child);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        for mode in ["normal", "resist", "stubborn"] {
            let directory = binary
                .parent()
                .unwrap()
                .join(format!("{mode}-{}", std::process::id()));
            std::fs::create_dir(&directory).unwrap();
            let mut command = std::process::Command::new(&binary);
            command.arg(&directory).args(["Windows blocker test", mode]);
            if mode != "normal" {
                command.arg("--resist-minimize");
            }
            let mut child = Fixture(command.spawn().unwrap());
            let pid = child.0.id();
            let mut system = sysinfo::System::new();
            let id = sysinfo::Pid::from_u32(pid);
            system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[id]), true);
            let process = system.process(id).unwrap();
            let mut stage = Stage::Watching;
            let start = Instant::now();
            let mut restores = 0;
            let mut close_at = None;
            let mut force_at = None;
            loop {
                assert!(
                    start.elapsed() < Duration::from_secs(18),
                    "{mode} timed out in {stage:?}"
                );
                std::thread::sleep(Duration::from_millis(50));
                if let Some(exit) = child.0.try_wait().unwrap() {
                    assert_ne!(mode, "normal");
                    assert!(directory.join("polite-quit").exists());
                    assert!(close_at.is_some());
                    assert_eq!(mode == "stubborn", force_at.is_some());
                    assert_eq!(exit.success(), mode == "resist");
                    break;
                }
                let windows = collect_block_windows();
                let Some(window) = windows.iter().find(|w| w.app_pid == pid) else {
                    continue;
                };
                stage.advance(process, &windows);
                match &stage {
                    Stage::Watching if window.iconic && mode == "normal" => {
                        if restores == 1 {
                            break;
                        }
                        assert!(unsafe { ShowWindowAsync(window.hwnd, SW_RESTORE) }.as_bool());
                        restores += 1;
                        std::thread::sleep(Duration::from_millis(250));
                        assert!(!unsafe {
                            windows::Win32::UI::WindowsAndMessaging::IsIconic(window.hwnd)
                        }
                        .as_bool());
                    }
                    Stage::Grace(..) => {
                        assert!(start.elapsed() >= VERIFY);
                        close_at.get_or_insert_with(Instant::now);
                    }
                    Stage::Forced(..) => {
                        assert!(
                            close_at.unwrap().elapsed()
                                >= POSTQUIT_GRACE - Duration::from_millis(100)
                        );
                        force_at.get_or_insert_with(Instant::now);
                    }
                    Stage::Retry(..) => panic!("unexpected direct termination of ordinary fixture"),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn deadlines_and_denial_control_escalation() {
        let start = Instant::now();
        assert_eq!(Stage::Watching.action(start, true, false), Action::Minimize);
        for (stage, ms, next) in [
            (Stage::Verifying(start + VERIFY), 500, Action::Close),
            (
                Stage::Grace(start + POSTQUIT_GRACE, Taskkill(None)),
                10000,
                Action::Force,
            ),
            (
                Stage::Forced(start + VERIFY, Taskkill(None)),
                500,
                Action::Terminate,
            ),
            (Stage::Retry(start + RETRY), 1000, Action::Terminate),
        ] {
            let at = start + Duration::from_millis(ms);
            assert_eq!(
                stage.action(at - Duration::from_millis(1), true, false),
                Action::Wait
            );
            assert_eq!(stage.action(at, true, false), next);
            assert_eq!(stage.action(at, false, false), Action::Watch);
            assert_eq!(stage.action(start, true, true), next);
        }
    }
    #[test]
    fn direct_termination_closes_only_the_disposable_child() {
        // Keep an owned process alive long enough to inspect its image. Never
        // select an existing process by name, even on a developer's desktop.
        let mut child = crate::windows_process::hidden_command("ping.exe")
            .args(["-n", "10", "127.0.0.1"])
            .spawn()
            .unwrap();
        let pid = sysinfo::Pid::from_u32(child.id());
        let mut system = sysinfo::System::new();
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        let process = system.process(pid).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        assert!(terminate_matching_process(process));
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }
}

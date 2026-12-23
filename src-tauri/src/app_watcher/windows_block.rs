//! Explicit Windows blocklists. The sweep owns all timers and refreshes the
//! process and window snapshots before acting. Allow mode never enters here.
use super::minimize_attempts::MinimizeAttempts;
use super::{
    block_window_app_pid, is_block_window, process_matches_blocked, responsible_pid,
    BlockWindowTraits, ProcessLink, POSTQUIT_GRACE,
};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND, LPARAM, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetWindowPos, ShowWindowAsync,
    GWL_EXSTYLE, GWL_STYLE, GW_OWNER, HWND_NOTOPMOST, HWND_TOPMOST, SWP_ASYNCWINDOWPOS,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_MINIMIZE, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

/// How long a forced taskkill gets before we terminate the process ourselves.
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

/// Block windows, each assigned to the blocked process that answers for it.
pub(super) fn block_windows(sys: &sysinfo::System, blocked: &[String]) -> Vec<BlockWindow> {
    let mut windows = collect_block_windows();
    for w in &mut windows {
        w.app_pid = responsible_pid(w.app_pid, |pid| {
            let process = sys.process(sysinfo::Pid::from_u32(pid))?;
            let name = process.name().to_string_lossy();
            Some(ProcessLink {
                parent: process.parent().map(sysinfo::Pid::as_u32),
                started: process.start_time(),
                exe: process.exe(),
                blocked: !super::is_protected_process(&name, process.pid())
                    && blocked
                        .iter()
                        .any(|label| process_matches_blocked(label, &name, process.exe())),
            })
        });
    }
    windows
}

fn collect_block_windows() -> Vec<BlockWindow> {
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
        // Another app's window is not minimized by this block, so it covers
        // nothing even while it is open.
        covered_by_owner: owner != HWND::default()
            && window_pid(owner) == window_pid(hwnd)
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

/// Enforcement of one blocked process: minimize every window it answers for,
/// and close it only while a window on which that failed is still open.
#[derive(Debug, Default)]
pub(super) struct Enforcement {
    attempts: MinimizeAttempts,
    stage: Stage,
}

#[derive(Debug, Default)]
enum Stage {
    #[default]
    Minimizing,
    Grace(Instant, Taskkill),
    Forced(Instant, Taskkill),
    Retry(Instant),
}

#[derive(Debug, PartialEq)]
enum Action {
    Minimize,
    Wait,
    Close,
    Force,
    Terminate,
}

impl Stage {
    fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Minimizing => None,
            Self::Grace(at, _) | Self::Forced(at, _) | Self::Retry(at) => Some(*at),
        }
    }

    /// `stuck`: a window on which minimizing failed is still open.
    fn action(&self, now: Instant, stuck: bool, denied: bool) -> Action {
        // No such window (including a tray-only process) is not evidence of a
        // failed minimize. A fresh snapshot can also cancel escalation, and a
        // window that opened since then is minimized first like any other.
        if !stuck {
            return Action::Minimize;
        }
        if !denied && self.deadline().is_some_and(|at| now < at) {
            return Action::Wait;
        }
        match self {
            Self::Minimizing => Action::Close,
            Self::Grace(..) => Action::Force,
            Self::Forced(..) | Self::Retry(_) => Action::Terminate,
        }
    }
}

impl Enforcement {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.stage.deadline().or_else(|| self.attempts.deadline())
    }

    /// No open window and no timer: only a window appearing can change that.
    pub(super) fn is_idle(&self) -> bool {
        self.deadline().is_none()
    }

    /// `warned`: the user was told to save their work in this app.
    pub(super) fn advance(
        &mut self,
        process: &sysinfo::Process,
        windows: &[BlockWindow],
        warned: bool,
    ) {
        let pid = process.pid().as_u32();
        let now = Instant::now();
        // iconic comes from IsIconic in this sweep's EnumWindows callback.
        // Confirm ownership again before using a possibly recycled HWND.
        let open: Vec<isize> = windows
            .iter()
            .filter(|w| {
                w.app_pid == pid && !w.iconic && unsafe { window_pid(w.hwnd) } == w.window_pid
            })
            .map(|w| w.hwnd.0 as isize)
            .collect();
        self.attempts.observe(&open, now);
        let denied = match &mut self.stage {
            Stage::Grace(_, cmd) | Stage::Forced(_, cmd) => cmd.denied(),
            _ => false,
        };
        let stuck = self.attempts.stuck(&open, now);
        self.stage = match self.stage.action(now, !stuck.is_empty(), denied) {
            Action::Minimize => {
                for hwnd in self.attempts.take_due(&open, now) {
                    if !unsafe { ShowWindowAsync(HWND(hwnd as _), SW_MINIMIZE) }.as_bool()
                        && std::io::Error::last_os_error().raw_os_error()
                            == Some(ERROR_ACCESS_DENIED.0 as i32)
                    {
                        self.attempts.refused(hwnd);
                    }
                }
                let refused = self.attempts.stuck(&open, now);
                if refused.is_empty() {
                    Stage::Minimizing
                } else {
                    Self::close(pid, &refused, warned)
                }
            }
            Action::Close => Self::close(pid, &stuck, warned),
            Action::Force => Stage::Forced(now + VERIFY, Taskkill::start(pid, true)),
            Action::Terminate => {
                let success = terminate_matching_process(process);
                log::debug!("app_watcher: TerminateProcess pid={pid} requested={success}");
                Stage::Retry(now + RETRY)
            }
            Action::Wait => return,
        }
    }

    fn close(pid: u32, stuck: &[isize], warned: bool) -> Stage {
        // A save prompt opens above its app, so an app behind another window
        // would ask where nobody can see it and be ended 10 s later. Only
        // after a warning: an app opened mid-block is not brought forward.
        if warned {
            for &hwnd in stuck {
                raise_without_focus(HWND(hwnd as _));
            }
        }
        Stage::Grace(Instant::now() + POSTQUIT_GRACE, Taskkill::start(pid, false))
    }
}

/// Put a window above the others. Asynchronous on purpose: the app may be
/// hung, and activating it the way the macOS path does would then stall the
/// watcher and every other block with it. A background process may not raise a
/// window with HWND_TOP, so make it topmost and take that back at once.
fn raise_without_focus(hwnd: HWND) {
    unsafe {
        if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 {
            return;
        }
        for position in [HWND_TOPMOST, HWND_NOTOPMOST] {
            let _ = SetWindowPos(
                hwnd,
                Some(position),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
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

/// taskkill /F can fail even when Windows grants PROCESS_TERMINATE. Use only
/// the caller's existing rights. Check the start time on the same handle we
/// terminate, so a recycled PID cannot redirect this to another process. Not
/// the executable path: sysinfo cuts it off at MAX_PATH, and Windows can spell
/// one path in two ways. Skip it if the start time is unknown.
fn terminate_matching_process(proc_: &sysinfo::Process) -> bool {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_TERMINATE,
    };

    unsafe {
        let Ok(handle) = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            proc_.pid().as_u32(),
        ) else {
            return false;
        };
        let mut created = FILETIME::default();
        let (mut exit, mut kernel, mut user) = Default::default();
        let same_process = GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user)
            .is_ok()
            && unix_seconds(created.dwHighDateTime, created.dwLowDateTime)
                == Some(proc_.start_time());
        let killed = same_process && TerminateProcess(handle, 1).is_ok();
        let _ = CloseHandle(handle);
        killed
    }
}

/// A FILETIME (100 ns steps since 1601) in the whole seconds sysinfo reports.
fn unix_seconds(high: u32, low: u32) -> Option<u64> {
    let ticks = (u64::from(high) << 32) | u64::from(low);
    (ticks / 10_000_000).checked_sub(11_644_473_600)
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
        for mode in ["normal", "busy", "resist", "delayed", "stubborn"] {
            let directory = binary
                .parent()
                .unwrap()
                .join(format!("{mode}-{}", std::process::id()));
            std::fs::create_dir(&directory).unwrap();
            let mut command = std::process::Command::new(&binary);
            command.arg(&directory).args(["Windows blocker test", mode]);
            if ["resist", "stubborn"].contains(&mode) {
                command.arg("--resist-minimize");
            }
            let mut child = Fixture(command.spawn().unwrap());
            let pid = child.0.id();
            let mut system = sysinfo::System::new();
            let id = sysinfo::Pid::from_u32(pid);
            system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[id]), true);
            let process = system.process(id).unwrap();
            let mut enforcement = Enforcement::default();
            let start = Instant::now();
            let mut restores = 0;
            let mut close_at = None;
            let mut force_at = None;
            loop {
                assert!(
                    start.elapsed() < Duration::from_secs(18),
                    "{mode} timed out in {:?}",
                    enforcement.stage
                );
                std::thread::sleep(Duration::from_millis(50));
                if let Some(exit) = child.0.try_wait().unwrap() {
                    assert!(!["normal", "busy"].contains(&mode), "{mode} was closed");
                    assert!(directory.join("polite-quit").exists());
                    assert!(close_at.is_some());
                    assert_eq!(mode == "stubborn", force_at.is_some());
                    assert_eq!(exit.success(), mode != "stubborn");
                    break;
                }
                let windows = collect_block_windows();
                let Some(window) = windows.iter().find(|w| w.app_pid == pid) else {
                    continue;
                };
                let iconic = window.iconic;
                let hwnd = window.hwnd;
                enforcement.advance(process, &windows, false);
                match &enforcement.stage {
                    Stage::Minimizing if iconic && ["normal", "busy"].contains(&mode) => {
                        if restores == 1 {
                            break;
                        }
                        assert!(unsafe { ShowWindowAsync(hwnd, SW_RESTORE) }.as_bool());
                        restores += 1;
                        std::thread::sleep(Duration::from_millis(250));
                        assert!(!unsafe {
                            windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd)
                        }
                        .as_bool());
                    }
                    Stage::Grace(..) => {
                        assert!(["resist", "delayed", "stubborn"].contains(&mode), "{mode}");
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
        assert_eq!(Stage::Minimizing.action(start, true, false), Action::Close);
        for (stage, ms, next) in [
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
            assert_eq!(stage.action(at, false, false), Action::Minimize);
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

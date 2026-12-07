//! Calm Shield fallback for desktop allow mode + allowlist-validated app
//! switching.
//!
//! Normally allow mode hides (macOS) or minimizes (Windows) non-allowed apps
//! without showing any full-screen surface. When an app cannot be hidden
//! (macOS native full-screen Spaces, Windows elevated/UIPI apps, or a stubborn
//! window that keeps re-activating) and remains frontmost past
//! [`SHIELD_TRIGGER_DELAY`], this module raises a calm dark shield over the
//! display(s) offering only clickable chips to switch to allowed apps or
//! return to the desktop.
//!
//! Failure direction: if the shield window cannot be created, enforcement does
//! not escalate to `SIGKILL`; hiding keeps retrying. When focus leaves the
//! non-allowed app or the allow session ends/pauses, the shield is destroyed
//! unconditionally so it can never stay stuck on screen.
//!
//! Security/product invariant: `activate_allowed_app` validates the requested
//! label against the currently active effective allowlist (minus any active
//! blocklist) on disk — neither the shield nor the floating indicator can
//! launch or focus a disallowed app, and neither exposes unblock/pause controls.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder,
};

use crate::native_host;

pub const SHIELD_LABEL: &str = "allow-shield";
const AUX_PREFIX: &str = "allow-shield-aux-";

/// How long a non-allowed app must remain frontmost after our hide/minimize
/// attempt before we conclude OS hiding did not clear it and raise the Calm
/// Shield. Long enough for normal `[NSRunningApplication hide]` / `SW_MINIMIZE`
/// focus handoffs to settle; short enough that full-screen Spaces get covered
/// promptly.
pub const SHIELD_TRIGGER_DELAY: Duration = Duration::from_millis(350);

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ShieldAppItem {
    pub label: String,
    pub display_name: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ShieldPayload {
    pub app_name: String,
    pub space_names: Vec<String>,
    pub allowed_apps: Vec<ShieldAppItem>,
    pub language: Option<String>,
}

/// Pure trigger state machine for deciding when a frontmost non-allowed app
/// has resisted hiding long enough to raise the Calm Shield.
#[derive(Debug, Default)]
pub(crate) struct ShieldTracker {
    pending: Option<(u32, Instant)>,
    active_pid: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShieldDecision {
    /// Hide is still settling; do not raise or dismiss yet.
    Wait,
    /// The same non-allowed PID is still frontmost past the delay — show/update shield.
    Show,
    /// Focus moved away from non-allowed apps or allow mode ended — dismiss shield.
    Dismiss,
}

impl ShieldTracker {
    pub(crate) fn on_frontmost_non_allowed(&mut self, pid: u32, now: Instant) -> ShieldDecision {
        if self.active_pid == Some(pid) {
            return ShieldDecision::Show;
        }
        match self.pending {
            Some((pending_pid, since)) if pending_pid == pid => {
                if now.saturating_duration_since(since) >= SHIELD_TRIGGER_DELAY {
                    self.active_pid = Some(pid);
                    ShieldDecision::Show
                } else {
                    ShieldDecision::Wait
                }
            }
            _ => {
                self.pending = Some((pid, now));
                if self.active_pid.is_some() {
                    // Another non-allowed app took frontmost while shield was already up;
                    // keep shield active and switch attribution smoothly.
                    self.active_pid = Some(pid);
                    ShieldDecision::Show
                } else {
                    ShieldDecision::Wait
                }
            }
        }
    }

    pub(crate) fn on_clear(&mut self) -> ShieldDecision {
        let was_active = self.active_pid.is_some();
        self.pending = None;
        self.active_pid = None;
        if was_active {
            ShieldDecision::Dismiss
        } else {
            ShieldDecision::Wait
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active_pid.is_some()
    }
}

#[derive(Default)]
struct ShieldRuntime {
    tracker: ShieldTracker,
    aux_labels: Vec<String>,
    last_payload: Option<ShieldPayload>,
}

static SHIELD_STATE: OnceLock<Mutex<ShieldRuntime>> = OnceLock::new();

fn runtime() -> &'static Mutex<ShieldRuntime> {
    SHIELD_STATE.get_or_init(|| Mutex::new(ShieldRuntime::default()))
}

/// True while the Calm Shield is currently displayed.
pub fn is_shield_active() -> bool {
    runtime()
        .lock()
        .map(|g| g.tracker.is_active())
        .unwrap_or(false)
}

/// Record that `pid` (display label `app_name`) is frontmost and non-allowed
/// right after `sweep_allowlist` attempted to hide/minimize it.
pub fn note_frontmost_non_allowed(app: Option<&AppHandle>, pid: u32, app_name: &str) {
    if cfg!(feature = "e2e-webdriver") {
        return;
    }
    let Some(app) = app else {
        return;
    };
    let decision = match runtime().lock() {
        Ok(mut g) => g.tracker.on_frontmost_non_allowed(pid, Instant::now()),
        Err(_) => return,
    };
    if decision == ShieldDecision::Show {
        let path = crate::commands::canonical_data_path_static();
        if let Some(payload) = build_shield_payload(&path, app_name) {
            show_or_update_shield(app, payload);
        }
    }
}

/// Clear pending/active shield state and destroy any visible shield windows.
/// Called whenever allow mode ends/pauses or focus moves to an allowed/protected app.
pub fn clear(app: Option<&AppHandle>) {
    let decision = match runtime().lock() {
        Ok(mut g) => {
            g.last_payload = None;
            g.tracker.on_clear()
        }
        Err(_) => return,
    };
    if decision == ShieldDecision::Dismiss {
        if let Some(app) = app {
            hide_shield_windows(app);
        }
    }
}

/// Immediately dismiss the shield (e.g. after the user chose an allowed app
/// chip or "Return to desktop"). Resets the tracker cleanly.
pub fn dismiss(app: &AppHandle) {
    if let Ok(mut g) = runtime().lock() {
        g.tracker.on_clear();
        g.last_payload = None;
    }
    hide_shield_windows(app);
}

/// Pure snapshot of effective allowed apps + active allow-space names for the
/// shield UI and for validating `activate_allowed_app`.
pub(crate) fn effective_allowlist_apps(
    path: &Path,
) -> Option<(Vec<String>, Vec<String>, Option<String>)> {
    let data = crate::data_cache::read(path)?;
    let settings = &data["settings"];
    let (_blocked_sites, blocks) = native_host::derive_payload(path);
    let mut names = BTreeSet::new();
    let mut apps = BTreeSet::new();
    let mut blocked_apps = BTreeSet::new();
    for block in &blocks {
        if native_host::blocklist_mode_is_allowlist(&block.mode) {
            if !block.apps.is_empty() {
                names.extend(block.name.iter().cloned());
                apps.extend(block.apps.iter().cloned());
            }
        } else {
            blocked_apps.extend(block.apps.iter().map(|a| a.to_ascii_lowercase()));
        }
    }
    if apps.is_empty() {
        return None;
    }
    apps.retain(|app| !blocked_apps.contains(&app.to_ascii_lowercase()));
    let language = settings["language"].as_str().map(String::from);
    Some((
        names.into_iter().collect(),
        apps.into_iter().collect(),
        language,
    ))
}

fn build_shield_payload(path: &Path, app_name: &str) -> Option<ShieldPayload> {
    let (space_names, allowed_apps, language) = effective_allowlist_apps(path)?;
    let allowed_apps = allowed_apps
        .into_iter()
        .map(|label| ShieldAppItem {
            display_name: display_name_for_app_label(&label),
            label,
        })
        .collect();
    Some(ShieldPayload {
        app_name: app_name.to_string(),
        space_names,
        allowed_apps,
        language,
    })
}

#[cfg(target_os = "macos")]
fn display_name_for_app_label(label: &str) -> String {
    find_macos_app_bundle(label)
        .and_then(|path| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| label.to_string())
}

#[cfg(not(target_os = "macos"))]
fn display_name_for_app_label(label: &str) -> String {
    label.to_string()
}

/// Validate that `requested` is explicitly permitted by the active effective
/// allowlist at `path` (and not overridden by an active blocklist).
pub(crate) fn allowed_app_is_permitted(path: &Path, requested: &str) -> Option<String> {
    let trimmed = requested.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (_names, allowed_apps, _lang) = effective_allowlist_apps(path)?;
    allowed_apps
        .into_iter()
        .find(|app| app.eq_ignore_ascii_case(trimmed))
}

fn monitor_logical_size(monitor: &tauri::Monitor) -> LogicalSize<f64> {
    let scale = monitor.scale_factor();
    let size = monitor.size();
    LogicalSize::new(size.width as f64 / scale, size.height as f64 / scale)
}

fn show_or_update_shield(app: &AppHandle, payload: ShieldPayload) {
    let exists = app.get_webview_window(SHIELD_LABEL).is_some();
    if !exists {
        if let Err(e) = create_shield_windows(app) {
            log::warn!("allow_shield: failed to create shield window: {e}");
            return;
        }
    }
    if let Ok(mut g) = runtime().lock() {
        g.last_payload = Some(payload.clone());
    }
    if let Some(win) = app.get_webview_window(SHIELD_LABEL) {
        let _ = win.emit_to(SHIELD_LABEL, "allow-shield", payload);
    }
    if exists {
        show_shield_windows(app);
    }
}

fn create_shield_windows(app: &AppHandle) -> tauri::Result<()> {
    let primary = app.primary_monitor()?;
    let mut builder = WebviewWindowBuilder::new(
        app,
        SHIELD_LABEL,
        WebviewUrl::App("allow-shield.html".into()),
    )
    .title("Digital Habits: Blocker")
    .decorations(false)
    .resizable(false)
    .visible(false)
    .focused(false)
    .accept_first_mouse(true)
    .always_on_top(true)
    .visible_on_all_workspaces(true)
    .skip_taskbar(true);

    let primary_pos = primary.as_ref().map(|m| *m.position());
    if let Some(m) = &primary {
        let size = monitor_logical_size(m);
        let pos = m.position().to_logical::<f64>(m.scale_factor());
        builder = builder
            .inner_size(size.width, size.height)
            .position(pos.x, pos.y);
    } else {
        builder = builder.inner_size(1440.0, 900.0).center();
    }

    let window = builder.build()?;
    if let Some(pos) = primary_pos {
        let _ = window.set_position(PhysicalPosition::new(pos.x, pos.y));
    }

    #[cfg(target_os = "macos")]
    configure_macos_shield_panel(&window);
    #[cfg(not(target_os = "macos"))]
    let _ = window.show();

    // Cover secondary monitors with matching calm dark panels.
    let mut aux_labels = Vec::new();
    if let Ok(monitors) = window.available_monitors() {
        for (idx, monitor) in monitors.iter().enumerate() {
            let pos = monitor.position();
            if primary_pos.is_some_and(|p| p.x == pos.x && p.y == pos.y) {
                continue;
            }
            let label = format!("{AUX_PREFIX}{idx}");
            let size = monitor_logical_size(monitor);
            let url = WebviewUrl::External("about:blank".parse().unwrap());
            let aux = WebviewWindowBuilder::new(app, &label, url)
                .title("")
                .decorations(false)
                .resizable(false)
                .focused(false)
                .always_on_top(true)
                .visible_on_all_workspaces(true)
                .skip_taskbar(true)
                .inner_size(size.width, size.height)
                .position(pos.x as f64, pos.y as f64)
                .initialization_script(
                    "window.addEventListener('DOMContentLoaded', () => { document.documentElement.style.background = '#0f172a'; document.body.style.margin = '0'; document.body.style.background = '#0f172a'; });",
                )
                .build();
            if let Ok(aux_win) = aux {
                let _ = aux_win.set_position(PhysicalPosition::new(pos.x, pos.y));
                #[cfg(target_os = "macos")]
                configure_macos_shield_panel(&aux_win);
                aux_labels.push(label);
            }
        }
    }

    if let Ok(mut g) = runtime().lock() {
        g.aux_labels = aux_labels;
    }

    Ok(())
}

/// Convert the shield window into a non-activating NSPanel that joins all
/// Spaces (including native macOS full-screen Spaces) and floats above them
/// without activating the main Digital Habits: Blocker window.
#[cfg(target_os = "macos")]
fn configure_macos_shield_panel(window: &tauri::WebviewWindow) {
    use tauri_nspanel::{
        objc2_app_kit::NSWindowStyleMask, CollectionBehavior, PanelLevel, WebviewWindowExt,
    };

    let target = window.clone();
    let _ = window.run_on_main_thread(move || match target.to_panel::<crate::AllowShieldPanel>() {
        Ok(panel) => {
            panel.set_style_mask(NSWindowStyleMask::NonactivatingPanel);
            panel.set_level(PanelLevel::Floating.value());
            panel.set_collection_behavior(
                CollectionBehavior::new()
                    .can_join_all_spaces()
                    .stationary()
                    .full_screen_auxiliary()
                    .ignores_cycle()
                    .into(),
            );
            panel.order_front_regardless();
        }
        Err(e) => {
            log::warn!("allow_shield: failed to convert window to AllowShieldPanel: {e:?}");
        }
    });
}

fn shield_window_labels() -> Vec<String> {
    let mut labels = vec![SHIELD_LABEL.to_string()];
    if let Ok(g) = runtime().lock() {
        labels.extend(g.aux_labels.iter().cloned());
    }
    labels
}

fn show_shield_windows(app: &AppHandle) {
    let labels = shield_window_labels();
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::ManagerExt;

        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            for label in labels {
                if let Ok(panel) = handle.get_webview_panel(&label) {
                    panel.order_front_regardless();
                } else if let Some(win) = handle.get_webview_window(&label) {
                    let _ = win.show();
                }
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        for label in labels {
            if let Some(win) = app.get_webview_window(&label) {
                let _ = win.show();
            }
        }
    }
}

/// Hide (never destroy) the Calm Shield windows. Destroying a window that has
/// been swizzled into an `NSPanel` via `tauri_nspanel::to_panel` (especially
/// from inside an IPC command invoked by that window) triggers an uncaught
/// AppKit/ObjC exception during event-loop teardown.
fn hide_shield_windows(app: &AppHandle) {
    let labels = shield_window_labels();
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::ManagerExt;

        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            for label in labels {
                if let Ok(panel) = handle.get_webview_panel(&label) {
                    panel.hide();
                } else if let Some(win) = handle.get_webview_window(&label) {
                    let _ = win.hide();
                }
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        for label in labels {
            if let Some(win) = app.get_webview_window(&label) {
                let _ = win.hide();
            }
        }
    }
}

/// Return the latest payload to a freshly mounted `allow-shield` webview so
/// the first paint doesn't wait for the next watcher tick.
#[tauri::command]
pub fn get_allow_shield_state() -> Option<ShieldPayload> {
    runtime().lock().ok().and_then(|g| g.last_payload.clone())
}

/// Focus (or launch, on macOS) an app that is permitted by the currently active
/// effective allowlist. Rejects any app not on the effective allowlist.
///
/// Deliberately does NOT unconditionally hide the Calm Shield here: on macOS
/// (and Windows), once the OS actually switches focus to the allowed app,
/// `sweep_allowlist` observes the new frontmost app and auto-dismisses the
/// shield cleanly. If switching fails, the shield stays up rather than
/// uncovering the disallowed app.
#[tauri::command]
pub fn activate_allowed_app(_app: AppHandle, app_label: String) -> Result<bool, String> {
    let path = crate::commands::canonical_data_path_static();
    let Some(canonical_label) = allowed_app_is_permitted(&path, &app_label) else {
        return Err("App is not permitted by an active allow-mode focus space".into());
    };
    Ok(activate_app_by_label(&canonical_label))
}

/// Leave the Calm Shield by focusing Finder / desktop (macOS) or shell
/// desktop (Windows), moving the user cleanly off any full-screen Space.
/// Auto-dismiss happens once macOS/Windows actually switches foreground focus.
#[tauri::command]
pub fn return_to_desktop_from_shield(_app: AppHandle) -> Result<(), String> {
    focus_desktop_platform();
    Ok(())
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn activate_app_by_label(label: &str) -> bool {
    use cocoa::base::{id, BOOL, YES};
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    // 1. Check running applications first so apps installed outside standard
    //    /Applications directories (or dev builds) still resolve their bundle.
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    let mut matched_bundle: Option<std::path::PathBuf> = None;
    unsafe {
        if let Some(ws_class) = Class::get("NSWorkspace") {
            let ws: id = msg_send![ws_class, sharedWorkspace];
            let apps: id = msg_send![ws, runningApplications];
            if !apps.is_null() {
                let count: usize = msg_send![apps, count];
                for i in 0..count {
                    let app: id = msg_send![apps, objectAtIndex: i];
                    if app.is_null() {
                        continue;
                    }
                    let terminated: BOOL = msg_send![app, isTerminated];
                    if terminated == YES {
                        continue;
                    }
                    let policy: i64 = msg_send![app, activationPolicy];
                    if policy != 0 {
                        continue;
                    }
                    let raw_pid: i32 = msg_send![app, processIdentifier];
                    if raw_pid <= 0 {
                        continue;
                    }
                    let name: id = msg_send![app, localizedName];
                    if name.is_null() {
                        continue;
                    }
                    let cstr: *const i8 = msg_send![name, UTF8String];
                    if cstr.is_null() {
                        continue;
                    }
                    let name_str = std::ffi::CStr::from_ptr(cstr)
                        .to_string_lossy()
                        .into_owned();
                    let pid = sysinfo::Pid::from_u32(raw_pid as u32);
                    let proc_exe = sys.process(pid).and_then(|p| p.exe());
                    let app_path = crate::app_watcher::ns_running_app_path(app);
                    if crate::app_watcher::process_matches_app_label(label, &name_str, proc_exe)
                        || app_path.as_deref().is_some_and(|exe| {
                            crate::app_watcher::process_matches_app_label(
                                label,
                                &name_str,
                                Some(exe),
                            )
                        })
                    {
                        let _: BOOL = msg_send![app, unhide];
                        let bundle_url: id = msg_send![app, bundleURL];
                        if !bundle_url.is_null() {
                            let path: id = msg_send![bundle_url, path];
                            if !path.is_null() {
                                let p: *const i8 = msg_send![path, UTF8String];
                                if !p.is_null() {
                                    matched_bundle = Some(std::path::PathBuf::from(
                                        std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned(),
                                    ));
                                }
                            }
                        }
                        break;
                    }
                }
            }
        }
    }

    // 2. Launch / activate via LaunchServices (`open -a <bundle>`). On macOS
    //    14+, `-[NSRunningApplication activateWithOptions:]` from a background
    //    or non-activating panel is silently ignored and does not leave a
    //    full-screen Space; `open -a` reliably switches Spaces and activates.
    if let Some(bundle_path) = matched_bundle.or_else(|| find_macos_app_bundle(label)) {
        return std::process::Command::new("open")
            .arg("-a")
            .arg(&bundle_path)
            .status()
            .is_ok_and(|s| s.success());
    }

    false
}

#[cfg(target_os = "macos")]
fn find_macos_app_bundle(label: &str) -> Option<std::path::PathBuf> {
    let mut dirs = vec![
        std::path::PathBuf::from("/Applications"),
        std::path::PathBuf::from("/System/Applications"),
        std::path::PathBuf::from("/System/Applications/Utilities"),
    ];
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join("Applications"));
    }
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("app") {
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if stem.eq_ignore_ascii_case(label) {
                return Some(path);
            }
            if let Ok(plist::Value::Dictionary(dict)) =
                plist::Value::from_file(path.join("Contents/Info.plist"))
            {
                if dict
                    .get("CFBundleExecutable")
                    .and_then(|v| v.as_string())
                    .is_some_and(|exec| exec.eq_ignore_ascii_case(label))
                {
                    return Some(path);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn focus_desktop_platform() {
    // LaunchServices `open -b com.apple.finder` reliably switches macOS off a
    // full-screen Space onto the desktop Space even from a non-activating panel.
    let _ = std::process::Command::new("open")
        .args(["-b", "com.apple.finder"])
        .status();
}

#[cfg(target_os = "windows")]
fn activate_app_by_label(label: &str) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    use windows::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, ShowWindowAsync, SW_RESTORE,
    };

    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    for (pid, proc_) in sys.processes() {
        let name = proc_.name().to_string_lossy();
        if crate::app_watcher::process_matches_app_label(label, &name, proc_.exe()) {
            if let Some(hwnd) = crate::app_watcher::first_user_facing_hwnd_for_pid(pid.as_u32()) {
                unsafe {
                    let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
                return true;
            }
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn focus_desktop_platform() {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, SetForegroundWindow};

    unsafe {
        let shell = GetShellWindow();
        if shell != HWND::default() {
            let _ = SetForegroundWindow(shell);
        }
    }
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn activate_app_by_label(_label: &str) -> bool {
    false
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn focus_desktop_platform() {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shield_tracker_waits_for_hide_then_triggers_and_auto_dismisses() {
        let mut tracker = ShieldTracker::default();
        let t0 = Instant::now();

        // First sighting starts the settle delay — do not flash the shield yet.
        assert_eq!(
            tracker.on_frontmost_non_allowed(42, t0),
            ShieldDecision::Wait
        );
        assert!(!tracker.is_active());

        // Still inside the settle window.
        assert_eq!(
            tracker
                .on_frontmost_non_allowed(42, t0 + SHIELD_TRIGGER_DELAY - Duration::from_millis(1)),
            ShieldDecision::Wait
        );
        assert!(!tracker.is_active());

        // Same PID still frontmost once delay elapses -> raise shield.
        assert_eq!(
            tracker.on_frontmost_non_allowed(42, t0 + SHIELD_TRIGGER_DELAY),
            ShieldDecision::Show
        );
        assert!(tracker.is_active());

        // Subsequent ticks keep shield active.
        assert_eq!(
            tracker.on_frontmost_non_allowed(42, t0 + Duration::from_secs(2)),
            ShieldDecision::Show
        );

        // Moving focus away dismisses immediately and idempotently.
        assert_eq!(tracker.on_clear(), ShieldDecision::Dismiss);
        assert!(!tracker.is_active());
        assert_eq!(tracker.on_clear(), ShieldDecision::Wait);
    }

    #[test]
    fn shield_tracker_resets_timer_when_a_different_pid_takes_frontmost_before_trigger() {
        let mut tracker = ShieldTracker::default();
        let t0 = Instant::now();

        assert_eq!(
            tracker.on_frontmost_non_allowed(10, t0),
            ShieldDecision::Wait
        );
        assert_eq!(
            tracker.on_frontmost_non_allowed(20, t0 + Duration::from_millis(200)),
            ShieldDecision::Wait
        );
        // 350ms after t0 is only 150ms after PID 20 took frontmost -> still waiting.
        assert_eq!(
            tracker.on_frontmost_non_allowed(20, t0 + SHIELD_TRIGGER_DELAY),
            ShieldDecision::Wait
        );
        assert_eq!(
            tracker.on_frontmost_non_allowed(
                20,
                t0 + Duration::from_millis(200) + SHIELD_TRIGGER_DELAY
            ),
            ShieldDecision::Show
        );
    }

    #[test]
    fn allowed_app_validation_only_permits_effective_allowlist_entries() {
        let path = std::env::temp_dir().join(format!("allow-shield-{}.json", std::process::id()));
        let data = json!({
            "settings": {"eulaAcceptedRevision": 1, "language": "en"},
            "blocklists": [
                {"id": "a", "name": "Planner", "mode": "allowlist", "apps": ["digital-habits-planner", "Notes", "Slack"]},
                {"id": "b", "name": "No Chat", "mode": "blocklist", "apps": ["slack"]}
            ],
            "activeBlocks": [
                {"blocklistId": "a", "endTime": 9999999999999u64},
                {"blocklistId": "b", "endTime": 9999999999999u64}
            ]
        });
        std::fs::write(&path, data.to_string()).unwrap();
        crate::data_cache::invalidate(&path);

        // Permitted allowlist entries (case-insensitive lookup returns stored label).
        assert_eq!(
            allowed_app_is_permitted(&path, "DIGITAL-HABITS-PLANNER").as_deref(),
            Some("digital-habits-planner")
        );
        assert_eq!(
            allowed_app_is_permitted(&path, "Notes").as_deref(),
            Some("Notes")
        );
        // Overlapping explicit blocklist wins -> rejected.
        assert_eq!(allowed_app_is_permitted(&path, "Slack"), None);
        // Unlisted app -> rejected.
        assert_eq!(allowed_app_is_permitted(&path, "Safari"), None);
        assert_eq!(allowed_app_is_permitted(&path, "   "), None);

        std::fs::remove_file(path).unwrap();
    }
}

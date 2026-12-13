//! Calm Shield fallback for desktop allow mode.
//!
//! Normally allow mode hides (macOS) or minimizes (Windows) non-allowed apps
//! without showing any full-screen surface. When an app cannot be hidden
//! (macOS native full-screen Spaces, Windows elevated/UIPI apps, or a stubborn
//! window that keeps re-activating) and remains frontmost past
//! [`SHIELD_TRIGGER_DELAY`], this module raises a cover over the display(s)
//! that says the app is blocked, styled like the website block page, with a
//! single "Return to desktop" button.
//!
//! Failure direction: the cover is the only thing standing between the user
//! and an app that cannot be hidden, so nothing optional may stop it from
//! appearing. Its text falls back to a plain sentence when the saved data
//! cannot be read, and a show that did not take is retried on every sweep
//! instead of being remembered as done. If the window cannot be created at
//! all, enforcement does not escalate to `SIGKILL`; hiding and showing keep
//! retrying. When focus leaves the non-allowed app or the allow session
//! ends/pauses, the shield is hidden unconditionally so it can never stay
//! stuck on screen.
//!
//! Product invariant: neither the shield nor the floating indicator exposes
//! pause, stop, unblock, or arbitrary app-launching controls.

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
pub const SHIELD_TRIGGER_DELAY: Duration = Duration::from_millis(150);

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ShieldPayload {
    pub app_name: String,
    pub space_names: Vec<String>,
    pub emoji: Option<String>,
    pub language: Option<String>,
    pub theme: Option<String>,
    /// Set when a classroom, not the user's own focus space, hides the app.
    pub classroom: Option<ShieldClassroom>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ShieldClassroom {
    pub name: String,
    pub ends_at: u64,
    /// True when the classroom blocks this app by name; false when it allows
    /// only some apps and this is not one of them.
    pub blocks_app: bool,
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
    /// Newly triggered (or switched to a different disallowed PID) — show/update shield.
    Show,
    /// Already showing for this exact PID — no redraw or disk scan needed.
    Keep,
    /// Focus moved away from non-allowed apps or allow mode ended — dismiss shield.
    Dismiss,
}

impl ShieldTracker {
    pub(crate) fn on_frontmost_non_allowed(
        &mut self,
        pid: u32,
        now: Instant,
        immediate: bool,
    ) -> ShieldDecision {
        if self.active_pid == Some(pid) {
            return ShieldDecision::Keep;
        }
        if immediate {
            self.pending = Some((pid, now));
            self.active_pid = Some(pid);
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
                if self.active_pid.take().is_some() {
                    // Another non-allowed app took frontmost while the cover
                    // was up for a different one. This app has only just been
                    // asked to hide and probably will, so take the cover down
                    // and give it the same settle window as any other app.
                    // Keeping the cover up would drag it onto the desktop.
                    ShieldDecision::Dismiss
                } else {
                    ShieldDecision::Wait
                }
            }
        }
    }

    /// The show that `Show` asked for did not happen. Forget that the cover
    /// is up, so the next sweep asks again instead of answering `Keep` for a
    /// cover nobody sees. The settle window stays served: the app has already
    /// had its chance to hide, so the retry is immediate.
    pub(crate) fn on_show_failed(&mut self) {
        self.active_pid = None;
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

    pub(crate) fn is_pending(&self) -> bool {
        self.pending.is_some() && self.active_pid.is_none()
    }

    pub(crate) fn active_pid(&self) -> Option<u32> {
        self.active_pid
    }
}

#[derive(Default)]
struct ShieldRuntime {
    tracker: ShieldTracker,
    aux_labels: Vec<String>,
    last_payload: Option<ShieldPayload>,
    /// Short hold set by "Return to desktop" on macOS so the shield stays over
    /// the sliding full-screen Space until macOS finishes its ~400 ms Space
    /// transition (otherwise `didActivateApplication(Finder)` hides the shield
    /// mid-slide and briefly flashes the disallowed app underneath).
    hold_until: Option<Instant>,
    /// Consecutive sweeps that found the cover wanted but not on screen;
    /// only there to keep the warning from repeating three times a second.
    missing_sweeps: u32,
    /// True from the first request to show the windows until they are hidden.
    /// Lets the idle sweep skip hiding windows that were never shown.
    maybe_shown: bool,
}

static SHIELD_STATE: OnceLock<Mutex<ShieldRuntime>> = OnceLock::new();

fn runtime() -> &'static Mutex<ShieldRuntime> {
    SHIELD_STATE.get_or_init(|| Mutex::new(ShieldRuntime::default()))
}

/// True while the Calm Shield is currently displayed (or holding through a
/// macOS Space-slide transition).
pub fn is_shield_active() -> bool {
    runtime()
        .lock()
        .map(|g| g.tracker.is_active())
        .unwrap_or(false)
}

/// True while a frontmost non-allowed app is inside its settle window waiting
/// to see whether OS hiding cleared it.
pub fn is_shield_pending() -> bool {
    runtime()
        .lock()
        .map(|g| g.tracker.is_pending())
        .unwrap_or(false)
}

/// True when the Calm Shield is already displayed for `pid`.
pub fn is_shield_active_for_pid(pid: u32) -> bool {
    runtime()
        .lock()
        .map(|g| g.tracker.active_pid() == Some(pid))
        .unwrap_or(false)
}

/// Pre-create the hidden Calm Shield window(s) as soon as allow mode is active
/// so the first swipe into a full-screen Space raises the panel with zero
/// WebView cold-start lag. Safe and idempotent to call repeatedly.
pub fn prewarm(app: Option<&AppHandle>) {
    if cfg!(feature = "e2e-webdriver") {
        return;
    }
    let Some(app) = app else {
        return;
    };
    if app.get_webview_window(SHIELD_LABEL).is_some() {
        return;
    }
    if let Err(e) = create_shield_windows(app, false) {
        log::warn!("allow_shield: prewarm failed: {e}");
    }
}

/// Record that `pid` (display label `app_name`) is frontmost and non-allowed.
/// When `immediate` is `true` (e.g. a native macOS full-screen Space that
/// `-[NSRunningApplication hide]` cannot hide), raises the shield with zero
/// settle delay.
pub fn note_frontmost_non_allowed(
    app: Option<&AppHandle>,
    pid: u32,
    app_name: &str,
    immediate: bool,
    named: bool,
) {
    if cfg!(feature = "e2e-webdriver") {
        return;
    }
    let Some(app) = app else {
        return;
    };
    let decision = match runtime().lock() {
        Ok(mut g) => {
            // A non-allowed app is frontmost again, so a "Return to desktop"
            // hold has nothing left to protect.
            g.hold_until = None;
            g.tracker
                .on_frontmost_non_allowed(pid, Instant::now(), immediate)
        }
        Err(_) => return,
    };
    if decision == ShieldDecision::Dismiss {
        hide_shield_windows(app);
        return;
    }
    // `Keep` means the tracker believes the cover is up. Believing is not
    // enough: check the window, and show it again if it is not there.
    let missing = decision == ShieldDecision::Keep && !shield_window_visible(app);
    if decision == ShieldDecision::Show || missing {
        let path = crate::commands::canonical_data_path_static();
        let shown = show_or_update_shield(app, build_shield_payload(&path, app_name, named));
        if let Ok(mut g) = runtime().lock() {
            if !shown {
                g.tracker.on_show_failed();
            }
            if missing || !shown {
                g.missing_sweeps += 1;
                if g.missing_sweeps % 20 == 1 {
                    log::warn!(
                        "allow_shield: cover for '{app_name}' was not on screen; showing it again (attempt {})",
                        g.missing_sweeps
                    );
                }
            }
        }
    } else if decision == ShieldDecision::Keep {
        if let Ok(mut g) = runtime().lock() {
            g.missing_sweeps = 0;
        }
    }
}

/// True when the primary cover window exists and is on screen.
fn shield_window_visible(app: &AppHandle) -> bool {
    app.get_webview_window(SHIELD_LABEL)
        .is_some_and(|win| win.is_visible().unwrap_or(false))
}

/// Clear pending/active shield state and hide any visible shield windows.
/// Called whenever focus moves to an allowed/protected app while allow mode
/// stays active (respects any active macOS Space-slide hold).
pub fn clear(app: Option<&AppHandle>) {
    clear_inner(app, false);
}

/// Immediately clear and hide the shield, ignoring any Space-slide hold
/// (used when the allow session itself pauses, ends, or stops).
pub fn clear_immediately(app: Option<&AppHandle>) {
    clear_inner(app, true);
}

fn clear_inner(app: Option<&AppHandle>, ignore_hold: bool) {
    let now = Instant::now();
    let decision = match runtime().lock() {
        Ok(mut g) => {
            if !ignore_hold && g.hold_until.is_some_and(|until| now < until) {
                return;
            }
            g.hold_until = None;
            g.last_payload = None;
            g.missing_sweeps = 0;
            // Idle sweeps come through here every couple of seconds; only
            // touch the windows if a show was ever asked for.
            if g.tracker.on_clear() == ShieldDecision::Dismiss || g.maybe_shown {
                ShieldDecision::Dismiss
            } else {
                ShieldDecision::Wait
            }
        }
        Err(_) => return,
    };
    if decision == ShieldDecision::Dismiss {
        if let Some(app) = app {
            hide_shield_windows(app);
        }
    }
}

/// What the cover says: the app's name, plus the allow spaces behind the
/// block and the user's language and theme when the saved data gives them.
/// Never fails — unreadable data leaves those empty and the page falls back
/// to a plain sentence, because a cover without detail still covers.
///
/// `named` is true when the app is hidden because something names it. Only
/// a classroom names apps to hide, so with a classroom running that makes
/// the classroom the reason.
pub(crate) fn build_shield_payload(path: &Path, app_name: &str, named: bool) -> ShieldPayload {
    let mut payload = ShieldPayload {
        app_name: app_name.to_string(),
        space_names: Vec::new(),
        emoji: None,
        language: None,
        theme: None,
        classroom: None,
    };
    let Some(data) = crate::data_cache::read(path) else {
        return payload;
    };
    let settings = &data["settings"];
    payload.language = settings["language"].as_str().map(String::from);
    payload.theme = settings["themeMode"].as_str().map(String::from);

    // A classroom that allows only some apps replaces the user's own app
    // lists while it runs (`native_host::desired_classroom_apps`), and one
    // that blocks apps hides the ones it names. Either way the cover speaks
    // about the lesson, not about a focus space.
    #[cfg(feature = "classroom")]
    if let Some(room) =
        crate::classroom_policy::active_room(path, crate::classroom_policy::clock_ms())
            .filter(|room| named || (room.is_allowlist() && !room.apps.is_empty()))
    {
        payload.classroom = Some(ShieldClassroom {
            name: room.name,
            ends_at: room.ends_at,
            blocks_app: named,
        });
        return payload;
    }
    #[cfg(not(feature = "classroom"))]
    let _ = named;

    let (_blocked_sites, blocks) = native_host::derive_payload(path);
    let mut names = BTreeSet::new();
    for block in &blocks {
        if !native_host::blocklist_mode_is_allowlist(&block.mode) || block.apps.is_empty() {
            continue;
        }
        names.extend(block.name.iter().cloned());
        if payload.emoji.is_none() {
            payload.emoji = block
                .emoji
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
        }
    }
    payload.space_names = names.into_iter().collect();
    payload
}

/// A cover the user can close is a cover the user can bypass. Alt+F4 on
/// Windows would otherwise destroy it, and leave its windows on the other
/// monitors with nothing tracking them.
fn refuse_to_close(window: &tauri::WebviewWindow) {
    window.on_window_event(|event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
        }
    });
}

fn monitor_logical_size(monitor: &tauri::Monitor) -> LogicalSize<f64> {
    let scale = monitor.scale_factor();
    let size = monitor.size();
    LogicalSize::new(size.width as f64 / scale, size.height as f64 / scale)
}

/// Returns false when there is no cover window to show, so the caller can
/// tell the tracker the show did not happen.
fn show_or_update_shield(app: &AppHandle, payload: ShieldPayload) -> bool {
    let exists = app.get_webview_window(SHIELD_LABEL).is_some();
    // Stored before the window can exist: a page that loads the moment it is
    // created asks for this, and must not find it empty.
    if let Ok(mut g) = runtime().lock() {
        g.last_payload = Some(payload.clone());
        g.maybe_shown = true;
    }
    if !exists {
        if let Err(e) = create_shield_windows(app, true) {
            log::warn!("allow_shield: failed to create shield window: {e}");
            return false;
        }
    }
    if let Some(win) = app.get_webview_window(SHIELD_LABEL) {
        let _ = win.emit_to(SHIELD_LABEL, "allow-shield", payload);
    }
    if exists {
        show_shield_windows(app);
    }
    true
}

fn create_shield_windows(app: &AppHandle, show_immediately: bool) -> tauri::Result<()> {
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
    .skip_taskbar(true);
    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.visible_on_all_workspaces(true);
    }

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
    refuse_to_close(&window);
    if let Some(pos) = primary_pos {
        let _ = window.set_position(PhysicalPosition::new(pos.x, pos.y));
    }

    #[cfg(target_os = "macos")]
    configure_macos_shield_panel(&window, show_immediately);
    #[cfg(not(target_os = "macos"))]
    if show_immediately {
        let _ = window.show();
    }

    // Cover secondary monitors with matching calm panels.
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
            #[allow(unused_mut)]
            let mut aux_builder = WebviewWindowBuilder::new(app, &label, url)
                .title("")
                .decorations(false)
                .resizable(false)
                .visible(false)
                .focused(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .inner_size(size.width, size.height)
                .position(pos.x as f64, pos.y as f64)
                .initialization_script(
                    "window.addEventListener('DOMContentLoaded', () => { const dark = window.matchMedia('(prefers-color-scheme: dark)').matches; const bg = dark ? '#14202c' : '#f5f1ea'; document.documentElement.style.background = bg; document.body.style.margin = '0'; document.body.style.background = bg; });",
                );
            #[cfg(not(target_os = "macos"))]
            {
                aux_builder = aux_builder.visible_on_all_workspaces(true);
            }
            let aux = aux_builder.build();
            if let Ok(aux_win) = aux {
                refuse_to_close(&aux_win);
                let _ = aux_win.set_position(PhysicalPosition::new(pos.x, pos.y));
                #[cfg(target_os = "macos")]
                configure_macos_shield_panel(&aux_win, show_immediately);
                #[cfg(not(target_os = "macos"))]
                if show_immediately {
                    let _ = aux_win.show();
                }
                aux_labels.push(label);
            }
        }
    }

    if let Ok(mut g) = runtime().lock() {
        g.aux_labels = aux_labels;
    }

    Ok(())
}

/// Convert the shield window into a non-activating NSPanel scoped to the
/// *single* active Space (`move_to_active_space` + `full_screen_auxiliary`,
/// deliberately NOT `can_join_all_spaces`). That way the shield attaches to
/// the disallowed app's full-screen Space instead of riding back onto the
/// user's Desktop Space when they swipe away.
#[cfg(target_os = "macos")]
fn configure_macos_shield_panel(window: &tauri::WebviewWindow, show_immediately: bool) {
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
                    .move_to_active_space()
                    .full_screen_auxiliary()
                    .ignores_cycle()
                    .into(),
            );
            if show_immediately {
                panel.order_front_regardless();
                if target.label() == SHIELD_LABEL {
                    panel.make_key_window();
                }
            } else {
                panel.hide();
            }
        }
        Err(e) => {
            log::warn!("allow_shield: failed to convert window to AllowShieldPanel: {e:?}");
        }
    });
}

pub(crate) fn shield_window_labels() -> Vec<String> {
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
                    if label == SHIELD_LABEL {
                        panel.make_key_window();
                    }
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

/// Hide (never destroy) the Calm Shield windows on every Space, so the shield
/// never lingers on a full-screen Space you left or in Mission Control.
/// Destroying a window swizzled into an `NSPanel` via `tauri_nspanel::to_panel`
/// triggers an uncaught AppKit/ObjC exception during event-loop teardown.
fn hide_shield_windows(app: &AppHandle) {
    let labels = shield_window_labels();
    if let Ok(mut g) = runtime().lock() {
        g.maybe_shown = false;
    }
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

/// Leave the Calm Shield by focusing Finder / desktop (macOS) or shell
/// desktop (Windows), moving the user cleanly off any full-screen Space.
/// Auto-dismiss happens once macOS/Windows actually switches foreground focus
/// (held briefly on macOS so the shield covers the Space-slide animation).
#[tauri::command]
pub fn return_to_desktop_from_shield() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if let Ok(mut g) = runtime().lock() {
        g.hold_until = Some(Instant::now() + Duration::from_millis(450));
    }
    focus_desktop_platform();
    Ok(())
}

#[cfg(target_os = "macos")]
fn focus_desktop_platform() {
    // LaunchServices `open -b com.apple.finder` reliably switches macOS off a
    // full-screen Space onto the desktop Space even from a non-activating panel.
    // Spawned, not waited on: this runs on the main thread, which must stay
    // free to hide the cover.
    let _ = std::process::Command::new("open")
        .args(["-b", "com.apple.finder"])
        .spawn();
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
            tracker.on_frontmost_non_allowed(42, t0, false),
            ShieldDecision::Wait
        );
        assert!(!tracker.is_active());

        // Still inside the settle window.
        assert_eq!(
            tracker.on_frontmost_non_allowed(
                42,
                t0 + SHIELD_TRIGGER_DELAY - Duration::from_millis(1),
                false
            ),
            ShieldDecision::Wait
        );
        assert!(!tracker.is_active());

        // Same PID still frontmost once delay elapses -> raise shield.
        assert_eq!(
            tracker.on_frontmost_non_allowed(42, t0 + SHIELD_TRIGGER_DELAY, false),
            ShieldDecision::Show
        );
        assert!(tracker.is_active());

        // Subsequent ticks keep shield active without re-scanning/re-emitting.
        assert_eq!(
            tracker.on_frontmost_non_allowed(42, t0 + Duration::from_secs(2), false),
            ShieldDecision::Keep
        );

        // Moving focus away dismisses immediately and idempotently.
        assert_eq!(tracker.on_clear(), ShieldDecision::Dismiss);
        assert!(!tracker.is_active());
        assert_eq!(tracker.on_clear(), ShieldDecision::Wait);

        // Immediate mode (e.g. native macOS full-screen Space) shows with zero delay.
        assert_eq!(
            tracker.on_frontmost_non_allowed(99, t0 + Duration::from_secs(3), true),
            ShieldDecision::Show
        );
        assert!(tracker.is_active());
    }

    #[test]
    fn shield_tracker_resets_timer_when_a_different_pid_takes_frontmost_before_trigger() {
        let mut tracker = ShieldTracker::default();
        let t0 = Instant::now();

        assert_eq!(
            tracker.on_frontmost_non_allowed(10, t0, false),
            ShieldDecision::Wait
        );
        assert_eq!(
            tracker.on_frontmost_non_allowed(20, t0 + Duration::from_millis(200), false),
            ShieldDecision::Wait
        );
        // Not enough time elapsed since PID 20 took frontmost -> still waiting.
        assert_eq!(
            tracker.on_frontmost_non_allowed(
                20,
                t0 + Duration::from_millis(200) + SHIELD_TRIGGER_DELAY - Duration::from_millis(1),
                false
            ),
            ShieldDecision::Wait
        );
        assert_eq!(
            tracker.on_frontmost_non_allowed(
                20,
                t0 + Duration::from_millis(200) + SHIELD_TRIGGER_DELAY,
                false
            ),
            ShieldDecision::Show
        );
    }

    #[test]
    fn a_show_that_did_not_happen_is_asked_for_again() {
        let mut tracker = ShieldTracker::default();
        let t0 = Instant::now();
        assert_eq!(
            tracker.on_frontmost_non_allowed(7, t0, true),
            ShieldDecision::Show
        );
        // The window could not be shown. Without this the tracker answers
        // `Keep` from here on and the app stays uncovered.
        tracker.on_show_failed();
        assert!(!tracker.is_active());
        assert_eq!(
            tracker.on_frontmost_non_allowed(7, t0 + Duration::from_millis(350), true),
            ShieldDecision::Show
        );
    }

    #[test]
    fn a_failed_show_does_not_make_an_app_wait_out_the_settle_window_again() {
        let mut tracker = ShieldTracker::default();
        let t0 = Instant::now();
        assert_eq!(
            tracker.on_frontmost_non_allowed(7, t0, false),
            ShieldDecision::Wait
        );
        assert_eq!(
            tracker.on_frontmost_non_allowed(7, t0 + SHIELD_TRIGGER_DELAY, false),
            ShieldDecision::Show
        );
        tracker.on_show_failed();
        // Still pending, so the watcher keeps its fast cadence, and the very
        // next sweep asks again.
        assert!(tracker.is_pending());
        assert_eq!(
            tracker.on_frontmost_non_allowed(
                7,
                t0 + SHIELD_TRIGGER_DELAY + Duration::from_millis(1),
                false
            ),
            ShieldDecision::Show
        );
    }

    #[test]
    fn moving_from_a_covered_app_to_one_that_can_hide_takes_the_cover_down() {
        let mut tracker = ShieldTracker::default();
        let t0 = Instant::now();
        // A full-screen app is covered at once.
        assert_eq!(
            tracker.on_frontmost_non_allowed(10, t0, true),
            ShieldDecision::Show
        );
        // The user switches to an ordinary non-allowed app, which is being
        // hidden in this same sweep. The cover must not follow it.
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(
            tracker.on_frontmost_non_allowed(20, t1, false),
            ShieldDecision::Dismiss
        );
        assert!(!tracker.is_active());
        // If it is still there after the settle window, it gets covered.
        assert_eq!(
            tracker.on_frontmost_non_allowed(20, t1 + SHIELD_TRIGGER_DELAY, false),
            ShieldDecision::Show
        );
        // Another full-screen app is still covered with no delay.
        assert_eq!(
            tracker.on_frontmost_non_allowed(30, t1 + Duration::from_secs(1), true),
            ShieldDecision::Show
        );
    }

    fn payload_for(tag: &str, data: Option<serde_json::Value>) -> ShieldPayload {
        let path =
            std::env::temp_dir().join(format!("allow-shield-{tag}-{}.json", std::process::id()));
        match &data {
            Some(data) => std::fs::write(&path, data.to_string()).unwrap(),
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
        crate::data_cache::invalidate(&path);
        let payload = build_shield_payload(&path, "Chess", false);
        let _ = std::fs::remove_file(&path);
        payload
    }

    #[test]
    fn the_cover_names_the_allow_spaces_behind_it() {
        let payload = payload_for(
            "spaces",
            Some(json!({
                "settings": {"eulaAcceptedRevision": 1, "language": "da", "themeMode": "dark"},
                "blocklists": [
                    {"id": "a", "name": "Planner", "emoji": " 📚 ", "mode": "allowlist", "apps": ["Notes"]},
                    {"id": "b", "name": "No Chat", "mode": "blocklist", "apps": ["slack"]},
                    {"id": "c", "name": "Sites only", "mode": "allowlist", "apps": []}
                ],
                "activeBlocks": [
                    {"blocklistId": "a", "endTime": 9999999999999u64},
                    {"blocklistId": "b", "endTime": 9999999999999u64},
                    {"blocklistId": "c", "endTime": 9999999999999u64}
                ]
            })),
        );
        assert_eq!(payload.app_name, "Chess");
        // Only allow spaces that list apps hide apps, so only they are named.
        assert_eq!(payload.space_names, vec!["Planner"]);
        assert_eq!(payload.emoji.as_deref(), Some("📚"));
        assert_eq!(payload.language.as_deref(), Some("da"));
        assert_eq!(payload.theme.as_deref(), Some("dark"));
    }

    #[test]
    fn the_cover_still_has_something_to_show_when_no_space_can_be_named() {
        // Nothing saved that explains the block: the cover used to give up.
        let unexplained = payload_for(
            "unexplained",
            Some(json!({"settings": {"language": "en"}, "blocklists": [], "activeBlocks": []})),
        );
        assert_eq!(unexplained.app_name, "Chess");
        assert!(unexplained.space_names.is_empty());

        // The saved data cannot be read at all.
        let unreadable = payload_for("unreadable", None);
        assert_eq!(unreadable.app_name, "Chess");
        assert!(unreadable.space_names.is_empty() && unreadable.language.is_none());
    }
}

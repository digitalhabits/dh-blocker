//! Cover for a full-screen app in desktop allow mode (macOS only).
//!
//! Allow mode hides non-allowed apps. One case cannot be hidden: an app in a
//! native macOS full-screen Space, which `-[NSRunningApplication hide]` leaves
//! on screen. When such an app is frontmost this module raises a cover over
//! the display(s) that says the app is blocked, styled like the website block
//! page, with a single "Return to desktop" button.
//!
//! Nothing else is covered. An app that merely ignores a hide request is asked
//! again on the next sweep, and Windows has no cover at all: the only windows
//! it cannot minimise belong to elevated apps, which stay usable.
//!
//! Failure direction: the cover is the only thing standing between the user
//! and a full-screen app, so nothing optional may stop it from appearing. Its
//! text falls back to a plain sentence when the saved data cannot be read, and
//! a show that did not take is retried on every sweep instead of being
//! remembered as done. If the window cannot be created at all, enforcement
//! does not escalate to `SIGKILL`; showing keeps retrying. When the frontmost
//! app is no longer a non-allowed full-screen one, or the allow session ends
//! or pauses, the cover is hidden so it can never stay stuck on screen.
//!
//! The cover also keeps the keyboard. It is a panel that takes key focus
//! without activating Blocker, so the covered app stays the active one and
//! macOS hands key focus back to it after, say, one of its menus closes.
//! Typing would then reach an app the user cannot see. The cover takes key
//! focus back when it loses it and on every sweep while it is up.
//!
//! Product invariant: the cover exposes no pause, stop, unblock or
//! app-launching controls.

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

/// Which app the cover is up for, if any. Pure, so the decisions can be
/// tested without a window.
#[derive(Debug, Default)]
pub(crate) struct ShieldTracker {
    active_pid: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShieldDecision {
    /// Not covering this app yet: show the cover, or update it for this app.
    Show,
    /// Already covering this app.
    Keep,
}

impl ShieldTracker {
    pub(crate) fn on_fullscreen_frontmost(&mut self, pid: u32) -> ShieldDecision {
        if self.active_pid.replace(pid) == Some(pid) {
            ShieldDecision::Keep
        } else {
            ShieldDecision::Show
        }
    }

    /// The show that `Show` asked for did not happen. Forget that the cover
    /// is up, so the next sweep asks again instead of answering `Keep` for a
    /// cover nobody sees.
    pub(crate) fn on_show_failed(&mut self) {
        self.active_pid = None;
    }

    /// Returns true when the cover was up and now has to come down.
    pub(crate) fn on_clear(&mut self) -> bool {
        self.active_pid.take().is_some()
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active_pid.is_some()
    }

    pub(crate) fn is_covering(&self, pid: u32) -> bool {
        self.active_pid == Some(pid)
    }
}

/// Whether the cover should take key focus back after losing it: only while
/// it is up, and not while "Return to desktop" is handing focus to Finder.
fn should_hold_key(covering: bool, returning_to_desktop: bool) -> bool {
    covering && !returning_to_desktop
}

#[derive(Default)]
struct ShieldRuntime {
    tracker: ShieldTracker,
    aux_labels: Vec<String>,
    last_payload: Option<ShieldPayload>,
    /// Short hold set by "Return to desktop" so the cover stays over the
    /// sliding full-screen Space until macOS finishes its ~400 ms Space
    /// transition (otherwise `didActivateApplication(Finder)` hides the cover
    /// mid-slide and briefly flashes the app underneath).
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

/// True while the cover is up (or holding through a Space-slide transition).
/// The watcher keeps its fast cadence meanwhile, so the cover is re-checked
/// and comes down promptly.
pub fn is_shield_active() -> bool {
    runtime()
        .lock()
        .map(|g| g.tracker.is_active())
        .unwrap_or(false)
}

/// True when the cover is up for `pid`.
///
/// The watcher keeps covering such an app for as long as it stays frontmost,
/// even on a sweep where it no longer looks full screen. Full-screen detection
/// reads window geometry, and that changes while the app's menu bar is
/// revealed: without this, opening a menu took the cover down until the next
/// slow sweep. Failure direction: a wrong "not full screen" keeps the cover up
/// rather than exposing the app.
pub fn is_covering(pid: u32) -> bool {
    runtime()
        .lock()
        .map(|g| g.tracker.is_covering(pid))
        .unwrap_or(false)
}

/// Pre-create the hidden cover window(s) as soon as allow mode is active so
/// the first swipe into a full-screen Space raises the panel with no WebView
/// cold-start lag. Safe and idempotent to call repeatedly.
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

/// The frontmost app is non-allowed and in a full-screen Space, where it
/// cannot be hidden: cover it. `named` is true when the app is hidden because
/// something names it; see `build_shield_payload`.
pub fn note_fullscreen_non_allowed(app: Option<&AppHandle>, pid: u32, app_name: &str, named: bool) {
    if cfg!(feature = "e2e-webdriver") {
        return;
    }
    let Some(app) = app else {
        return;
    };
    let decision = match runtime().lock() {
        Ok(mut g) => {
            // The app is frontmost again, so a "Return to desktop" hold has
            // nothing left to protect.
            g.hold_until = None;
            g.tracker.on_fullscreen_frontmost(pid)
        }
        Err(_) => return,
    };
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
    } else {
        if let Ok(mut g) = runtime().lock() {
            g.missing_sweeps = 0;
        }
        // The covered app may have taken key focus back (see module docs).
        hold_key(app);
    }
}

/// Give the cover key focus again if it should have it.
fn hold_key(app: &AppHandle) {
    use tauri_nspanel::ManagerExt;

    let wanted = runtime()
        .lock()
        .map(|g| should_hold_key(g.tracker.is_active(), g.hold_until.is_some()))
        .unwrap_or(false);
    if !wanted {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = handle.get_webview_panel(SHIELD_LABEL) {
            if panel.is_visible() {
                panel.make_key_window();
            }
        }
    });
}

/// Take key focus back the moment the cover loses it, without waiting for
/// the next sweep.
fn keep_key_focus(window: &tauri::WebviewWindow) {
    let app = window.app_handle().clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::Focused(false) = event {
            hold_key(&app);
        }
    });
}

/// True when the primary cover window exists and is on screen.
fn shield_window_visible(app: &AppHandle) -> bool {
    app.get_webview_window(SHIELD_LABEL)
        .is_some_and(|win| win.is_visible().unwrap_or(false))
}

/// Take the cover down: the frontmost app is no longer a non-allowed
/// full-screen one. Respects a "Return to desktop" hold.
pub fn clear(app: Option<&AppHandle>) {
    clear_inner(app, false);
}

/// Take the cover down now, ignoring any hold (the allow session itself
/// paused, ended or stopped).
pub fn clear_immediately(app: Option<&AppHandle>) {
    clear_inner(app, true);
}

fn clear_inner(app: Option<&AppHandle>, ignore_hold: bool) {
    let now = Instant::now();
    let hide = match runtime().lock() {
        Ok(mut g) => {
            if !ignore_hold && g.hold_until.is_some_and(|until| now < until) {
                return;
            }
            g.hold_until = None;
            g.last_payload = None;
            g.missing_sweeps = 0;
            // Idle sweeps come through here every few seconds; only touch
            // the windows if a show was ever asked for.
            g.tracker.on_clear() || g.maybe_shown
        }
        Err(_) => return,
    };
    if hide {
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

/// A cover the user can close is a cover the user can bypass.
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
    keep_key_focus(&window);
    if let Some(pos) = primary_pos {
        let _ = window.set_position(PhysicalPosition::new(pos.x, pos.y));
    }

    configure_shield_panel(&window, show_immediately);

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
            let aux_builder = WebviewWindowBuilder::new(app, &label, url)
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
            let aux = aux_builder.build();
            if let Ok(aux_win) = aux {
                refuse_to_close(&aux_win);
                let _ = aux_win.set_position(PhysicalPosition::new(pos.x, pos.y));
                configure_shield_panel(&aux_win, show_immediately);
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
fn configure_shield_panel(window: &tauri::WebviewWindow, show_immediately: bool) {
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

fn shield_window_labels() -> Vec<String> {
    let mut labels = vec![SHIELD_LABEL.to_string()];
    if let Ok(g) = runtime().lock() {
        labels.extend(g.aux_labels.iter().cloned());
    }
    labels
}

fn show_shield_windows(app: &AppHandle) {
    use tauri_nspanel::ManagerExt;

    let labels = shield_window_labels();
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

/// Hide (never destroy) the cover windows on every Space, so the shield
/// never lingers on a full-screen Space you left or in Mission Control.
/// Destroying a window swizzled into an `NSPanel` via `tauri_nspanel::to_panel`
/// triggers an uncaught AppKit/ObjC exception during event-loop teardown.
fn hide_shield_windows(app: &AppHandle) {
    use tauri_nspanel::ManagerExt;

    let labels = shield_window_labels();
    if let Ok(mut g) = runtime().lock() {
        g.maybe_shown = false;
    }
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

/// Return the latest payload to a freshly mounted `allow-shield` webview so
/// the first paint doesn't wait for the next watcher tick.
#[tauri::command]
pub fn get_allow_shield_state() -> Option<ShieldPayload> {
    runtime().lock().ok().and_then(|g| g.last_payload.clone())
}

/// Leave the cover by focusing Finder, which moves the user off the
/// full-screen Space. The cover comes down once macOS has switched focus,
/// held briefly so it covers the Space-slide animation.
#[tauri::command]
pub fn return_to_desktop_from_shield() -> Result<(), String> {
    if let Ok(mut g) = runtime().lock() {
        g.hold_until = Some(Instant::now() + Duration::from_millis(450));
    }
    // LaunchServices `open -b com.apple.finder` reliably switches macOS off a
    // full-screen Space onto the desktop Space even from a non-activating
    // panel. Spawned, not waited on: this runs on the main thread, which must
    // stay free to hide the cover.
    let _ = std::process::Command::new("open")
        .args(["-b", "com.apple.finder"])
        .spawn();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_full_screen_app_is_covered_at_once_and_uncovered_when_focus_leaves() {
        let mut tracker = ShieldTracker::default();
        assert_eq!(tracker.on_fullscreen_frontmost(42), ShieldDecision::Show);
        assert!(tracker.is_active());
        // Later sweeps do not redraw or re-read the saved data.
        assert_eq!(tracker.on_fullscreen_frontmost(42), ShieldDecision::Keep);
        // Another full-screen app takes over: the cover is updated for it.
        assert_eq!(tracker.on_fullscreen_frontmost(43), ShieldDecision::Show);
        assert_eq!(tracker.on_fullscreen_frontmost(43), ShieldDecision::Keep);
        // Only the app it is up for counts as covered.
        assert!(tracker.is_covering(43));
        assert!(!tracker.is_covering(42));
        // Focus leaves: the cover comes down, once.
        assert!(tracker.on_clear());
        assert!(!tracker.is_covering(43));
        assert!(!tracker.is_active());
        assert!(!tracker.on_clear());
    }

    #[test]
    fn a_show_that_did_not_happen_is_asked_for_again() {
        let mut tracker = ShieldTracker::default();
        assert_eq!(tracker.on_fullscreen_frontmost(7), ShieldDecision::Show);
        // The window could not be shown. Without this the tracker answers
        // `Keep` from here on and the app stays uncovered.
        tracker.on_show_failed();
        assert!(!tracker.is_active());
        assert_eq!(tracker.on_fullscreen_frontmost(7), ShieldDecision::Show);
    }

    #[test]
    fn the_cover_keeps_the_keyboard_only_while_it_is_up() {
        // Up, and the covered app took key focus back: take it again.
        assert!(should_hold_key(true, false));
        // "Return to desktop" is handing focus to Finder: let it go.
        assert!(!should_hold_key(true, true));
        // Not covering anything: never take focus.
        assert!(!should_hold_key(false, false));
        assert!(!should_hold_key(false, true));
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

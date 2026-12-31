//! Cover for a full-screen app in desktop allow mode (macOS only).
//!
//! Allow mode hides non-allowed apps. One case cannot be hidden: an app in a
//! native macOS full-screen Space, which `-[NSRunningApplication hide]` leaves
//! on screen. This module raises a cover over the display that app is on,
//! saying the app is blocked, styled like the website block page, with a single
//! "Return to desktop" button. Other displays are left alone: with a projector
//! or a second monitor they may be showing an allowed app.
//!
//! There are two kinds. The cover over the frontmost app also takes the
//! keyboard, and is what most of this file is about. The others lie over apps
//! that are not frontmost but still in sight: hiding a full-screen app makes
//! another app the active one and leaves the picture up, and a second display
//! goes on showing its own. Those only have to be looked at to be used, for a
//! video, so they are covered too, without touching the keyboard.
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
//! Typing would then reach an app the user cannot see. Every sweep that
//! finds the covered app still in front puts the cover in front again and
//! gives it key focus, checking on the main thread that the covered app is
//! still the frontmost one at that moment. It does not grab focus back the
//! instant it is lost: that also fired when the user switched to an allowed
//! app, and swallowed what they typed there.
//!
//! Putting the cover in front again on every sweep is also what moves it
//! when the user swipes between two full-screen Spaces of the same app. The
//! panel lives on one Space, and AppKit reports it as visible while it is on
//! another, so "is it visible?" cannot be trusted to say it covers this one.
//!
//! More than one display: each app is covered on the display it is full screen
//! on. Its ordinary windows on other displays are hidden as usual. An app that
//! is full screen on two displays at once is covered on one, and clicking the
//! other moves the cover there.
//!
//! Known limits, left as they are: the half second after swiping into a Space;
//! Mission Control thumbnails.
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

use crate::window_inventory::DisplayRect;

use crate::native_host;

pub const SHIELD_LABEL: &str = "allow-shield";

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

/// Whether the cover should be on screen: only while the app it covers is
/// the frontmost one. Asked on the main thread at the moment it is shown. A
/// show asked for a moment ago must not land once the user has moved to an
/// allowed app or to the desktop, where it would cover the wrong thing.
fn should_show(covered: Option<u32>, frontmost: Option<u32>) -> bool {
    covered.is_some() && covered == frontmost
}

/// Whether the cover should have key focus: only while it is up for the app
/// that is frontmost right now, and not while "Return to desktop" is handing
/// focus to Finder. Asked on the main thread at the moment focus is taken,
/// because the sweep that wanted it ran a little earlier and the user may
/// have switched to an allowed app since.
fn should_hold_key(
    covered: Option<u32>,
    returning_to_desktop: bool,
    frontmost: Option<u32>,
) -> bool {
    covered.is_some() && !returning_to_desktop && covered == frontmost
}

#[derive(Default)]
struct ShieldRuntime {
    tracker: ShieldTracker,
    /// The display the cover should be on, and the app it is for: where that
    /// app was last seen full screen. Only a wish; the window's real frame is compared
    /// with it on the main thread each time the cover is shown, because
    /// macOS moves windows by itself when displays come and go.
    display: Option<(u32, DisplayRect)>,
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
        || in_sight().lock().is_ok_and(|g| !g.wanted.is_empty())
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

/// Pre-create the hidden cover window as soon as allow mode is active so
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
    if let Err(e) = create_shield_window(app, SHIELD_LABEL) {
        log::warn!("allow_shield: prewarm failed: {e}");
    }
}

/// The frontmost app is non-allowed and in a full-screen Space, where it
/// cannot be hidden: cover it. `named` is true when the app is hidden because
/// something names it; see `build_shield_payload`.
/// `display` is the display that app's full-screen window is on. The cover
/// goes there and nowhere else: other displays may be showing allowed apps.
pub fn note_fullscreen_non_allowed(
    app: Option<&AppHandle>,
    pid: u32,
    app_name: &str,
    named: bool,
    display: Option<DisplayRect>,
) {
    if cfg!(feature = "e2e-webdriver") {
        return;
    }
    let Some(app) = app else {
        return;
    };
    let decision = match runtime().lock() {
        Ok(mut g) => {
            // "Return to desktop" was just clicked. The app is still
            // frontmost until Finder takes over, so this sweep must not undo
            // the hold or pull the cover and the keyboard back.
            if g.hold_until.is_some_and(|until| Instant::now() < until) {
                return;
            }
            g.hold_until = None;
            g.display = cover_display(g.display, pid, display);
            g.tracker.on_fullscreen_frontmost(pid)
        }
        // Failure direction: a poisoned lock means some thread panicked while
        // holding the cover's state. The app stays uncovered; say so.
        Err(_) => {
            log::error!("allow_shield: cover state is unusable; '{app_name}' is not covered");
            return;
        }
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
        // In front again, on this Space and display, with the keyboard (see
        // module docs).
        show_shield_windows(app);
    }
}

/// Where the cover goes for `pid`: the display it was just seen full screen
/// on, else the one remembered for that same app (revealing its menu bar can
/// hide the display for a sweep). Another app's display is never reused.
fn cover_display(
    remembered: Option<(u32, DisplayRect)>,
    pid: u32,
    seen: Option<DisplayRect>,
) -> Option<(u32, DisplayRect)> {
    seen.map(|d| (pid, d))
        .or(remembered.filter(|(covered, _)| *covered == pid))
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
    cover_in_sight(app, Vec::new());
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
            g.display = None;
            g.missing_sweeps = 0;
            // Idle sweeps come through here every few seconds; only touch
            // the windows if a show was ever asked for.
            g.tracker.on_clear() || g.maybe_shown
        }
        // Failure direction: with its state unusable the cover is taken
        // down. One that cannot be dismissed is worse than an uncovered app.
        Err(_) => {
            log::error!("allow_shield: cover state is unusable; taking the cover down");
            true
        }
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
        if let Err(e) = create_shield_window(app, SHIELD_LABEL) {
            log::warn!("allow_shield: failed to create shield window: {e}");
            return false;
        }
    }
    if let Some(win) = app.get_webview_window(SHIELD_LABEL) {
        let _ = win.emit_to(SHIELD_LABEL, "allow-shield", payload);
    }
    // One path shows the cover, new window or old: it places the window and
    // decides about key focus on the main thread.
    show_shield_windows(app);
    true
}

fn create_shield_window(app: &AppHandle, label: &str) -> tauri::Result<()> {
    let primary = app.primary_monitor()?;
    let mut builder =
        WebviewWindowBuilder::new(app, label, WebviewUrl::App("allow-shield.html".into()))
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
    if let Some(pos) = primary_pos {
        let _ = window.set_position(PhysicalPosition::new(pos.x, pos.y));
    }

    configure_shield_panel(&window);

    Ok(())
}

/// Move the cover over `display` if it is not there already. Main thread
/// only: it sets the window's frame directly, so the move has happened by
/// the time the caller orders the window front. (Tauri's own position and
/// size setters queue the change for later, which let the cover appear on
/// the old display first.)
///
/// The window's real frame is what is compared, not a remembered one:
/// macOS relocates a window when its display is unplugged.
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn fit_to_display(window: &tauri::WebviewWindow, display: DisplayRect) {
    use cocoa::appkit::NSWindow;
    use cocoa::base::{id, YES};
    use cocoa::foundation::{NSPoint, NSRect, NSSize};

    let (x, y, width, height) = display;
    // Failure direction for both: the cover stays where it is.
    let Some(main_height) = crate::window_inventory::main_display_height() else {
        log::warn!("allow_shield: main display unknown; cover not moved");
        return;
    };
    let Ok(ns_window) = window.ns_window() else {
        log::warn!("allow_shield: no native window; cover not moved");
        return;
    };
    let ns_window = ns_window as id;
    // AppKit measures from the bottom left of the main display, upwards.
    let wanted = NSRect::new(
        NSPoint::new(x, main_height - (y + height)),
        NSSize::new(width, height),
    );
    unsafe {
        let now = ns_window.frame();
        let same = (now.origin.x - wanted.origin.x).abs() < 0.5
            && (now.origin.y - wanted.origin.y).abs() < 0.5
            && (now.size.width - wanted.size.width).abs() < 0.5
            && (now.size.height - wanted.size.height).abs() < 0.5;
        if !same {
            ns_window.setFrame_display_(wanted, YES);
        }
    }
}

/// Convert the shield window into a non-activating NSPanel scoped to the
/// *single* active Space (`move_to_active_space` + `full_screen_auxiliary`,
/// deliberately NOT `can_join_all_spaces`). That way the shield attaches to
/// the disallowed app's full-screen Space instead of riding back onto the
/// user's Desktop Space when they swipe away.
fn configure_shield_panel(window: &tauri::WebviewWindow) {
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
            // Never shown from here: `show_shield_windows` is the one place
            // that decides whether the cover may appear and take the keyboard.
            panel.hide();
        }
        Err(e) => {
            log::warn!("allow_shield: failed to convert window to AllowShieldPanel: {e:?}");
        }
    });
}

/// Show the cover: place it, put it in front, and give it the keyboard.
/// Everything is decided and done in one step on the main thread, at the
/// moment it happens, because the sweep that asked ran a little earlier.
fn show_shield_windows(app: &AppHandle) {
    use tauri_nspanel::ManagerExt;

    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let (covered, returning, display) = match runtime().lock() {
            Ok(g) => (
                g.tracker.active_pid,
                g.hold_until.is_some(),
                g.display.map(|(_, d)| d),
            ),
            Err(_) => return,
        };
        let frontmost = crate::app_watcher::frontmost_pid();
        if !should_show(covered, frontmost) {
            return;
        }
        let Some(window) = handle.get_webview_window(SHIELD_LABEL) else {
            return;
        };
        if let Some(display) = display {
            fit_to_display(&window, display);
        }
        let take_key = should_hold_key(covered, returning, frontmost);
        if let Ok(panel) = handle.get_webview_panel(SHIELD_LABEL) {
            panel.order_front_regardless();
            if take_key {
                panel.make_key_window();
            }
        } else if take_key {
            // Not a panel (the conversion failed): an ordinary window can
            // only be shown together with the keyboard, so it is shown only
            // when taking the keyboard is right.
            let _ = window.show();
        }
    });
}

/// An app that is not frontmost but can still be seen, and where.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InSight {
    pub(crate) pid: u32,
    pub(crate) app_name: String,
    /// As in `note_fullscreen_non_allowed`.
    pub(crate) named: bool,
    pub(crate) area: DisplayRect,
}

#[derive(Default)]
struct InSightCovers {
    /// What the last sweep found.
    wanted: Vec<InSight>,
    /// What is covered, each by the window its place in the list names.
    covered: Vec<(InSight, ShieldPayload)>,
}

fn in_sight() -> &'static Mutex<InSightCovers> {
    static COVERS: OnceLock<Mutex<InSightCovers>> = OnceLock::new();
    COVERS.get_or_init(|| Mutex::new(InSightCovers::default()))
}

/// A display each is what there is to cover, and nobody has more than a few.
const MAX_IN_SIGHT: usize = 4;

fn in_sight_label(place: usize) -> String {
    format!("{SHIELD_LABEL}-{}", place + 1)
}

/// What to cover now: seen by two sweeps in a row, as a window that is just
/// being hidden is still in the list for a moment, and not where the cover over
/// the frontmost app already is.
fn to_cover(last: &[InSight], now: &[InSight], taken: Option<DisplayRect>) -> Vec<InSight> {
    now.iter()
        .filter(|app| last.contains(app) && Some(app.area) != taken)
        .take(MAX_IN_SIGHT)
        .cloned()
        .collect()
}

/// Cover the apps in `now`, and uncover what is no longer among them.
pub(crate) fn cover_in_sight(app: Option<&AppHandle>, now: Vec<InSight>) {
    if cfg!(feature = "e2e-webdriver") {
        return;
    }
    let Some(app) = app else {
        return;
    };
    let taken = runtime()
        .lock()
        .ok()
        .filter(|g| g.tracker.is_active())
        .and_then(|g| g.display.map(|(_, display)| display));
    let (cover, before, payloads) = {
        let Ok(mut g) = in_sight().lock() else {
            log::error!("allow_shield: cover state is unusable; full-screen apps stay in sight");
            return;
        };
        let cover = to_cover(&g.wanted, &now, taken);
        g.wanted = now;
        let same = g.covered.iter().map(|(app, _)| app).eq(cover.iter());
        let before = g.covered.len();
        if !same {
            let path = crate::commands::canonical_data_path_static();
            g.covered = cover
                .iter()
                .map(|app| {
                    let payload = build_shield_payload(&path, &app.app_name, app.named);
                    (app.clone(), payload)
                })
                .collect();
        }
        let payloads: Vec<_> = g.covered.iter().map(|(_, p)| p.clone()).collect();
        (cover, before, (!same).then_some(payloads))
    };
    for (place, app_in_sight) in cover.iter().enumerate() {
        let label = in_sight_label(place);
        if app.get_webview_window(&label).is_none() {
            if let Err(e) = create_shield_window(app, &label) {
                // Asked again on the next sweep, like the other cover.
                log::warn!("allow_shield: failed to create {label}: {e}");
                continue;
            }
        }
        if let Some(payload) = payloads.as_ref().and_then(|p| p.get(place)) {
            let _ = app.emit_to(&label, "allow-shield", payload.clone());
        }
        // On every sweep: see "Putting the cover in front again" above.
        show_in_sight_cover(app, label, app_in_sight.area);
    }
    for place in cover.len()..before {
        hide_cover_window(app, in_sight_label(place));
    }
}

fn show_in_sight_cover(app: &AppHandle, label: String, area: DisplayRect) {
    use tauri_nspanel::ManagerExt;

    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window(&label) else {
            return;
        };
        fit_to_display(&window, area);
        // Only a panel can be shown without taking the keyboard from the app
        // the student is allowed to use.
        if let Ok(panel) = handle.get_webview_panel(&label) {
            panel.order_front_regardless();
        }
    });
}

/// Hide (never destroy) the cover window, so the shield
/// never lingers on a full-screen Space you left or in Mission Control.
/// Destroying a window swizzled into an `NSPanel` via `tauri_nspanel::to_panel`
/// triggers an uncaught AppKit/ObjC exception during event-loop teardown.
fn hide_shield_windows(app: &AppHandle) {
    if let Ok(mut g) = runtime().lock() {
        g.maybe_shown = false;
    }
    hide_cover_window(app, SHIELD_LABEL.to_owned());
}

fn hide_cover_window(app: &AppHandle, label: String) {
    use tauri_nspanel::ManagerExt;

    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = handle.get_webview_panel(&label) {
            panel.hide();
        } else if let Some(win) = handle.get_webview_window(&label) {
            let _ = win.hide();
        }
    });
}

/// Return the latest payload to a freshly mounted `allow-shield` webview so
/// the first paint doesn't wait for the next watcher tick.
#[tauri::command]
pub fn get_allow_shield_state(window: tauri::WebviewWindow) -> Option<ShieldPayload> {
    if window.label() == SHIELD_LABEL {
        return runtime().lock().ok().and_then(|g| g.last_payload.clone());
    }
    let covers = in_sight().lock().ok()?;
    let mut places = covers.covered.iter().enumerate();
    places
        .find(|(place, _)| in_sight_label(*place) == window.label())
        .map(|(_, (_, payload))| payload.clone())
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
    if let Err(e) = std::process::Command::new("open")
        .args(["-b", "com.apple.finder"])
        .spawn()
    {
        log::warn!("allow_shield: could not bring Finder forward: {e}");
    }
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
    fn the_cover_never_goes_on_another_apps_display() {
        let a = (0.0, 0.0, 1440.0, 900.0);
        let b = (1440.0, 0.0, 1920.0, 1080.0);
        // Seen: that display.
        assert_eq!(cover_display(None, 1, Some(b)), Some((1, b)));
        // Same app, display unknown this sweep: keep its own.
        assert_eq!(cover_display(Some((1, b)), 1, None), Some((1, b)));
        // Another app with an unknown display does not inherit app 1's.
        assert_eq!(cover_display(Some((1, b)), 2, None), None);
        assert_eq!(cover_display(Some((1, b)), 2, Some(a)), Some((2, a)));
    }

    #[test]
    fn an_app_in_sight_is_covered_once_it_stays_there() {
        let laptop = (0.0, 0.0, 1728.0, 1117.0);
        let second = (1728.0, 0.0, 1920.0, 1080.0);
        let seen = |pid, area| InSight {
            pid,
            app_name: format!("App {pid}"),
            named: false,
            area,
        };
        let both = [seen(1, laptop), seen(2, second)];
        // One sweep may catch a window on its way out.
        assert!(to_cover(&[], &both, None).is_empty());
        assert_eq!(to_cover(&both, &both, None), both);
        // The cover over the frontmost app is there already.
        assert_eq!(to_cover(&both, &both, Some(laptop)), both[1..]);
        // Gone, or moved to the other display since: wait for it to settle.
        assert!(to_cover(&both, &[], None).is_empty());
        assert!(to_cover(&both, &[seen(1, second)], None).is_empty());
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
        // Up, and the covered app is still in front: take the keyboard.
        assert!(should_hold_key(Some(7), false, Some(7)));
        // The user has switched to another app since the sweep asked: an
        // allowed app's typing must not be taken.
        assert!(!should_hold_key(Some(7), false, Some(8)));
        assert!(!should_hold_key(Some(7), false, None));
        // "Return to desktop" is handing focus to Finder: let it go.
        assert!(!should_hold_key(Some(7), true, Some(7)));
        // Not covering anything: never take focus.
        assert!(!should_hold_key(None, false, Some(7)));
        assert!(!should_hold_key(None, false, None));
    }

    #[test]
    fn the_cover_is_shown_only_over_the_app_it_covers() {
        assert!(should_show(Some(7), Some(7)));
        // The user moved on between the sweep and the show: nothing appears
        // over the allowed app or the desktop they are on now.
        assert!(!should_show(Some(7), Some(8)));
        assert!(!should_show(Some(7), None));
        assert!(!should_show(None, Some(7)));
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
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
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
                    {"blocklistId": "a", "startTime": now, "endTime": now + 60_000},
                    {"blocklistId": "b", "startTime": now, "endTime": now + 60_000},
                    {"blocklistId": "c", "startTime": now, "endTime": now + 60_000}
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

//! Covers for full-screen apps that are blocked (macOS only).
//!
//! Allow mode hides non-allowed apps, and block mode hides blocked ones. One
//! case cannot be hidden: an app in a native macOS full-screen Space, which
//! `-[NSRunningApplication hide]` leaves on screen. Such an app gets a cover,
//! which shows the website block page. It has no button: the user leaves the
//! Space as they would any other, by swiping, Ctrl+arrow or switching app.
//!
//! A cover lives in the blocked app's own full-screen Space, over that app's
//! window, and stays there for as long as the app is blocked and in full
//! screen. So it does not matter which app has focus, how many displays there
//! are or how many apps are in full screen, and when the user slides to such a
//! Space its cover slides in with it. (Raising a cover on arrival cannot work:
//! macOS shows a newly raised window only once the slide is over.) In Split
//! View only the blocked half is covered.
//!
//! The keyboard: when a blocked app comes to the front, Blocker makes itself
//! the active app, once, with the cover as its key window. The blocked app is
//! then not active, so typing cannot reach it, and nothing has to take focus
//! back again and again. (Doing that took the keyboard from Spotlight.) While
//! an allowed app is in front, the covers leave the keyboard alone.
//!
//! Failure direction: a cover is the only thing standing between the user and
//! a full-screen app, so nothing optional may stop it from appearing. Its page
//! says less when the saved data cannot be read, and each
//! sweep checks that the window is really on screen and puts it there again if
//! not. A cover in view with no blocked app under it is taken down.
//! When nothing is blocked any more every cover is hidden, so none can stay
//! stuck.
//!
//! Known limits, left as they are: the first moment after a blocked app enters
//! full screen, and Mission Control thumbnails.
//!
//! Product invariant: a cover exposes no pause, stop, unblock or app-launching
//! controls.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::utils::config::Color;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder};

use crate::window_inventory::{DisplayRect, FullscreenWindow, InView};

use crate::{block_page, native_host};

/// Each cover window is this and its slot number.
const LABEL_PREFIX: &str = "allow-shield-";

/// The cover for one blocked window in a full-screen Space.
#[derive(Clone, Debug, PartialEq)]
struct Cover {
    /// The blocked window, by its window server number.
    window: i64,
    pid: u32,
    display: u32,
    frame: DisplayRect,
    app_name: String,
    executable: PathBuf,
    named: bool,
}

/// The covers for the blocked windows among `windows`: as wide as the window
/// and as high as its display, so a notch or a revealed menu bar leaves no
/// gap. A dialog over an app's own window needs none of its own.
fn covers_for(
    windows: &[FullscreenWindow],
    blocked: impl Fn(u32) -> Option<(String, PathBuf, bool)>,
) -> Vec<Cover> {
    let mut widest_first: Vec<_> = windows.iter().collect();
    widest_first.sort_by(|a, b| b.frame.2.total_cmp(&a.frame.2));
    let mut covers: Vec<Cover> = Vec::new();
    for window in widest_first {
        let (_, top, _, height) = window.display.1;
        let (left, _, width, _) = window.frame;
        let within = |cover: &Cover| {
            cover.frame.1 == top
                && cover.frame.0 <= left + 1.0
                && left + width <= cover.frame.0 + cover.frame.2 + 1.0
        };
        if covers.iter().any(within) {
            continue;
        }
        if let Some((app_name, executable, named)) = blocked(window.pid) {
            covers.push(Cover {
                window: window.number,
                pid: window.pid,
                display: window.display.0,
                frame: (left, top, width, height),
                app_name,
                executable,
                named,
            });
        }
    }
    covers
}

/// A cover and the window that shows it.
#[derive(Clone, Debug, PartialEq)]
struct Placed {
    cover: Cover,
    /// The address of the page it shows.
    page: String,
    slot: usize,
    /// Its own window server number, once it has been put somewhere.
    own: Option<i64>,
    /// The app it covers is in view right now.
    in_view: bool,
    /// Since when it has been in view with nothing under it.
    alone_since: Option<Instant>,
}

static PLACED: Mutex<Vec<Placed>> = Mutex::new(Vec::new());

fn placed() -> std::sync::MutexGuard<'static, Vec<Placed>> {
    // Every change leaves the list whole, so it is good even if a holder
    // panicked.
    PLACED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether the cover stands on screen at its place, rather than being on a
/// Space out of view or sliding along with one.
fn is_at_its_place(p: &Placed, screen: &InView) -> bool {
    let at = p.own.and_then(|own| screen.own.get(&own));
    at.is_some_and(|at| {
        let want = p.cover.frame;
        (at.0 - want.0).abs() <= 1.0
            && (at.1 - want.1).abs() <= 1.0
            && (at.2 - want.2).abs() <= 1.0
            && (at.3 - want.3).abs() <= 1.0
    })
}

/// How long a cover may be in view with nothing under it.
const ALONE_LIMIT: Duration = Duration::from_millis(500);

/// Which covers there should be, given the ones there are. One whose Space is
/// out of view stays where it is while `keep` says its app is still running
/// and still blocked. One with nothing under it goes: when an app leaves full
/// screen, macOS moves the cover to a desktop. Not at once, though. At the end
/// of a slide macOS drops the windows of a Space from its list one by one, so
/// a cover that slid away looks just the same for a moment.
fn reconcile(
    before: Vec<Placed>,
    in_view: Vec<(Cover, String)>,
    screen: &InView,
    now: Instant,
    keep: impl Fn(&Cover) -> bool,
) -> Vec<Placed> {
    let alone_since = |p: &Placed| {
        let alone = p.own.is_some_and(|own| screen.own.contains_key(&own))
            && !screen.sliding.contains(&p.cover.display);
        alone.then(|| p.alone_since.unwrap_or(now))
    };
    let mut after: Vec<Placed> = Vec::new();
    let mut fresh = in_view;
    for old in before {
        if let Some(i) = fresh.iter().position(|(c, _)| c.window == old.cover.window) {
            let (cover, page) = fresh.remove(i);
            after.push(Placed {
                cover,
                page,
                in_view: true,
                alone_since: None,
                ..old
            });
            continue;
        }
        let alone_since = alone_since(&old);
        let too_long = alone_since.is_some_and(|since| now - since >= ALONE_LIMIT);
        if !too_long && keep(&old.cover) {
            after.push(Placed {
                in_view: false,
                alone_since,
                ..old
            });
        }
    }
    for (cover, page) in fresh {
        let slot = (0..)
            .find(|slot| after.iter().all(|p| p.slot != *slot))
            .unwrap_or(0);
        after.push(Placed {
            cover,
            page,
            slot,
            own: None,
            in_view: true,
            alone_since: None,
        });
    }
    after
}

/// True while a cover is on screen. The watcher then keeps checking every
/// second.
pub fn is_shield_active() -> bool {
    placed()
        .iter()
        .any(|p| p.in_view || p.alone_since.is_some())
}

fn label(slot: usize) -> String {
    format!("{LABEL_PREFIX}{slot}")
}

/// Create a hidden cover window per display as soon as something is blocked,
/// so the first cover appears without a WebView starting up.
pub fn prewarm(app: Option<&AppHandle>) {
    let Some(app) = app.filter(|_| !cfg!(feature = "e2e-webdriver")) else {
        return;
    };
    for slot in 0..crate::window_inventory::active_display_count() {
        ensure_window(app, slot);
    }
}

fn ensure_window(app: &AppHandle, slot: usize) {
    if app.get_webview_window(&label(slot)).is_none() {
        if let Err(e) = create_shield_window(app, slot) {
            log::warn!("allow_shield: failed to create a cover: {e}");
        }
    }
}

/// Bring the covers in line with what the displays show. Called on every
/// sweep. `blocked` gives a blocked app’s display name, path and explicit block status.
pub(crate) fn update(
    app: Option<&AppHandle>,
    in_view: &InView,
    blocked: impl Fn(u32) -> Option<(String, PathBuf, bool)>,
) {
    let Some(app) = app.filter(|_| !cfg!(feature = "e2e-webdriver")) else {
        return;
    };
    let path = crate::commands::canonical_data_path_static();
    let covers = covers_for(&in_view.fullscreen, &blocked)
        .into_iter()
        .map(|cover| {
            let page = cover_page(
                block_page_url(app),
                &path,
                &cover.app_name,
                cover.named,
                Some(&cover.executable),
            );
            (cover, page)
        })
        .collect();
    // One lock for reading and writing: `apply` notes window numbers in here.
    let (before, after) = {
        let mut placed = placed();
        let before = placed.clone();
        *placed = reconcile(before.clone(), covers, in_view, Instant::now(), |cover| {
            blocked(cover.pid).is_some()
        });
        (before, placed.clone())
    };
    if before.is_empty() && after.is_empty() {
        return;
    }
    for p in &after {
        ensure_window(app, p.slot);
        let old = before.iter().find(|old| old.slot == p.slot);
        if old.map(|old| &old.page) != Some(&p.page) {
            if let (Some(window), Ok(url)) =
                (app.get_webview_window(&label(p.slot)), p.page.parse())
            {
                let _ = window.navigate(url);
            }
        }
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || apply(&handle));
}

/// Take every cover down: nothing is blocked any more.
pub fn clear(app: Option<&AppHandle>) {
    update(app, &InView::default(), |_| None);
}

/// Main thread only, and it looks at the list and the screen again there: the
/// sweep that asked ran a little earlier, and a cover put up since then must
/// not be put up twice.
fn apply(app: &AppHandle) {
    use tauri_nspanel::ManagerExt;

    let screen = crate::window_inventory::windows_in_view();
    let mut covers = placed();
    let front = crate::app_watcher::frontmost_pid();
    for (label, window) in app.webview_windows() {
        let Some(slot) = label
            .strip_prefix(LABEL_PREFIX)
            .and_then(|slot| slot.parse::<usize>().ok())
        else {
            continue;
        };
        let Ok(panel) = app.get_webview_panel(&label) else {
            continue;
        };
        let Some(p) = covers.iter_mut().find(|p| p.slot == slot) else {
            if window.is_visible().unwrap_or(false) {
                // Hidden, never destroyed: destroying a window turned into an
                // `NSPanel` throws in AppKit at shutdown.
                panel.hide();
            }
            continue;
        };
        if !p.in_view {
            continue;
        }
        if screen.sliding.contains(&p.cover.display) {
            // Whatever is where, it is about to move.
            continue;
        }
        if !is_at_its_place(p, &screen) {
            // Ordering a window in puts it on the Space its display shows, so
            // this also moves one that ended up elsewhere, or no longer fits.
            log::info!("allow_shield: covering '{}'", p.cover.app_name);
            panel.hide();
            fit_to(&window, p.cover.frame);
            panel.order_front_regardless();
            p.own = window_number(&window);
        }
        if front == Some(p.cover.pid) {
            // Key first: macOS goes to the Space of the key window when it
            // activates an app, which else is the one with the main window.
            panel.make_key_window();
            activate_blocker();
            panel.make_key_window();
        }
    }
}

#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn window_number(window: &tauri::WebviewWindow) -> Option<i64> {
    use objc::{msg_send, sel, sel_impl};
    let ns_window = window.ns_window().ok()? as cocoa::base::id;
    let number: isize = unsafe { msg_send![ns_window, windowNumber] };
    // Zero or less: the window server does not have it yet.
    (number > 0).then_some(number as i64)
}

/// Without `ActivateAllWindows`, which would pull Blocker's other windows and
/// covers along to the Space in view.
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn activate_blocker() {
    use objc::runtime::{Class, BOOL};
    use objc::{msg_send, sel, sel_impl};
    // NSApplicationActivateIgnoringOtherApps
    const IGNORING_OTHER_APPS: usize = 1 << 1;
    let Some(class) = Class::get("NSRunningApplication") else {
        return;
    };
    let _: BOOL = unsafe {
        let me: cocoa::base::id = msg_send![class, currentApplication];
        msg_send![me, activateWithOptions: IGNORING_OTHER_APPS]
    };
}

fn block_page_url(app: &AppHandle) -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    // Failure direction: an empty cover still covers.
    URL.get_or_init(|| {
        block_page::resolve_block_page_url(app).unwrap_or_else(|| "about:blank".into())
    })
}

/// What the cover shows: the website block page, for this app. When the saved data
/// does not explain the block, the page says less.
fn cover_page(
    block_page_url: &str,
    path: &Path,
    app_name: &str,
    named: bool,
    exe: Option<&Path>,
) -> String {
    let (_blocked_sites, blocks) = native_host::derive_payload(path);
    // The space behind a named app is one that blocks it; otherwise it is an
    // allow space that lists apps. Of several, the one that ends last: until
    // then the app stays blocked.
    let responsible = |block: &&native_host::BlockInfo| {
        let allows = native_host::blocklist_mode_is_allowlist(&block.mode);
        if named {
            let lists = |label: &String| {
                crate::app_watcher::process_matches_app_label(label, app_name, exe)
            };
            !allows && block.apps.iter().any(lists)
        } else {
            allows && !block.apps.is_empty()
        }
    };
    let space = blocks
        .iter()
        .filter(responsible)
        .max_by_key(|block| block.ends_at);
    let data = crate::data_cache::read(path);
    let language = data
        .as_ref()
        .and_then(|data| data["settings"]["language"].as_str());
    block_page::blocked_app_url(block_page_url, app_name, named, space, language)
}

/// A cover the user can close is a cover the user can bypass.
fn refuse_to_close(window: &tauri::WebviewWindow) {
    window.on_window_event(|event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
        }
    });
}

fn create_shield_window(app: &AppHandle, slot: usize) -> tauri::Result<()> {
    let blank = Url::parse("about:blank").map_err(tauri::Error::InvalidUrl)?;
    let window = WebviewWindowBuilder::new(app, label(slot), WebviewUrl::External(blank))
        .title("Digital Habits: Blocker")
        // That of the page, so the app is out of sight before it has loaded.
        .background_color(Color(0xf5, 0xf1, 0xea, 0xff))
        .decorations(false)
        .resizable(false)
        .visible(false)
        .focused(false)
        .accept_first_mouse(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .build()?;
    refuse_to_close(&window);
    configure_shield_panel(&window);
    Ok(())
}

/// Put the cover where the blocked app is. Main thread only: it sets the
/// window's frame directly, so the move has happened by the time the caller
/// orders the window front. The window's real frame is what is compared:
/// macOS relocates a window when its display is unplugged.
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
pub(crate) fn fit_to(window: &tauri::WebviewWindow, frame: DisplayRect) {
    use cocoa::appkit::NSWindow;
    use cocoa::base::{id, YES};
    use cocoa::foundation::{NSPoint, NSRect, NSSize};

    let (x, y, width, height) = frame;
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

#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn show_without_animation(window: &tauri::WebviewWindow) {
    use objc::{msg_send, sel, sel_impl};
    // NSWindowAnimationBehaviorNone
    const NONE: isize = 2;
    if let Ok(ns_window) = window.ns_window() {
        let ns_window = ns_window as cocoa::base::id;
        let _: () = unsafe { msg_send![ns_window, setAnimationBehavior: NONE] };
    }
}

/// Turn the cover into a panel that may sit in another app's full-screen Space
/// and stays in the one it was put in.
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
                // Managed: a floating panel else counts as passing, and macOS
                // takes it out of the Space when the user slides away.
                CollectionBehavior::new()
                    .managed()
                    .full_screen_auxiliary()
                    .ignores_cycle()
                    .into(),
            );
            // Panels hide while their app is not the active one. A cover that
            // did would be gone from its Space when the user slides back.
            panel.set_hides_on_deactivate(false);
            // Up at once, without the usual fade and zoom.
            show_without_animation(&target);
            panel.hide();
        }
        Err(e) => {
            log::warn!("allow_shield: failed to convert window to AllowShieldPanel: {e:?}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LAPTOP: (u32, DisplayRect) = (1, (0.0, 0.0, 1728.0, 1117.0));
    const EXTERNAL: (u32, DisplayRect) = (3, (-284.0, -1080.0, 1920.0, 1080.0));

    fn window(
        number: i64,
        pid: u32,
        display: (u32, DisplayRect),
        frame: DisplayRect,
    ) -> FullscreenWindow {
        FullscreenWindow {
            number,
            pid,
            display,
            frame,
        }
    }

    /// Apps up to 99 are blocked.
    fn blocked(pid: u32) -> Option<(String, PathBuf, bool)> {
        (pid < 100).then(|| {
            (
                format!("App {pid}"),
                PathBuf::from(format!("/Applications/App {pid}.app")),
                true,
            )
        })
    }

    fn frames(windows: &[FullscreenWindow]) -> Vec<(u32, DisplayRect)> {
        covers_for(windows, blocked)
            .into_iter()
            .map(|cover| (cover.pid, cover.frame))
            .collect()
    }

    #[test]
    fn every_blocked_app_in_full_screen_gets_a_cover_of_its_own() {
        // Below the notch on the laptop; the cover takes the whole height.
        let on_laptop = window(1, 7, LAPTOP, (0.0, 33.0, 1728.0, 1084.0));
        let on_external = window(2, 8, EXTERNAL, EXTERNAL.1);
        let mut both = frames(&[on_laptop, on_external]);
        both.sort_by_key(|(pid, _)| *pid);
        assert_eq!(both, vec![(7, LAPTOP.1), (8, EXTERNAL.1)]);

        let allowed = window(3, 100, EXTERNAL, EXTERNAL.1);
        assert_eq!(frames(&[on_laptop, allowed]), vec![(7, LAPTOP.1)]);
    }

    #[test]
    fn in_split_view_only_the_blocked_half_is_covered() {
        let left = window(1, 7, LAPTOP, (0.0, 33.0, 860.0, 1084.0));
        let right = window(2, 100, LAPTOP, (868.0, 33.0, 860.0, 1084.0));
        assert_eq!(frames(&[left, right]), vec![(7, (0.0, 0.0, 860.0, 1117.0))]);
    }

    #[test]
    fn a_dialog_over_a_covered_window_needs_no_cover_of_its_own() {
        let main = window(1, 7, LAPTOP, (0.0, 33.0, 1728.0, 1084.0));
        let dialog = window(2, 7, LAPTOP, (500.0, 300.0, 600.0, 400.0));
        assert_eq!(frames(&[dialog, main]), vec![(7, LAPTOP.1)]);
    }

    fn in_view(windows: &[FullscreenWindow]) -> Vec<(Cover, String)> {
        covers_for(windows, blocked)
            .into_iter()
            .map(|cover| (cover, String::new()))
            .collect()
    }

    /// One cover, up over app 7 on the laptop as window 50.
    fn one_cover_up(now: Instant) -> Vec<Placed> {
        let app = window(1, 7, LAPTOP, (0.0, 33.0, 1728.0, 1084.0));
        let mut placed = reconcile(Vec::new(), in_view(&[app]), &InView::default(), now, |_| {
            true
        });
        assert_eq!(placed.len(), 1);
        placed[0].own = Some(50);
        placed
    }

    fn screen(own: &[(i64, DisplayRect)], sliding: &[u32]) -> InView {
        InView {
            own: own.iter().copied().collect(),
            sliding: sliding.iter().copied().collect(),
            ..InView::default()
        }
    }

    #[test]
    fn a_cover_stays_in_its_space_while_that_is_out_of_view() {
        let start = Instant::now();
        let mut placed = one_cover_up(start);
        // The slide, its last moment (the app is off the list already, the
        // cover not yet), and then a long time on another Space.
        let steps = [
            (0, screen(&[(50, (400.0, 0.0, 1728.0, 1117.0))], &[1])),
            (3000, screen(&[(50, (1747.0, 0.0, 1728.0, 1117.0))], &[1])),
            (3100, screen(&[(50, LAPTOP.1)], &[])),
            (3200, screen(&[], &[])),
            (60_000, screen(&[], &[])),
        ];
        for (ms, screen) in steps {
            let now = start + Duration::from_millis(ms);
            placed = reconcile(placed, Vec::new(), &screen, now, |_| true);
            assert_eq!(placed.len(), 1, "after {ms} ms");
            assert_eq!(placed[0].own, Some(50));
        }
        assert!(!placed[0].in_view && placed[0].alone_since.is_none());
    }

    #[test]
    fn a_cover_left_alone_on_a_desktop_goes() {
        let start = Instant::now();
        let alone = screen(&[(50, LAPTOP.1)], &[]);
        let placed = reconcile(one_cover_up(start), Vec::new(), &alone, start, |_| true);
        assert_eq!(placed.len(), 1);
        let later = start + ALONE_LIMIT;
        assert!(reconcile(placed, Vec::new(), &alone, later, |_| true).is_empty());
    }

    #[test]
    fn a_cover_goes_at_once_when_its_app_quits_or_is_no_longer_blocked() {
        let now = Instant::now();
        for screen in [screen(&[(50, LAPTOP.1)], &[]), screen(&[], &[])] {
            let placed = reconcile(one_cover_up(now), Vec::new(), &screen, now, |_| false);
            assert!(placed.is_empty());
        }
    }

    #[test]
    fn a_second_app_takes_a_free_window_and_leaves_the_first_alone() {
        let now = Instant::now();
        let first = window(1, 7, LAPTOP, (0.0, 33.0, 1728.0, 1084.0));
        let second = window(2, 8, EXTERNAL, EXTERNAL.1);
        let up = screen(&[(50, LAPTOP.1)], &[]);
        let placed = reconcile(
            one_cover_up(now),
            in_view(&[first, second]),
            &up,
            now,
            |_| true,
        );
        let slots: Vec<_> = placed.iter().map(|p| (p.slot, p.own)).collect();
        assert_eq!(slots, vec![(0, Some(50)), (1, None)]);
        assert!(is_at_its_place(&placed[0], &up));
        assert!(!is_at_its_place(&placed[1], &up));
        // The display got another size: the cover has to be fitted again.
        let resized = screen(&[(50, (0.0, 0.0, 1470.0, 956.0))], &[]);
        assert!(!is_at_its_place(&placed[0], &resized));
    }

    fn page_for(tag: &str, data: Option<serde_json::Value>, app: &str, named: bool) -> String {
        let path =
            std::env::temp_dir().join(format!("allow-shield-{tag}-{}.json", std::process::id()));
        match &data {
            Some(data) => std::fs::write(&path, data.to_string()).unwrap(),
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
        crate::data_cache::invalidate(&path);
        let page = cover_page("file:///blocked.html", &path, app, named, None);
        let _ = std::fs::remove_file(&path);
        page
    }

    #[test]
    fn the_cover_names_the_allow_space_behind_it() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let active =
            |id: &str| json!({"blocklistId": id, "startTime": now, "endTime": now + 60_000});
        let page = page_for(
            "spaces",
            Some(json!({
                "settings": {"eulaAcceptedRevision": 1, "language": "da"},
                "blocklists": [
                    {"id": "a", "name": "Planner", "mode": "allowlist", "apps": ["Notes"]},
                    {"id": "b", "name": "No Chat", "mode": "blocklist", "apps": ["slack"]},
                    {"id": "c", "name": "Sites only", "mode": "allowlist", "apps": []}
                ],
                "activeBlocks": [active("a"), active("b"), active("c")]
            })),
            "Chess",
            false,
        );
        // Only allow spaces that list apps hide apps, so only they are named.
        assert_eq!(
            page,
            format!(
                "file:///blocked.html?app=Chess&id=a&mode=allowlist&name=Planner\
                 &source=activeBlock&endsAt={}&startedAt={now}&lang=da",
                now + 60_000
            )
        );
    }

    #[test]
    fn for_a_blocked_app_the_cover_names_the_block_space_that_lists_it() {
        let block = |id: &str, name: &str, mode: &str, app: &str| json!({"id": id, "name": name, "mode": mode, "apps": [app]});
        let active = |id: &str| json!({"blocklistId": id, "startTime": 1, "endTime": 253402300799999_u64, "isAlwaysOn": true});
        let page = page_for(
            "named",
            Some(json!({
                "settings": {"eulaAcceptedRevision": 1},
                "blocklists": [
                    block("a", "Planner", "allowlist", "Slack"),
                    block("b", "No Chat", "blocklist", "slack"),
                    block("c", "No Games", "blocklist", "Chess")
                ],
                "activeBlocks": [active("a"), active("b"), active("c")]
            })),
            "Slack",
            true,
        );
        assert!(page.contains("app=Slack&id=b&mode=blocklist&name=No%20Chat"));
    }

    #[test]
    fn localised_cover_keeps_the_space_and_deadline_for_an_executable_rule() {
        let path =
            std::env::temp_dir().join(format!("cover-localised-{}.json", std::process::id()));
        let data = json!({
            "blocklists": [{"id":"notes","name":"Work","apps":["Notes"]}],
            "activeBlocks": [{"blocklistId":"notes","startTime":1,"endTime":253402300799999_u64}]
        });
        std::fs::write(&path, data.to_string()).unwrap();
        let page = cover_page(
            "file:///blocked.html",
            &path,
            "Noter",
            true,
            Some(Path::new(
                "/System/Applications/Notes.app/Contents/MacOS/Notes",
            )),
        );
        std::fs::remove_file(path).unwrap();
        assert!(
            page.contains("app=Noter&id=notes&mode=blocklist&name=Work"),
            "{page}"
        );
        assert!(page.contains("&endsAt=253402300799999"));
    }

    #[test]
    fn the_cover_still_has_something_to_show_when_no_space_can_be_named() {
        // Nothing saved that explains the block, and no readable data at all.
        let empty = json!({"settings": {}, "blocklists": [], "activeBlocks": []});
        for (tag, data) in [("unexplained", Some(empty)), ("unreadable", None)] {
            assert_eq!(
                page_for(tag, data.clone(), "Chess", true),
                "file:///blocked.html?app=Chess"
            );
            assert_eq!(
                page_for(tag, data, "Chess", false),
                "file:///blocked.html?app=Chess&mode=allowlist"
            );
        }
    }
}

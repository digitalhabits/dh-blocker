//! "Pause before opening" for apps on macOS and Windows.
//!
//! When a paused app comes to the front, a window with the countdown is laid right
//! over its own window. It shows the same page as a browser does, and marks its
//! address the same way (`opening_pause`), which is how we know that the countdown
//! is over. Then the window goes away, and the app is where it was.
//!
//! The app is hidden (minimised on Windows) only when people say "Not now" or go on
//! to something else. It is never closed; opening it again starts a new countdown. Hiding it first would send people back to
//! the app or full-screen Space they came from, in the middle of the countdown.
//!
//! A real block goes first: `app_watcher` deals with those apps, and a countdown
//! would not open them.
//!
//! In doubt the app stays open: when the frontmost app can't be read, or the window
//! can't be shown. A pause should never turn into a block.
//!
//! Known limit: other windows of the same app are not covered. A click on one of
//! them brings the countdown back in front.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use sysinfo::{Pid, ProcessesToUpdate, System};
use tauri::utils::config::Color;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder};

use crate::allow_indicator::eula_accepted;
use crate::app_watcher::{notify_wake, process_matches_app_label, wait_for_wake, WakePair};
use crate::block_page;
use crate::native_host;
use crate::opening_pause;

mod cover;
mod drag;

const LABEL: &str = "app-pause";
/// Notices changed settings and the end of an app's time; coming to the front wakes
/// us at once.
const IDLE_TICK: Duration = Duration::from_secs(2);
/// While a countdown shows.
const PAUSING_TICK: Duration = Duration::from_millis(200);
/// For a while after every wake. An app that starts comes to the front before it has
/// a window, and only then can it be told what it is.
const ALERT: Duration = Duration::from_millis(1500);
/// While the window of a starting app is still to come.
const STARTING_TICK: Duration = Duration::from_millis(60);
/// The keyboard may take a moment to reach the countdown. Until then its absence
/// means nothing.
const SETTLE: Duration = Duration::from_millis(1500);
/// How long "Well done" stays after "Not now".
const WELL_DONE: Duration = Duration::from_secs(2);
/// Room for the countdown, in points.
const MIN_SIZE: f64 = 480.0;

/// The page opens this when the mouse goes down on it (blocked/pause.js).
const DRAG_LINK: &str = "blocker-drag";
/// The mouse went down on the countdown.
static DRAG: AtomicBool = AtomicBool::new(false);

/// `(x, y, width, height)`, in points on macOS and in pixels on Windows.
type Frame = (f64, f64, f64, f64);

struct Pausing {
    /// As in the settings.
    app: String,
    pid: u32,
    again_minutes: u64,
    /// When, as on the countdown's address.
    started: u64,
    /// Where the app's window is. Unknown at first for an app that is starting.
    frame: Option<Frame>,
    since: Instant,
    /// The countdown has had the keyboard.
    seen: bool,
}

impl Pausing {
    /// Showing the countdown elsewhere first and then moving it would only confuse. An
    /// app that never opens a window still gets it, in the middle of the screen.
    fn waits_for_window(&self) -> bool {
        self.frame.is_none() && self.since.elapsed() < SETTLE
    }
}

/// What people are looking at, as far as a pause is concerned.
#[derive(Debug, Clone, PartialEq)]
enum Front {
    Countdown,
    /// A paused app, by its name in the settings.
    Paused(String),
    Other,
    Unknown,
}

#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    /// Cover the app in front and start its countdown.
    Start,
    /// Put the countdown in front again, with the keyboard.
    Cover,
    /// People went on to something else.
    Close,
}

fn next_step(front: &Front, pausing: Option<&Pausing>, now: Instant) -> Step {
    let Some(pausing) = pausing else {
        return match front {
            Front::Paused(_) => Step::Start,
            _ => Step::Nothing,
        };
    };
    let settling = now.saturating_duration_since(pausing.since) < SETTLE;
    match front {
        Front::Paused(app) if *app == pausing.app => Step::Cover,
        Front::Paused(_) => Step::Start,
        Front::Other if settling && !pausing.seen => Step::Cover,
        Front::Other => Step::Close,
        Front::Countdown | Front::Unknown => Step::Nothing,
    }
}

/// Runs for as long as the app does. Sleeps when no app is paused.
pub fn register(app: &tauri::App) {
    if cfg!(any(feature = "e2e-webdriver", feature = "system-test")) {
        return;
    }
    let app = app.handle().clone();
    let Some(page_url) = block_page::resolve_block_page_url(&app) else {
        return;
    };
    let data_path = crate::commands::canonical_data_path_static();
    let wake: Arc<WakePair> = Arc::new((Mutex::new(false), Condvar::new()));
    #[cfg(target_os = "macos")]
    crate::workspace_events::add_waker(wake.clone());
    #[cfg(target_os = "windows")]
    crate::window_events::add_waker(&wake);
    std::thread::spawn(move || {
        let mut pausing = None;
        let mut before = None;
        let mut woken_at: Option<Instant> = None;
        loop {
            tick(
                &app,
                &data_path,
                &page_url,
                &wake,
                &mut before,
                &mut pausing,
            );
            let next = match &pausing {
                None if woken_at.is_some_and(|at| at.elapsed() < ALERT) => PAUSING_TICK,
                None => IDLE_TICK,
                Some(p) if p.waits_for_window() => STARTING_TICK,
                Some(_) => PAUSING_TICK,
            };
            if wait_for_wake(&wake, next) {
                woken_at = Some(Instant::now());
            }
        }
    });
}

/// `before` is the app people were in, to return to after "Not now".
fn tick(
    app: &AppHandle,
    data_path: &Path,
    page_url: &str,
    wake: &Arc<WakePair>,
    before: &mut Option<u32>,
    pausing: &mut Option<Pausing>,
) {
    let paused = accepted(data_path)
        .then(|| opening_pause::paused_apps(data_path))
        .flatten();
    #[cfg(target_os = "windows")]
    crate::window_events::set_listening_for_pause(paused.is_some());
    let Some((apps, page)) = paused else {
        // Nothing left to pause, so the app under the countdown may be used.
        if pausing.take().is_some() {
            cover::hide(app);
        }
        return;
    };

    let dragged = DRAG.swap(false, Ordering::Relaxed);
    if let Some(p) = pausing.as_mut() {
        if let (true, Some(frame)) = (dragged, p.frame) {
            // Until the mouse is let go.
            p.frame = drag::follow_mouse(app, frame, p.pid).or(p.frame);
        }
        let shown = app
            .get_webview_window(LABEL)
            .and_then(|window| window.url().ok())
            .map_or(String::new(), String::from);
        // Not the countdown before this one, while the page is still loading.
        let started = block_page::query_param(&shown, "startedAt");
        let current = started == Some(p.started.to_string());
        if current && opening_pause::is_finished(&shown, opening_pause::now_ms()) {
            log::info!("app_pause: '{}' may open", p.app);
            opening_pause::open_app(data_path, &p.app, p.again_minutes);
            cover::hide(app);
            cover::bring_forward(p.pid);
            *pausing = None;
            return;
        }
        if current && opening_pause::is_declined(&shown) {
            log::info!("app_pause: not now, hiding '{}'", p.app);
            cover::hide_app(p.pid);
            std::thread::sleep(WELL_DONE);
            cover::hide(app);
            // The click made Blocker the active app.
            if let Some(pid) = *before {
                cover::bring_forward(pid);
            }
            *pausing = None;
            return;
        }
        if !is_running(p.pid) {
            cover::hide(app);
            *pausing = None;
        }
    }

    let (front, found) = if pausing.is_some() && cover::has_keyboard(app) {
        (Front::Countdown, None)
    } else {
        look(app, data_path, apps)
    };
    if let (Front::Countdown, Some(p)) = (&front, pausing.as_mut()) {
        p.seen = true;
    }
    if let (Front::Other, Some((pid, _)), None) = (&front, &found, &pausing) {
        *before = Some(*pid);
    }
    match next_step(&front, pausing.as_ref(), Instant::now()) {
        Step::Nothing => {}
        Step::Start => {
            if let Some(left) = pausing.take() {
                cover::hide_app(left.pid);
            }
            if let (Front::Paused(label), Some((pid, name))) = (front, found) {
                // On Windows that is the title of the window, not of the app.
                let name = if cfg!(target_os = "windows") {
                    &label
                } else {
                    &name
                };
                let started = opening_pause::now_ms();
                let url = block_page::app_pause_url(page_url, name, &page, started);
                if let Err(e) = load(app, &url, wake) {
                    log::warn!("app_pause: could not show the countdown: {e}");
                    return;
                }
                log::info!("app_pause: countdown before '{label}'");
                *pausing = Some(Pausing {
                    app: label,
                    pid,
                    again_minutes: page.again_minutes,
                    started,
                    frame: None,
                    since: Instant::now(),
                    seen: false,
                });
            }
        }
        Step::Cover => {
            if let Some(p) = pausing.as_ref().filter(|p| !p.waits_for_window()) {
                cover::show(app, p.frame);
            }
        }
        Step::Close => {
            if let Some(left) = pausing.take() {
                log::info!("app_pause: people went on, hiding '{}'", left.app);
                cover::hide_app(left.pid);
            }
            cover::hide(app);
        }
    }
    // An app that is starting shows its window a little later, or resizes it.
    if let Some(p) = pausing.as_mut() {
        let frame = cover::frame(p.pid).map(|frame| roomy(frame, cover::scale(app)));
        if frame.is_some() && frame != p.frame {
            p.frame = frame;
            cover::show(app, frame);
        }
    }
}

/// The app in front, with its process and name.
fn look(app: &AppHandle, data_path: &Path, apps: Vec<String>) -> (Front, Option<(u32, String)>) {
    let Some((pid, process, name, exe)) = crate::app_watcher::frontmost_app_pid_and_name() else {
        // Windows does not name Blocker itself as the app in front.
        let ours = cover::our_other_window_in_front(app);
        return (if ours { Front::Other } else { Front::Unknown }, None);
    };
    let exe = exe.as_deref();
    let label = apps
        .into_iter()
        .find(|app| process_matches_app_label(app, &process, exe))
        .filter(|_| !blocked_anyway(data_path, &process, exe));
    let front = label.map_or(Front::Other, Front::Paused);
    (front, Some((pid.as_u32(), name)))
}

fn is_running(pid: u32) -> bool {
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    system.process(pid).is_some()
}

/// Whether a focus space keeps this app away right now.
fn blocked_anyway(data_path: &Path, name: &str, exe: Option<&Path>) -> bool {
    let matches = |app: &String| process_matches_app_label(app, name, exe);
    let allowed = native_host::derive_allowed_apps(data_path);
    native_host::derive_blocked_apps(data_path)
        .iter()
        .any(matches)
        || (!allowed.is_empty() && !allowed.iter().any(matches))
}

/// Nothing runs before the licence is accepted.
fn accepted(data_path: &Path) -> bool {
    crate::data_cache::read(data_path).is_some_and(|data| eula_accepted(&data["settings"]))
}

/// `frame`, or larger around the same middle when the countdown would not fit.
fn roomy((x, y, width, height): Frame, scale: f64) -> Frame {
    let (w, h) = (width.max(MIN_SIZE * scale), height.max(MIN_SIZE * scale));
    (x - (w - width) / 2.0, y - (h - height) / 2.0, w, h)
}

/// The window is made once and then only hidden: closing one that has been turned
/// into a panel crashes on macOS (see `allow_shield`). It starts hidden, and the
/// countdown only runs while it shows.
fn load(app: &AppHandle, page: &str, wake: &Arc<WakePair>) -> tauri::Result<()> {
    let page = Url::parse(page).map_err(tauri::Error::InvalidUrl)?;
    if let Some(window) = app.get_webview_window(LABEL) {
        return window.navigate(page);
    }
    let wake = wake.clone();
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(page))
        .on_navigation(move |url| {
            if url.scheme() != DRAG_LINK {
                return true;
            }
            DRAG.store(true, Ordering::Relaxed);
            notify_wake(&wake);
            false
        })
        .title("Digital Habits: Blocker")
        .background_color(Color(0xf5, 0xf1, 0xea, 0xff))
        .inner_size(720.0, 560.0)
        .center()
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .accept_first_mouse(true)
        .visible(false)
        .focused(false)
        .build()?;
    cover::prepare(&window);
    Ok(())
}

#[cfg(test)]
mod tests;

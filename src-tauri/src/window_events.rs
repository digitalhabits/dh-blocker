//! Window event bridge (Windows).
//!
//! The Windows counterpart of `workspace_events`: it turns two WinEvents into
//! wake-ups for the app watcher, so allow mode does not have to poll several
//! times a second to notice that the user switched to an app it should hide.
//!
//!   - `EVENT_SYSTEM_FOREGROUND`: another window took the foreground. Covers
//!     Alt-Tab, a taskbar click and, in practice, an app launch.
//!   - `EVENT_SYSTEM_MINIMIZEEND`: a window was restored from minimised, which
//!     is how a window the watcher tucked away comes back.
//!
//! The helper daemon listened for the same pair before app blocking moved
//! in-process. The callback only raises the watcher's wake flag; deciding what
//! to hide stays in `app_watcher`, on its own thread.
//!
//! `WINEVENT_OUTOFCONTEXT` delivers events through the message queue of the
//! thread that installed the hooks, so `install()` starts a thread that does
//! nothing but pump messages. It lives for the process lifetime.
//!
//! Events only reach the watcher while it asks for them (`set_listening`),
//! which it does during allow mode and while tracking blocked apps.
//! Otherwise switching windows does not trigger a process refresh.
//!
//! Failure direction: a window that becomes visible without either event is
//! not seen here: one shown behind the foreground window, restored from the
//! tray without taking focus, or uncovered by a virtual-desktop switch.
//! Waking from sleep and unlocking are not reported either. The watcher keeps
//! a timed sweep as a safety net for all of these. If the hooks cannot be
//! installed, or the message loop ever ends, `events_active()` is false and
//! the watcher falls back to its fast polling cadence. Events save power;
//! hiding never depends on them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, MSG,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

/// Shared wake handle: flag + condvar, the same shape `app_watcher` sleeps on.
pub type WakePair = (Mutex<bool>, Condvar);

static INSTALLED: AtomicBool = AtomicBool::new(false);
static EVENTS_ACTIVE: AtomicBool = AtomicBool::new(false);
static LISTENING: AtomicBool = AtomicBool::new(false);
/// The same for paused apps, which are watched outside allow mode too.
static LISTENING_FOR_PAUSE: AtomicBool = AtomicBool::new(false);
// Weak, so a watcher that was stopped and replaced is not kept alive and
// notified for the rest of the process lifetime.
static WAKERS: OnceLock<Mutex<Vec<Weak<WakePair>>>> = OnceLock::new();

fn wakers() -> &'static Mutex<Vec<Weak<WakePair>>> {
    WAKERS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Whether window events should wake the watcher. Off outside allow mode.
pub fn set_listening(on: bool) {
    LISTENING.store(on, Ordering::SeqCst);
}

pub fn set_listening_for_pause(on: bool) {
    LISTENING_FOR_PAUSE.store(on, Ordering::SeqCst);
}

/// True while both hooks are installed and their message loop is running.
pub fn events_active() -> bool {
    EVENTS_ACTIVE.load(Ordering::SeqCst)
}

/// Register a watcher's wake handle; every foreground change or restore
/// raises its flag and notifies its condvar.
pub fn add_waker(w: &Arc<WakePair>) {
    if let Ok(mut g) = wakers().lock() {
        g.push(Arc::downgrade(w));
    }
}

/// Raise every live watcher's wake flag, dropping the ones that are gone.
fn wake_all() {
    let Ok(mut g) = wakers().lock() else {
        return;
    };
    g.retain(|w| {
        let Some(w) = w.upgrade() else {
            return false;
        };
        let (flag, cvar) = &*w;
        if let Ok(mut f) = flag.lock() {
            *f = true;
        }
        cvar.notify_all();
        true
    });
}

unsafe extern "system" fn on_window_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if LISTENING.load(Ordering::SeqCst) || LISTENING_FOR_PAUSE.load(Ordering::SeqCst) {
        wake_all();
    }
}

/// Start the hook thread. Idempotent; safe to call from any thread.
pub fn install() {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("window-events".into())
        .spawn(run_hook_thread);
    if let Err(e) = spawned {
        // Let a later call try again; until then the watcher polls.
        INSTALLED.store(false, Ordering::SeqCst);
        log::warn!("window_events: could not start the hook thread ({e}); polling instead");
    }
}

fn run_hook_thread() {
    // Our own windows never need hiding, so skip the events they raise.
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let hook = |event: u32| unsafe {
        SetWinEventHook(event, event, None, Some(on_window_event), 0, 0, flags)
    };
    let hooks = [
        hook(EVENT_SYSTEM_FOREGROUND),
        hook(EVENT_SYSTEM_MINIMIZEEND),
    ];
    let unhook_all = || {
        for h in hooks.iter().filter(|h| !h.is_invalid()) {
            let _ = unsafe { UnhookWinEvent(*h) };
        }
    };
    // Half a listener would leave restores or switches unseen while the
    // watcher believed it could idle, so it is both hooks or neither.
    if hooks.iter().any(|h| h.is_invalid()) {
        unhook_all();
        log::warn!("window_events: SetWinEventHook failed; polling instead");
        return;
    }
    // Runs however this function is left, a panic included: a dead pump that
    // still claimed to be active would leave the watcher idling on events
    // that never come.
    struct Stopped<F: Fn()>(F);
    impl<F: Fn()> Drop for Stopped<F> {
        fn drop(&mut self) {
            EVENTS_ACTIVE.store(false, Ordering::SeqCst);
            (self.0)();
            // Sweep once now so the watcher re-reads `events_active()` and
            // returns to polling straight away instead of after its sleep.
            wake_all();
            log::warn!("window_events: message loop ended; polling instead");
        }
    }
    let _stopped = Stopped(unhook_all);

    EVENTS_ACTIVE.store(true, Ordering::SeqCst);
    log::info!("window_events: foreground and restore hooks installed");

    let mut msg = MSG::default();
    // GetMessageW returns 0 on WM_QUIT and -1 on error; stop on either.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        unsafe { DispatchMessageW(&msg) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raised(w: &WakePair) -> bool {
        *w.0.lock().unwrap()
    }

    #[test]
    fn a_stopped_watcher_is_forgotten_and_a_live_one_is_woken() {
        let live: Arc<WakePair> = Arc::new((Mutex::new(false), Condvar::new()));
        let stopped: Arc<WakePair> = Arc::new((Mutex::new(false), Condvar::new()));
        add_waker(&live);
        add_waker(&stopped);
        let gone = Arc::downgrade(&stopped);
        drop(stopped);

        wake_all();

        assert!(raised(&live));
        // The registry held the only other reference, and it was weak.
        assert!(gone.upgrade().is_none());
        assert!(wakers()
            .lock()
            .unwrap()
            .iter()
            .all(|w| w.upgrade().is_some()));
    }
}

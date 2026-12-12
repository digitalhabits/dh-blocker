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
//! Failure direction: a window that becomes visible without either event (one
//! shown behind the foreground window, say) is not seen here, so the watcher
//! keeps a timed sweep as a safety net. If the hooks cannot be installed, or
//! the message loop ever ends, `events_active()` is false and the watcher
//! falls back to its fast polling cadence. Events save power; hiding never
//! depends on them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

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
static WAKERS: OnceLock<Mutex<Vec<Arc<WakePair>>>> = OnceLock::new();

fn wakers() -> &'static Mutex<Vec<Arc<WakePair>>> {
    WAKERS.get_or_init(|| Mutex::new(Vec::new()))
}

/// True while both hooks are installed and their message loop is running.
pub fn events_active() -> bool {
    EVENTS_ACTIVE.load(Ordering::SeqCst)
}

/// Register a watcher's wake handle; every foreground change or restore
/// raises its flag and notifies its condvar.
pub fn add_waker(w: Arc<WakePair>) {
    if let Ok(mut g) = wakers().lock() {
        g.push(w);
    }
}

fn wake_all() {
    let Ok(g) = wakers().lock() else {
        return;
    };
    for w in g.iter() {
        let (flag, cvar) = &**w;
        if let Ok(mut f) = flag.lock() {
            *f = true;
        }
        cvar.notify_all();
    }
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
    wake_all();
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
    EVENTS_ACTIVE.store(true, Ordering::SeqCst);
    log::info!("window_events: foreground and restore hooks installed");

    let mut msg = MSG::default();
    // GetMessageW returns 0 on WM_QUIT and -1 on error; stop on either.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        unsafe { DispatchMessageW(&msg) };
    }

    EVENTS_ACTIVE.store(false, Ordering::SeqCst);
    unhook_all();
    // Sweep once now so the watcher re-reads `events_active()` and returns to
    // polling straight away instead of after its current sleep.
    wake_all();
    log::warn!("window_events: message loop ended; polling instead");
}

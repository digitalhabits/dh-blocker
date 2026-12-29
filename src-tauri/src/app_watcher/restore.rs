//! Bringing back what the hide sweep put out of sight.
//!
//! Allow mode hides (macOS) or minimises (Windows) apps that are not
//! allowed, and on macOS block mode hides blocked ones. When that ends, pauses or the watcher stops, exactly those come
//! back, so the user is not left hunting for apps that look closed. Anything
//! that was already hidden or minimised before allow mode touched it is the
//! user's own arrangement and stays as it was.
//!
//! Nothing is brought to the front on macOS, so whatever the user is typing
//! in keeps the keyboard.
//!
//! Failure direction: restoring is a courtesy, not enforcement. If it cannot
//! be done (the app has quit, the window is gone, the state is unusable) the
//! app simply stays hidden or minimised, where one click brings it back.

use std::collections::HashSet;
use std::hash::Hash;
use std::sync::{Mutex, OnceLock};

/// What allow mode itself put out of sight, and nothing else.
#[derive(Default)]
struct PutAway<K: Eq + Hash> {
    items: HashSet<K>,
}

impl<K: Eq + Hash> PutAway<K> {
    /// Record `key` when this sweep is what put it away. Something already
    /// out of sight beforehand was the user's doing (or was recorded on an
    /// earlier sweep, which still stands).
    /// True when it was not on record yet.
    fn note(&mut self, key: K, out_of_sight_before: bool, put_away_now: bool) -> bool {
        put_away_now && !out_of_sight_before && self.items.insert(key)
    }

    /// Hand over everything recorded, leaving nothing behind: each item is
    /// brought back once.
    fn take(&mut self) -> Vec<K> {
        self.items.drain().collect()
    }

    /// Hand over the items `released` picks and keep the rest.
    #[cfg(any(target_os = "macos", test))]
    fn take_where(&mut self, released: impl Fn(&K) -> bool) -> Vec<K> {
        let (out, kept): (Vec<K>, Vec<K>) = self.items.drain().partition(released);
        self.items = kept.into_iter().collect();
        out
    }
}

/// macOS hides whole apps: the process id.
#[cfg(target_os = "macos")]
type Key = u32;
/// Windows minimises single windows: the process id and the window handle.
#[cfg(target_os = "windows")]
type Key = (u32, isize);

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn put_away() -> &'static Mutex<PutAway<Key>> {
    static STATE: OnceLock<Mutex<PutAway<Key>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(PutAway::default()))
}

/// Called by the hide step for each thing it acted on.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(super) fn note(key: Key, out_of_sight_before: bool, put_away_now: bool) -> bool {
    put_away()
        .lock()
        .is_ok_and(|mut g| g.note(key, out_of_sight_before, put_away_now))
}

/// Bring back what `rule` no longer hides, such as when one of two spaces
/// ends. An app that cannot be identified stays hidden until all of them end.
#[cfg(target_os = "macos")]
pub(super) fn restore_released(rule: super::HideRule) {
    let Ok(mut state) = put_away().lock() else {
        return;
    };
    let released = state.take_where(|pid| {
        super::running_app_name_and_path(*pid)
            .is_some_and(|(name, path)| !rule.hides(&name, Some(&path)))
    });
    drop(state);
    if !released.is_empty() {
        bring_back(&released);
    }
}

/// Bring back everything allow mode put away. Cheap when there is nothing,
/// so it can be called on every sweep in which allow mode is off.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(super) fn restore_all() {
    let keys = match put_away().lock() {
        Ok(mut g) => g.take(),
        Err(_) => return,
    };
    if keys.is_empty() {
        return;
    }
    bring_back(&keys);
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn bring_back(pids: &[u32]) {
    use cocoa::base::{id, BOOL, YES};
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    unsafe {
        let Some(class) = Class::get("NSRunningApplication") else {
            return;
        };
        for &pid in pids {
            let app: id = msg_send![class, runningApplicationWithProcessIdentifier: pid as i32];
            if app.is_null() {
                continue; // quit in the meantime
            }
            let hidden: BOOL = msg_send![app, isHidden];
            if hidden != YES {
                continue; // the user already brought it back
            }
            // `unhide` shows the app's windows without activating it. Its
            // answer is not worth reporting: like `hide`, it says NO for
            // requests it goes on to carry out.
            let _: BOOL = msg_send![app, unhide];
            log::info!("app_watcher: no longer blocked; unhid pid={pid}");
        }
    }
}

#[cfg(target_os = "windows")]
fn bring_back(minimised: &[(u32, isize)]) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, SetWindowPos, ShowWindowAsync, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE,
    };

    // Only windows that still exist, still belong to the same process and
    // are still minimised. Each comes back as it was (maximised included)
    // just behind the window the user is in, so it is in view wherever that
    // one does not cover it but takes neither the front nor the keyboard.
    let front = unsafe { GetForegroundWindow() };
    for window in super::collect_user_facing_windows() {
        let key = (window.pid, window.hwnd.0 as isize);
        if window.iconic && minimised.contains(&key) {
            let _ = unsafe { ShowWindowAsync(window.hwnd, SW_SHOWNOACTIVATE) };
            if !front.is_invalid() && front != window.hwnd {
                let _ = unsafe {
                    SetWindowPos(
                        window.hwnd,
                        Some(front),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                    )
                };
            }
            log::info!(
                "app_watcher: allow mode over; restored a window of pid={}",
                window.pid
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PutAway;

    #[test]
    fn only_what_allow_mode_put_away_is_brought_back() {
        let mut state = PutAway::default();
        // Hidden by this sweep: remembered.
        state.note(1_u32, false, true);
        // Already hidden before allow mode touched it: the user's own
        // arrangement, left alone when allow mode ends.
        state.note(2, true, true);
        // The hide was refused: nothing was put away.
        state.note(3, false, false);
        assert_eq!(state.take(), vec![1]);
    }

    #[test]
    fn an_app_hidden_again_on_later_sweeps_stays_remembered() {
        let mut state = PutAway::default();
        state.note(1_u32, false, true);
        // Every later sweep finds it hidden already and hides it again.
        state.note(1, true, true);
        state.note(1, true, true);
        assert_eq!(state.take(), vec![1]);
    }

    #[test]
    fn ending_one_of_two_spaces_brings_back_only_its_apps() {
        let mut state = PutAway::default();
        state.note(1_u32, false, true);
        state.note(2, false, true);
        assert_eq!(state.take_where(|pid| *pid == 1), vec![1]);
        assert_eq!(state.take(), vec![2]);
    }

    #[test]
    fn each_app_is_brought_back_once() {
        let mut state = PutAway::default();
        state.note(1_u32, false, true);
        assert_eq!(state.take(), vec![1]);
        assert!(state.take().is_empty());
    }
}

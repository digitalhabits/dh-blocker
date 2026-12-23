//! What an explicit Windows block has asked each window of an app to do, and
//! when it may conclude that minimizing does not work. No Win32 calls, so the
//! timing rules are tested on every platform.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long a window gets to act on a request before it is asked again.
pub(super) const RETRY_MINIMIZE: Duration = Duration::from_millis(500);
/// How long a window may stay open, counted from its own first request, before
/// minimizing counts as failed. `ShowWindowAsync` waits for the app's UI
/// thread, and one that is busy saving a document needs more than one retry.
pub(super) const GIVE_UP: Duration = Duration::from_secs(3);
/// Count a return only within this time of the last minimize request.
/// Observing the result can take a full retry interval. Starting the clock
/// at that observation could mistake manual restores for automatic ones.
const QUICK_RETURN: Duration = Duration::from_secs(1);
/// Quick returns in a row before minimizing counts as failed. High enough that
/// someone restoring an app by hand gets it minimized again, not closed.
/// Failure direction: an app that waits longer than `QUICK_RETURN` each time
/// is minimized for as long as the block runs and never closed.
const MAX_QUICK_RETURNS: u32 = 10;

#[derive(Debug)]
struct Attempt {
    /// First request since the window was last away.
    first: Instant,
    last: Instant,
    /// Seen minimized or gone since the last request.
    away: bool,
    quick_returns: u32,
    /// Windows denied the request, so asking again cannot help.
    refused: bool,
}

/// Keyed by window handle.
#[derive(Debug, Default)]
pub(super) struct MinimizeAttempts(HashMap<isize, Attempt>);

impl MinimizeAttempts {
    /// Compare with a fresh snapshot of the app's open windows.
    pub(super) fn observe(&mut self, open: &[isize], now: Instant) {
        self.0.retain(|hwnd, attempt| {
            if open.contains(hwnd) {
                if attempt.away {
                    if now.duration_since(attempt.last) > QUICK_RETURN {
                        return false; // A new visit; ask as if for the first time.
                    }
                    attempt.away = false;
                    attempt.quick_returns += 1;
                    attempt.first = now;
                    // Due at once: the user can see the window again.
                    attempt.last = now.checked_sub(RETRY_MINIMIZE).unwrap_or(now);
                }
                return true;
            }
            // Keep the record briefly, so that a quick return is noticed.
            attempt.away = true;
            now.duration_since(attempt.last) <= QUICK_RETURN
        });
    }

    /// The open windows to ask now: new ones, and ones that did not react.
    pub(super) fn take_due(&mut self, open: &[isize], now: Instant) -> Vec<isize> {
        let mut due = Vec::new();
        for &hwnd in open {
            let attempt = self.0.entry(hwnd).or_insert_with(|| {
                due.push(hwnd);
                Attempt {
                    first: now,
                    last: now,
                    away: false,
                    quick_returns: 0,
                    refused: false,
                }
            });
            if now.duration_since(attempt.last) >= RETRY_MINIMIZE {
                attempt.last = now;
                due.push(hwnd);
            }
        }
        due
    }

    pub(super) fn refused(&mut self, hwnd: isize) {
        if let Some(attempt) = self.0.get_mut(&hwnd) {
            attempt.refused = true;
        }
    }

    /// Open windows on which minimizing has failed. One that was only just
    /// opened is never among them, whatever the app's other windows did.
    pub(super) fn stuck(&self, open: &[isize], now: Instant) -> Vec<isize> {
        open.iter()
            .copied()
            .filter(|hwnd| {
                self.0.get(hwnd).is_some_and(|a| {
                    a.refused
                        || a.quick_returns >= MAX_QUICK_RETURNS
                        || now.duration_since(a.first) >= GIVE_UP
                })
            })
            .collect()
    }

    /// When a window that is still open is due another look.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.0
            .values()
            .filter(|a| !a.away)
            .map(|a| (a.last + RETRY_MINIMIZE).min(a.first + GIVE_UP))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: isize = 1;
    const SECOND: isize = 2;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// One sweep: what was asked, and what has failed.
    fn sweep(a: &mut MinimizeAttempts, open: &[isize], now: Instant) -> (Vec<isize>, Vec<isize>) {
        a.observe(open, now);
        let stuck = a.stuck(open, now);
        (a.take_due(open, now), stuck)
    }

    #[test]
    fn a_window_opened_while_another_is_minimizing_gets_its_own_time() {
        let start = Instant::now();
        let mut a = MinimizeAttempts::default();
        assert_eq!(sweep(&mut a, &[MAIN], start), (vec![MAIN], vec![]));
        // The splash is gone and the main window has just appeared.
        assert_eq!(
            sweep(&mut a, &[SECOND], start + ms(300)),
            (vec![SECOND], vec![])
        );
        // Past the splash's deadline, but not past the main window's.
        assert!(sweep(&mut a, &[SECOND], start + GIVE_UP).1.is_empty());
        assert_eq!(
            sweep(&mut a, &[SECOND], start + ms(300) + GIVE_UP).1,
            vec![SECOND]
        );
    }

    #[test]
    fn a_busy_window_is_asked_again_before_minimizing_counts_as_failed() {
        let start = Instant::now();
        let mut a = MinimizeAttempts::default();
        let mut asked = 0;
        for step in 0..6 {
            let now = start + RETRY_MINIMIZE * step;
            let (due, stuck) = sweep(&mut a, &[MAIN], now);
            assert!(stuck.is_empty(), "gave up after {:?}", now - start);
            assert!(sweep(&mut a, &[MAIN], now + ms(100)).0.is_empty());
            assert_eq!(a.deadline(), Some(now + RETRY_MINIMIZE));
            asked += due.len();
        }
        assert_eq!(asked, 6);
        // It reacts at last: nothing left to time, and nothing failed.
        assert_eq!(sweep(&mut a, &[], start + ms(2900)), (vec![], vec![]));
        assert_eq!(a.deadline(), None);
    }

    #[test]
    fn an_app_that_keeps_restoring_itself_ends_up_failed() {
        let mut now = Instant::now();
        let mut a = MinimizeAttempts::default();
        sweep(&mut a, &[MAIN], now);
        for round in 1..=MAX_QUICK_RETURNS {
            now += ms(50);
            sweep(&mut a, &[], now);
            now += ms(200);
            let (due, stuck) = sweep(&mut a, &[MAIN], now);
            assert_eq!(due, vec![MAIN], "an early return must be asked at once");
            assert_eq!(stuck.is_empty(), round < MAX_QUICK_RETURNS);
        }
    }

    #[test]
    fn late_observation_does_not_extend_the_quick_return_window() {
        let mut a = MinimizeAttempts::default();
        let mut now = Instant::now();
        for _ in 0..=MAX_QUICK_RETURNS {
            assert_eq!(sweep(&mut a, &[MAIN], now), (vec![MAIN], vec![]));
            // The first follow-up sees the window minimized. The user restores
            // it 900 ms later, 1.4 seconds after the request.
            sweep(&mut a, &[], now + RETRY_MINIMIZE);
            now += ms(1400);
        }
    }

    #[test]
    fn a_user_restoring_the_app_never_gets_it_closed() {
        let mut now = Instant::now();
        let mut a = MinimizeAttempts::default();
        for _ in 0..MAX_QUICK_RETURNS * 3 {
            assert_eq!(sweep(&mut a, &[MAIN], now), (vec![MAIN], vec![]));
            now += ms(100);
            sweep(&mut a, &[], now);
            now += QUICK_RETURN + ms(100);
        }
    }

    #[test]
    fn a_denied_request_fails_that_window_only() {
        let start = Instant::now();
        let mut a = MinimizeAttempts::default();
        sweep(&mut a, &[MAIN, SECOND], start);
        a.refused(MAIN);
        assert_eq!(a.stuck(&[MAIN, SECOND], start), vec![MAIN]);
        assert!(a.stuck(&[SECOND], start).is_empty());
    }
}

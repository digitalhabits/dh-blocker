//! Dragging the countdown takes the app under it along, as if it were the app's own
//! window.
//!
//! When the app's window can't be moved, neither is the countdown: the app would show
//! next to it. That is so in full screen, for an app run as administrator on Windows,
//! and on macOS as long as Blocker may not use Accessibility. The settings say so
//! (src/opening-pause-settings.js).

use std::time::Duration;

use tauri::AppHandle;

use super::{cover, Frame};
#[cfg(target_os = "macos")]
use macos::{pointer, pressed, AppWindow};
#[cfg(target_os = "windows")]
use win::{pointer, pressed, AppWindow};

const FRAME_TIME: Duration = Duration::from_millis(16);

/// Follows the mouse until its button is let go. Returns where the countdown ends up.
pub(super) fn follow_mouse(app: &AppHandle, countdown: Frame, pid: u32) -> Option<Frame> {
    let start = pointer()?;
    let window = AppWindow::movable(pid)?;
    let mut moved = (0.0, 0.0);
    while pressed() {
        let now = pointer()?;
        let by = (now.0 - start.0, now.1 - start.1);
        if by != moved {
            moved = by;
            window.move_by(by);
            cover::place(app, shifted(countdown, by));
        }
        std::thread::sleep(FRAME_TIME);
    }
    Some(shifted(countdown, moved))
}

fn shifted((x, y, width, height): Frame, by: (f64, f64)) -> Frame {
    (x + by.0, y + by.1, width, height)
}

#[cfg(target_os = "macos")]
mod macos {
    use core_graphics::event::CGEvent;
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

    use super::cover;
    use crate::accessibility::FocusedWindow;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventSourceButtonState(state: CGEventSourceStateID, button: u32) -> bool;
    }

    pub(super) fn pointer() -> Option<(f64, f64)> {
        let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState).ok()?;
        let at = CGEvent::new(source).ok()?.location();
        Some((at.x, at.y))
    }

    pub(super) fn pressed() -> bool {
        // SAFETY: a plain query; 0 is the left button.
        unsafe { CGEventSourceButtonState(CGEventSourceStateID::CombinedSessionState, 0) }
    }

    /// The app's window, and where it was.
    pub(super) struct AppWindow(FocusedWindow, (f64, f64));

    impl AppWindow {
        pub(super) fn movable(pid: u32) -> Option<Self> {
            let covered = cover::frame(pid)?;
            let window = FocusedWindow::of(pid as i32)?;
            let (x, y) = window.position()?;
            // The app may be using another window than the one that is covered.
            let same = (x - covered.0).abs() < 2.0 && (y - covered.1).abs() < 2.0;
            (same && window.move_to(x, y)).then_some(Self(window, (x, y)))
        }

        pub(super) fn move_by(&self, by: (f64, f64)) {
            self.0.move_to(self.1 .0 + by.0, self.1 .1 + by.1);
        }
    }
}

#[cfg(target_os = "windows")]
mod win {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetWindowRect, IsZoomed, SetWindowPos, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER,
    };

    use super::cover;

    pub(super) fn pointer() -> Option<(f64, f64)> {
        let mut at = POINT::default();
        // SAFETY: `at` outlives the call.
        unsafe { GetCursorPos(&mut at) }.ok()?;
        Some((at.x.into(), at.y.into()))
    }

    /// These are the buttons on the mouse itself, which people can have swapped.
    pub(super) fn pressed() -> bool {
        [VK_LBUTTON, VK_RBUTTON]
            .iter()
            // SAFETY: a plain query.
            .any(|button| unsafe { GetAsyncKeyState(button.0.into()) } < 0)
    }

    /// The app's window, and where it was.
    pub(super) struct AppWindow(HWND, (i32, i32));

    impl AppWindow {
        pub(super) fn movable(pid: u32) -> Option<Self> {
            let hwnd = cover::front_window(pid)?;
            // Not `cover::frame`: windows are moved by their invisible border.
            let mut rect = RECT::default();
            // SAFETY: `rect` outlives the call; a stale handle is an error.
            unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
            let window = Self(hwnd, (rect.left, rect.top));
            // SAFETY: a stale handle answers false.
            let maximised = unsafe { IsZoomed(hwnd) }.as_bool();
            (!maximised && window.move_by((0.0, 0.0))).then_some(window)
        }

        /// False when Windows does not let us.
        pub(super) fn move_by(&self, by: (f64, f64)) -> bool {
            let (x, y) = (self.1 .0 + by.0 as i32, self.1 .1 + by.1 as i32);
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
            // SAFETY: a stale handle is an error.
            unsafe { SetWindowPos(self.0, None, x, y, 0, 0, flags) }.is_ok()
        }
    }
}

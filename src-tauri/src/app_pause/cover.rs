//! The countdown window over a paused app, and what becomes of the app, per platform.

#[cfg(target_os = "macos")]
pub(super) use macos::*;
#[cfg(target_os = "windows")]
pub(super) use win::*;

/// Hides it, and empties the page so that the next countdown does not start with
/// this one.
pub(super) fn hide(app: &tauri::AppHandle) {
    use tauri::Manager;
    put_away(app);
    if let (Some(window), Ok(blank)) = (
        app.get_webview_window(super::LABEL),
        tauri::Url::parse("about:blank"),
    ) {
        let _ = window.navigate(blank);
    }
}

/// Whether the countdown is what people are typing in and looking at.
pub(super) fn has_keyboard(app: &tauri::AppHandle) -> bool {
    use tauri::Manager;
    app.get_webview_window(super::LABEL)
        .is_some_and(|window| window.is_focused().unwrap_or(false))
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // Cocoa FFI pending migration to objc2.
mod macos {
    use cocoa::base::{id, nil, BOOL};
    use objc::{class, msg_send, sel, sel_impl};
    use tauri::{AppHandle, Manager, WebviewWindow};
    use tauri_nspanel::{
        objc2_app_kit::NSWindowStyleMask, CollectionBehavior, ManagerExt, PanelLevel,
        WebviewWindowExt,
    };

    use crate::app_pause::{Frame, LABEL};

    /// A panel can take the keyboard without making Blocker the active app. That
    /// would bring our main window along, and switch Spaces to where it is.
    pub(in crate::app_pause) fn prepare(window: &WebviewWindow) {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            round_corners(&target);
            match target.to_panel::<crate::AllowShieldPanel>() {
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
                }
                Err(e) => log::warn!("app_pause: could not make the window a panel: {e:?}"),
            }
        });
    }

    fn round_corners(window: &WebviewWindow) {
        use cocoa::appkit::{NSColor, NSView, NSWindow};
        use cocoa::base::{NO, YES};

        let Ok(ns_window) = window.ns_window() else {
            return;
        };
        let ns_window = ns_window as id;
        // SAFETY: our own live window, on the main thread.
        unsafe {
            ns_window.setOpaque_(NO);
            ns_window.setBackgroundColor_(NSColor::clearColor(nil));
            let view = ns_window.contentView();
            view.setWantsLayer(YES);
            let layer: id = msg_send![view, layer];
            let _: () = msg_send![layer, setCornerRadius: 12.0_f64];
            let _: () = msg_send![layer, setMasksToBounds: YES];
        }
    }

    /// Moves it, whether or not it shows.
    pub(in crate::app_pause) fn place(app: &AppHandle, frame: Frame) {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(window) = handle.get_webview_window(LABEL) {
                crate::allow_shield::fit_to(&window, frame);
            }
        });
    }

    pub(in crate::app_pause) fn show(app: &AppHandle, frame: Option<Frame>) {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Some(window) = handle.get_webview_window(LABEL) else {
                return;
            };
            if let Some(frame) = frame {
                crate::allow_shield::fit_to(&window, frame);
            }
            match handle.get_webview_panel(LABEL) {
                Ok(panel) => {
                    panel.order_front_regardless();
                    panel.make_key_window();
                }
                Err(_) => {
                    let _ = window.show().and_then(|()| window.set_focus());
                }
            }
        });
    }

    pub(in crate::app_pause) fn put_away(app: &AppHandle) {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Ok(panel) = handle.get_webview_panel(LABEL) {
                panel.hide();
            } else if let Some(window) = handle.get_webview_window(LABEL) {
                let _ = window.hide();
            }
        });
    }

    fn running_app(pid: u32) -> Option<id> {
        // SAFETY: a plain lookup that returns an autoreleased object or nil.
        let app: id = unsafe {
            msg_send![class!(NSRunningApplication),
                runningApplicationWithProcessIdentifier: pid as i32]
        };
        (app != nil).then_some(app)
    }

    /// There, `frontmost_app_pid_and_name` names Blocker too.
    pub(in crate::app_pause) fn our_other_window_in_front(_app: &AppHandle) -> bool {
        false
    }

    /// Frames are in points here.
    pub(in crate::app_pause) fn scale(_app: &AppHandle) -> f64 {
        1.0
    }

    pub(in crate::app_pause) fn frame(pid: u32) -> Option<Frame> {
        crate::window_inventory::app_window_frame(pid)
    }

    pub(in crate::app_pause) fn hide_app(pid: u32) {
        if let Some(app) = running_app(pid) {
            // SAFETY: `app` is a live NSRunningApplication.
            let _: BOOL = unsafe { msg_send![app, hide] };
        }
    }

    /// It is usually in front already, under the countdown.
    pub(in crate::app_pause) fn bring_forward(pid: u32) {
        const ACTIVATE_IGNORING_OTHER_APPS: usize = 1 << 1;
        if let Some(app) = running_app(pid) {
            // SAFETY: `app` is a live NSRunningApplication.
            let _: BOOL =
                unsafe { msg_send![app, activateWithOptions: ACTIVATE_IGNORING_OTHER_APPS] };
        }
    }
}

#[cfg(target_os = "windows")]
mod win {
    use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow, ShowWindowAsync,
        SW_MINIMIZE,
    };

    use crate::app_pause::{Frame, LABEL};

    /// The shadow of a window without a title bar adds an invisible border, so that it
    /// would not have the size it is given.
    pub(in crate::app_pause) fn prepare(window: &WebviewWindow) {
        let _ = window.set_shadow(false);
    }

    /// Moves it, whether or not it shows.
    pub(in crate::app_pause) fn place(app: &AppHandle, frame: Frame) {
        if let Some(window) = app.get_webview_window(LABEL) {
            let (x, y, width, height) = frame;
            let _ = window.set_position(PhysicalPosition::new(x, y));
            let _ = window.set_size(PhysicalSize::new(width, height));
        }
    }

    /// Always on top, so it covers the app even if Windows keeps the keyboard with
    /// the app. The next look then asks again.
    pub(in crate::app_pause) fn show(app: &AppHandle, frame: Option<Frame>) {
        if let Some(frame) = frame {
            place(app, frame);
        }
        let Some(window) = app.get_webview_window(LABEL) else {
            return;
        };
        let _ = window.show();
        let _ = app.run_on_main_thread(move || {
            if let Ok(hwnd) = window.hwnd() {
                take_keyboard(hwnd);
            }
        });
    }

    /// Tauri's `set_focus` presses the Alt key when Windows refuses, to be let through.
    /// That key reaches the app under the countdown, which then waits for a shortcut.
    /// Sharing the input of the thread that has the keyboard does without. Main thread
    /// only: that is the window's own.
    fn take_keyboard(hwnd: HWND) {
        // SAFETY: plain calls on our own live window; the threads are detached again.
        unsafe {
            let front = GetForegroundWindow();
            if front == hwnd || SetForegroundWindow(hwnd).as_bool() {
                return;
            }
            let ours = GetCurrentThreadId();
            let theirs = GetWindowThreadProcessId(front, None);
            if theirs != 0 && theirs != ours && AttachThreadInput(theirs, ours, true).as_bool() {
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(theirs, ours, false);
            }
        }
    }

    /// Whether people went to another window of Blocker.
    pub(in crate::app_pause) fn our_other_window_in_front(app: &AppHandle) -> bool {
        let countdown = app
            .get_webview_window(LABEL)
            .and_then(|window| window.hwnd().ok());
        let mut owner = 0u32;
        // SAFETY: `owner` outlives the call; without a window in front it stays 0.
        let front = unsafe {
            let front = GetForegroundWindow();
            GetWindowThreadProcessId(front, Some(&mut owner));
            front
        };
        owner == std::process::id() && Some(front) != countdown
    }

    pub(in crate::app_pause) fn put_away(app: &AppHandle) {
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = window.hide();
        }
    }

    /// Pixels per point.
    pub(in crate::app_pause) fn scale(app: &AppHandle) -> f64 {
        app.get_webview_window(LABEL)
            .and_then(|window| window.scale_factor().ok())
            .unwrap_or(1.0)
    }

    /// The app's open windows, the front one first.
    fn windows_of(pid: u32) -> impl Iterator<Item = HWND> {
        crate::app_watcher::collect_user_facing_windows()
            .into_iter()
            .filter(move |window| window.pid == pid && !window.iconic)
            .map(|window| window.hwnd)
            .filter(move |hwnd| {
                // A closed window's handle may belong to another app by now.
                let mut owner = 0u32;
                // SAFETY: `owner` outlives the call; a stale handle leaves it 0.
                unsafe { GetWindowThreadProcessId(*hwnd, Some(&mut owner)) };
                owner == pid
            })
    }

    pub(in crate::app_pause) fn front_window(pid: u32) -> Option<HWND> {
        windows_of(pid).next()
    }

    /// As people see it, without the invisible border it can be resized by.
    pub(in crate::app_pause) fn frame(pid: u32) -> Option<Frame> {
        let hwnd = front_window(pid)?;
        let mut rect = RECT::default();
        // SAFETY: `rect` is of the size that is given and outlives the call; a stale
        // handle is an error.
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                std::ptr::addr_of_mut!(rect).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
        }
        .ok()?;
        Some((
            rect.left.into(),
            rect.top.into(),
            (rect.right - rect.left).into(),
            (rect.bottom - rect.top).into(),
        ))
    }

    /// Minimised rather than hidden, so a crash can't leave a window unreachable.
    pub(in crate::app_pause) fn hide_app(pid: u32) {
        for hwnd in windows_of(pid) {
            // SAFETY: posts to the window's own thread; a stale handle is ignored.
            let _ = unsafe { ShowWindowAsync(hwnd, SW_MINIMIZE) };
        }
    }

    pub(in crate::app_pause) fn bring_forward(pid: u32) {
        if let Some(hwnd) = front_window(pid) {
            // SAFETY: a stale handle is ignored.
            let _ = unsafe { SetForegroundWindow(hwnd) };
        }
    }
}

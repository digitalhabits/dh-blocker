//! An open hand over the allow window, to show that it can be dragged (macOS).
//!
//! CSS cannot do this here: the window never takes focus, WebKit leaves the
//! cursor alone in such windows, and macOS ignores cursor changes from any app
//! but the active one. The `SetsCursorInBackground` connection property lifts
//! that last limit. It is undocumented, so it is looked up at run time: where
//! it is missing, the pointer stays an arrow and nothing else changes.
#![allow(deprecated)] // Cocoa FFI pending migration to objc2.

use cocoa::base::{id, nil, YES};
use cocoa::foundation::{NSPoint, NSRect};
use core_foundation::{base::TCFType, boolean::CFBoolean, string::CFString};
use objc::declare::ClassDecl;
use objc::runtime::{Object, Sel};
use objc::{class, msg_send, sel, sel_impl};
use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};

// Sizes from src/allow-indicator.html.
const HEADER_HEIGHT: f64 = 40.0;
const DISMISS_WIDTH: f64 = 34.0;

/// Whether the list is open above the bar, as the page last reported.
pub static OPENS_UP: AtomicBool = AtomicBool::new(false);

/// Which cursor belongs at a point, measured from the window's bottom left.
fn cursor_at(x: f64, y: f64, width: f64, height: f64, up: bool) -> &'static str {
    let on_bar = if up {
        y <= HEADER_HEIGHT
    } else {
        y >= height - HEADER_HEIGHT
    };
    if !on_bar {
        "arrow"
    } else if x > width - DISMISS_WIDTH {
        "pointing"
    } else {
        "hand"
    }
}

unsafe fn set_cursor(name: &str) {
    let cursor: id = match name {
        "hand" => msg_send![class!(NSCursor), openHandCursor],
        "pointing" => msg_send![class!(NSCursor), pointingHandCursor],
        _ => msg_send![class!(NSCursor), arrowCursor],
    };
    let _: () = msg_send![cursor, set];
}

extern "C" fn mouse_moved(_: &Object, _: Sel, event: id) {
    unsafe {
        let window: id = msg_send![event, window];
        if window == nil {
            return;
        }
        let at: NSPoint = msg_send![event, locationInWindow];
        let frame: NSRect = msg_send![window, frame];
        let up = OPENS_UP.load(Ordering::Relaxed);
        set_cursor(cursor_at(
            at.x,
            at.y,
            frame.size.width,
            frame.size.height,
            up,
        ));
    }
}

extern "C" fn mouse_exited(_: &Object, _: Sel, _: id) {
    unsafe { set_cursor("arrow") }
}

fn allow_background_cursor() -> bool {
    type Connection = unsafe extern "C" fn() -> i32;
    type SetProperty = unsafe extern "C" fn(i32, i32, *const c_void, *const c_void) -> i32;
    unsafe {
        let connection = libc::dlsym(libc::RTLD_DEFAULT, c"_CGSDefaultConnection".as_ptr());
        let set_property = libc::dlsym(libc::RTLD_DEFAULT, c"CGSSetConnectionProperty".as_ptr());
        if connection.is_null() || set_property.is_null() {
            return false;
        }
        let connection = std::mem::transmute::<*mut c_void, Connection>(connection)();
        let set_property = std::mem::transmute::<*mut c_void, SetProperty>(set_property);
        let key = CFString::from_static_string("SetsCursorInBackground");
        let on = CFBoolean::true_value();
        set_property(
            connection,
            connection,
            key.as_CFTypeRef(),
            on.as_CFTypeRef(),
        ) == 0
    }
}

/// The tracking areas' owner, which they do not retain: made once, never freed.
fn owner() -> Option<id> {
    static OWNER: OnceLock<Option<usize>> = OnceLock::new();
    OWNER
        .get_or_init(|| {
            if !allow_background_cursor() {
                return None;
            }
            let mut decl = ClassDecl::new("DHAllowWindowCursor", class!(NSObject))?;
            unsafe {
                let moved = mouse_moved as extern "C" fn(&Object, Sel, id);
                decl.add_method(sel!(mouseEntered:), moved);
                decl.add_method(sel!(mouseMoved:), moved);
                decl.add_method(
                    sel!(mouseExited:),
                    mouse_exited as extern "C" fn(&Object, Sel, id),
                );
                let owner: id = msg_send![decl.register(), new];
                Some(owner as usize)
            }
        })
        .map(|owner| owner as id)
}

/// Main thread only. `ns_window` must be a live `NSWindow`.
pub unsafe fn install(ns_window: id) {
    let Some(owner) = owner() else {
        return;
    };
    // MouseEnteredAndExited | MouseMoved | ActiveAlways | InVisibleRect
    const OPTIONS: usize = 0x01 | 0x02 | 0x80 | 0x200;
    let view: id = msg_send![ns_window, contentView];
    let bounds: NSRect = msg_send![view, bounds];
    let area: id = msg_send![class!(NSTrackingArea), alloc];
    let area: id =
        msg_send![area, initWithRect: bounds options: OPTIONS owner: owner userInfo: nil];
    let _: () = msg_send![view, addTrackingArea: area];
    let _: () = msg_send![area, release];
    let _: () = msg_send![ns_window, setAcceptsMouseMovedEvents: YES];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_covers_the_bar_but_not_the_close_button_or_list() {
        assert_eq!(cursor_at(20.0, 20.0, 255.0, 40.0, false), "hand");
        assert_eq!(cursor_at(240.0, 20.0, 255.0, 40.0, false), "pointing");
        // Expanded: the bar is at the top, so high y in AppKit's coordinates.
        assert_eq!(cursor_at(20.0, 90.0, 255.0, 108.0, false), "hand");
        assert_eq!(cursor_at(20.0, 30.0, 255.0, 108.0, false), "arrow");
        // Opened upwards, with the bar at the bottom.
        assert_eq!(cursor_at(20.0, 30.0, 255.0, 108.0, true), "hand");
        assert_eq!(cursor_at(20.0, 90.0, 255.0, 108.0, true), "arrow");
    }
}

use std::collections::{HashMap, HashSet};

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::display::{CGDisplayBounds, CGGetActiveDisplayList, CGMainDisplayID};
use core_graphics::geometry::CGRect;
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer,
    kCGWindowListExcludeDesktopElements, kCGWindowListOptionAll, kCGWindowListOptionOnScreenOnly,
    kCGWindowNumber, kCGWindowOwnerPID,
};

/// Ignore tiny overlays/tooltips that shouldn't make a process count as a
/// user-facing window owner for allowlist app enforcement.
const MIN_USER_WINDOW_EDGE: f64 = 50.0;
/// AppKit's full-screen menu-bar reveal window, present only while an app owns
/// a native full-screen Space on that display.
const FULLSCREEN_MENUBAR_LAYER: i64 = 26;
/// The backdrop macOS puts behind a full-screen Space: one above the desktop
/// picture (`kCGDesktopWindowLevel`), and never there on an ordinary desktop.
const FULLSCREEN_BACKDROP_LAYER: i64 = -2_147_483_622;

#[derive(Debug, Clone, Copy, PartialEq)]
struct WindowRecord {
    number: i64,
    owner_pid: u32,
    layer: i64,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    alpha: f64,
}

/// Return the set of PIDs that currently own at least one user-facing window.
///
/// "User-facing" here means a window that is:
///   - layer 0 (the layer normal document/app windows live on — menus,
///     tooltips, status items, and system chrome live on other layers),
///   - at least `MIN_USER_WINDOW_EDGE` points on both edges (drops tiny
///     helper surfaces), and
///   - not fully transparent (`kCGWindowAlpha > 0`) — Electron and some
///     AppKit apps keep permanent invisible layer-0 windows alive even when
///     the user has closed every real window; alpha-0 windows must never
///     make an app count as user-facing.
///
/// Uses `kCGWindowListOptionAll` (not on-screen-only) so minimized windows
/// and windows on other Spaces still count as user-facing.
pub(crate) fn user_facing_window_pids() -> HashSet<u32> {
    let Some(window_info) = copy_window_info(
        kCGWindowListOptionAll | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    ) else {
        return HashSet::new();
    };

    filter_user_facing_window_pids(window_records_from_cf_array(&window_info))
}

/// Where an app's front window is, in the coordinates of `DisplayRect`. Also when
/// the app is hidden, but then its largest window has to do.
pub(crate) fn app_window_frame(pid: u32) -> Option<DisplayRect> {
    let windows = |option| {
        copy_window_info(
            option | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID,
        )
        .map(|info| window_records_from_cf_array(&info))
        .unwrap_or_default()
    };
    front_window_frame(&windows(kCGWindowListOptionOnScreenOnly), pid).or_else(|| {
        let mut all = windows(kCGWindowListOptionAll);
        all.sort_by(|a, b| (b.width * b.height).total_cmp(&(a.width * a.height)));
        front_window_frame(&all, pid)
    })
}

/// The first of an app's windows that is large enough to be the one in use.
fn front_window_frame(records: &[WindowRecord], pid: u32) -> Option<DisplayRect> {
    const MIN_EDGE: f64 = 150.0;
    records
        .iter()
        .find(|r| {
            r.owner_pid == pid
                && r.layer == 0
                && r.alpha > 0.0
                && r.width >= MIN_EDGE
                && r.height >= MIN_EDGE
        })
        .map(|r| (r.x, r.y, r.width, r.height))
}

/// A display's bounds in global points, origin at the top left of the main
/// display: `(x, y, width, height)`.
pub(crate) type DisplayRect = (f64, f64, f64, f64);

/// A window in view in a native full-screen Space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FullscreenWindow {
    /// The window server's number for it, the same for as long as it exists.
    pub number: i64,
    pub pid: u32,
    /// The display's id and bounds.
    pub display: (u32, DisplayRect),
    pub frame: DisplayRect,
}

/// What the displays show right now.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct InView {
    /// Front to back.
    pub fullscreen: Vec<FullscreenWindow>,
    /// Apps with an ordinary window on some desktop.
    pub on_desktops: HashSet<u32>,
    /// Displays that are sliding to or from a full-screen Space right now.
    /// Their windows are on the move and are in neither list above.
    pub sliding: HashSet<u32>,
    /// Blocker's own windows and where they are.
    pub own: HashMap<i64, DisplayRect>,
}

/// Every display shows one Space at a time, so this is per display and does
/// not depend on which app has focus.
pub(crate) fn windows_in_view() -> InView {
    let Some(window_info) = copy_window_info(kCGWindowListOptionOnScreenOnly, kCGNullWindowID)
    else {
        // Failure direction: with no window list, no app looks full screen,
        // so a blocked full-screen app gets no cover this sweep and stays
        // usable. The next sweep asks again.
        log::warn!(
            "window_inventory: window list unavailable; full-screen apps go uncovered this sweep"
        );
        return InView::default();
    };
    sort_windows_in_view(
        &window_records_from_cf_array(&window_info),
        &active_displays(),
    )
}

/// The displays in use, by id. Empty if macOS will not say.
fn active_displays() -> Vec<(u32, DisplayRect)> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != 0 {
        // Failure direction: no display, no cover; asked again next sweep.
        log::warn!("window_inventory: display list unavailable (error {err})");
        return Vec::new();
    }
    ids[..(count as usize).min(ids.len())]
        .iter()
        .map(|&id| {
            let b = unsafe { CGDisplayBounds(id) };
            (id, (b.origin.x, b.origin.y, b.size.width, b.size.height))
        })
        .collect()
}

pub(crate) fn active_display_count() -> usize {
    active_displays().len()
}

/// Height of the main display in points, for turning these top-left
/// coordinates into AppKit's bottom-left ones. `None` if it reads as empty.
pub(crate) fn main_display_height() -> Option<f64> {
    let height = unsafe { CGDisplayBounds(CGMainDisplayID()) }.size.height;
    (height > 0.0).then_some(height)
}

fn overlap(r: &WindowRecord, &(dx, dy, dw, dh): &DisplayRect) -> f64 {
    let w = (r.x + r.width).min(dx + dw) - r.x.max(dx);
    let h = (r.y + r.height).min(dy + dh) - r.y.max(dy);
    if w > 0.0 && h > 0.0 {
        w * h
    } else {
        0.0
    }
}

fn fills(r: &WindowRecord, &(dx, dy, dw, dh): &DisplayRect) -> bool {
    (r.x - dx).abs() <= 1.0
        && (r.y - dy).abs() <= 1.0
        && (r.width - dw).abs() <= 1.0
        && (r.height - dh).abs() <= 1.0
}

fn sort_windows_in_view(records: &[WindowRecord], displays: &[(u32, DisplayRect)]) -> InView {
    let display_of = |r: &WindowRecord| {
        displays
            .iter()
            .map(|d| (overlap(r, &d.1), d))
            .filter(|(area, _)| *area > 0.0)
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, d)| *d)
    };
    let own_pid = std::process::id();
    let mut out = InView::default();
    // The backdrop moves sideways with its Space, by more than the display is
    // wide: there is a gap between Spaces.
    let moving = records.iter().filter(|r| {
        r.layer == FULLSCREEN_BACKDROP_LAYER && !displays.iter().any(|(_, d)| fills(r, d))
    });
    for r in moving {
        let slid_from = displays
            .iter()
            .filter(|(_, (_, y, w, h))| fills(r, &(r.x, *y, *w, *h)));
        out.sliding.extend(slid_from.map(|(id, _)| *id));
    }
    for r in records.iter().filter(|r| r.owner_pid > 0 && r.alpha > 0.0) {
        if r.owner_pid == own_pid {
            out.own.insert(r.number, (r.x, r.y, r.width, r.height));
        }
        if r.layer != 0 || r.width < MIN_USER_WINDOW_EDGE || r.height < MIN_USER_WINDOW_EDGE {
            continue;
        }
        let Some(display) = display_of(r) else {
            continue;
        };
        if out.sliding.contains(&display.0) {
            continue;
        }
        let in_fullscreen_space = records.iter().any(|other| match other.layer {
            FULLSCREEN_BACKDROP_LAYER => fills(other, &display.1),
            // In case a macOS version has no backdrop.
            FULLSCREEN_MENUBAR_LAYER => {
                other.owner_pid == r.owner_pid && display_of(other) == Some(display)
            }
            _ => false,
        });
        // A borderless desktop window can fill the display behind an allowed
        // app. Without a Space marker, try to hide it. If it refuses, leave
        // it visible rather than covering the entire desktop.
        if in_fullscreen_space {
            out.fullscreen.push(FullscreenWindow {
                number: r.number,
                pid: r.owner_pid,
                display,
                frame: (r.x, r.y, r.width, r.height),
            });
        } else {
            out.on_desktops.insert(r.owner_pid);
        }
    }
    out
}

fn window_records_from_cf_array(window_info: &CFArray) -> Vec<WindowRecord> {
    let number_key = unsafe { CFString::wrap_under_get_rule(kCGWindowNumber) };
    let pid_key = unsafe { CFString::wrap_under_get_rule(kCGWindowOwnerPID) };
    let layer_key = unsafe { CFString::wrap_under_get_rule(kCGWindowLayer) };
    let bounds_key = unsafe { CFString::wrap_under_get_rule(kCGWindowBounds) };
    let alpha_key = unsafe { CFString::wrap_under_get_rule(kCGWindowAlpha) };
    let mut out = Vec::new();

    for raw in window_info.get_all_values() {
        let dict: CFDictionary<CFString, CFType> =
            unsafe { TCFType::wrap_under_get_rule(raw as *const _) };

        let Some(owner_pid) = dict
            .find(pid_key.clone())
            .and_then(|value| value.downcast::<CFNumber>())
            .and_then(|n| n.to_i64())
            .and_then(|n| u32::try_from(n).ok())
        else {
            continue;
        };

        let Some(layer) = dict
            .find(layer_key.clone())
            .and_then(|value| value.downcast::<CFNumber>())
            .and_then(|n| n.to_i64())
        else {
            continue;
        };

        let Some(rect) = dict.find(bounds_key.clone()).and_then(|value| {
            let bounds_dict: CFDictionary =
                unsafe { TCFType::wrap_under_get_rule(value.as_CFTypeRef() as *const _) };
            CGRect::from_dict_representation(&bounds_dict)
        }) else {
            continue;
        };

        // Alpha is a required window-list key per Apple's docs, but if it is
        // ever missing, assume opaque rather than dropping a real window —
        // false negatives (missing a real app) are worse here than false
        // positives, which later NSWorkspace-policy intersection still catches.
        let alpha = dict
            .find(alpha_key.clone())
            .and_then(|value| value.downcast::<CFNumber>())
            .and_then(|n| n.to_f64())
            .unwrap_or(1.0);

        // Always there per Apple's docs. Zero never matches a real window.
        let number = dict
            .find(number_key.clone())
            .and_then(|value| value.downcast::<CFNumber>())
            .and_then(|n| n.to_i64())
            .unwrap_or(0);

        out.push(WindowRecord {
            number,
            owner_pid,
            layer,
            x: rect.origin.x,
            y: rect.origin.y,
            width: rect.size.width,
            height: rect.size.height,
            alpha,
        });
    }

    out
}

fn filter_user_facing_window_pids(records: Vec<WindowRecord>) -> HashSet<u32> {
    records
        .into_iter()
        .filter(|record| record.owner_pid > 0)
        .filter(|record| record.layer == 0)
        .filter(|record| record.alpha > 0.0)
        .filter(|record| {
            record.width >= MIN_USER_WINDOW_EDGE && record.height >= MIN_USER_WINDOW_EDGE
        })
        .map(|record| record.owner_pid)
        .collect()
}

#[cfg(test)]
mod tests;

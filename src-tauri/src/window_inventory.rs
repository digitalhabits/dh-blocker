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
    kCGWindowOwnerPID,
};

/// Ignore tiny overlays/tooltips that shouldn't make a process count as a
/// user-facing window owner for allowlist app enforcement.
const MIN_USER_WINDOW_EDGE: f64 = 50.0;
/// AppKit's full-screen menu-bar reveal window layer (`NSToolbarFullScreenWindow`
/// / menu-bar host), present only while an app owns a native macOS full-screen Space.
const FULLSCREEN_MENUBAR_LAYER: i64 = 26;

#[derive(Debug, Clone, Copy, PartialEq)]
struct WindowRecord {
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

/// A display's bounds in global points, origin at the top left of the main
/// display: `(x, y, width, height)`.
pub(crate) type DisplayRect = (f64, f64, f64, f64);

/// The apps that currently own an on-screen native macOS full-screen Space
/// (or a borderless display-filling window), each with the display that
/// window is on, so the cover can go on that display and no other. `None`
/// when the display could not be worked out.
///
/// Uses `kCGWindowListOptionOnScreenOnly` so an app with both a full-screen
/// Space and a normal Desktop window only counts as full-screen while the user
/// is actually viewing its full-screen Space.
pub(crate) fn fullscreen_window_displays() -> HashMap<u32, Option<DisplayRect>> {
    let Some(window_info) = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    ) else {
        // Failure direction: with no window list, no app looks full screen,
        // so a full-screen non-allowed app gets no cover this sweep and stays
        // usable. The next sweep asks again.
        log::warn!(
            "window_inventory: window list unavailable; full-screen apps go uncovered this sweep"
        );
        return HashMap::new();
    };
    let displays = active_display_rects();
    filter_fullscreen_window_displays(&window_records_from_cf_array(&window_info), &displays)
}

/// Where each app can be seen: the area of its largest ordinary window that is
/// on a screen right now, and the whole display when the window is as wide as it.
///
/// Meant for apps macOS says are hidden. Such an app has no window on a screen,
/// except in a full-screen Space, which hiding leaves up. That makes this exact
/// where going by a window's size is not: beside a notch, a full-screen window
/// measures the same as one that is only zoomed.
///
/// Failure direction: without a window list nothing is seen, so nothing is
/// covered until the next sweep.
pub(crate) fn visible_window_areas() -> HashMap<u32, DisplayRect> {
    let Some(window_info) = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    ) else {
        return HashMap::new();
    };
    filter_visible_window_areas(
        &window_records_from_cf_array(&window_info),
        &active_display_rects(),
    )
}

/// Smaller than this it is a leftover panel, not an app to look at.
const MIN_VISIBLE_AREA: f64 = 200.0 * 200.0;

fn filter_visible_window_areas(
    records: &[WindowRecord],
    displays: &[DisplayRect],
) -> HashMap<u32, DisplayRect> {
    let mut largest: HashMap<u32, &WindowRecord> = HashMap::new();
    for r in records {
        let area = r.width * r.height;
        if r.owner_pid == 0 || r.layer != 0 || r.alpha <= 0.0 || area < MIN_VISIBLE_AREA {
            continue;
        }
        let best = largest.entry(r.owner_pid).or_insert(r);
        if area > best.width * best.height {
            *best = r;
        }
    }
    largest
        .into_iter()
        .map(|(pid, r)| {
            let display = displays
                .iter()
                .max_by(|a, b| overlap(r, a).total_cmp(&overlap(r, b)))
                .filter(|d| overlap(r, d) > 0.0 && r.width >= d.2 * 0.95);
            (
                pid,
                display.copied().unwrap_or((r.x, r.y, r.width, r.height)),
            )
        })
        .collect()
}

fn active_display_rects() -> Vec<DisplayRect> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != 0 {
        // Failure direction: borderless full-screen windows are then not
        // recognised (native full-screen Spaces still are, by their layer).
        log::warn!("window_inventory: display list unavailable (error {err})");
        return Vec::new();
    }
    ids[..(count as usize).min(ids.len())]
        .iter()
        .map(|&id| {
            let b = unsafe { CGDisplayBounds(id) };
            (b.origin.x, b.origin.y, b.size.width, b.size.height)
        })
        .collect()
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

fn filter_fullscreen_window_displays(
    records: &[WindowRecord],
    displays: &[DisplayRect],
) -> HashMap<u32, Option<DisplayRect>> {
    // (display, whether a window filling that display said so)
    let mut found: HashMap<u32, (Option<DisplayRect>, bool)> = HashMap::new();
    for r in records.iter().filter(|r| r.owner_pid > 0) {
        let candidate = if r.layer == 0 && r.alpha > 0.0 {
            // A window that fills a display exactly is the best evidence.
            displays
                .iter()
                .find(|&&(dx, dy, dw, dh)| {
                    (r.x - dx).abs() <= 1.0
                        && (r.y - dy).abs() <= 1.0
                        && (r.width - dw).abs() <= 1.0
                        && (r.height - dh).abs() <= 1.0
                })
                .map(|d| (Some(*d), true))
        } else if r.layer == FULLSCREEN_MENUBAR_LAYER {
            // The menu-bar host of a full-screen Space lies along the top of
            // its display: take the display it overlaps most. Going by one
            // corner picked the neighbouring display at a shared edge.
            let best = displays
                .iter()
                .map(|d| (overlap(r, d), d))
                .filter(|(area, _)| *area > 0.0)
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, d)| *d);
            Some((best, false))
        } else {
            None
        };
        let Some((display, exact)) = candidate else {
            continue;
        };
        // Windows come front to back, so the first answer stands unless a
        // later one is better: any display over none, exact over a guess.
        let slot = found.entry(r.owner_pid).or_insert((display, exact));
        if (slot.0.is_none() && display.is_some()) || (!slot.1 && exact) {
            *slot = (display, exact);
        }
    }
    found.into_iter().map(|(pid, (d, _))| (pid, d)).collect()
}

fn window_records_from_cf_array(window_info: &CFArray) -> Vec<WindowRecord> {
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

        out.push(WindowRecord {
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

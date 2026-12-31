use super::{
    filter_user_facing_window_pids, sort_windows_in_view, WindowRecord, FULLSCREEN_BACKDROP_LAYER,
    FULLSCREEN_MENUBAR_LAYER,
};
use std::collections::HashSet;

fn record(owner_pid: u32, layer: i64, width: f64, height: f64) -> WindowRecord {
    WindowRecord {
        number: 0,
        owner_pid,
        layer,
        x: 0.0,
        y: 34.0,
        width,
        height,
        alpha: 1.0,
    }
}

fn transparent_record(owner_pid: u32, width: f64, height: f64) -> WindowRecord {
    WindowRecord {
        number: 0,
        owner_pid,
        layer: 0,
        x: 0.0,
        y: 34.0,
        width,
        height,
        alpha: 0.0,
    }
}

#[test]
fn filter_user_facing_window_pids_keeps_layer_zero_normal_windows() {
    let actual = filter_user_facing_window_pids(vec![record(101, 0, 900.0, 700.0)]);
    let expected = HashSet::from([101]);
    assert_eq!(actual, expected);
}

#[test]
fn filter_user_facing_window_pids_drops_nonzero_layers() {
    let actual = filter_user_facing_window_pids(vec![
        record(101, 3, 900.0, 700.0),
        record(202, 0, 900.0, 700.0),
    ]);
    let expected = HashSet::from([202]);
    assert_eq!(actual, expected);
}

#[test]
fn filter_user_facing_window_pids_drops_tiny_windows() {
    let actual = filter_user_facing_window_pids(vec![
        record(101, 0, 24.0, 300.0),
        record(202, 0, 900.0, 32.0),
        record(303, 0, 900.0, 700.0),
    ]);
    let expected = HashSet::from([303]);
    assert_eq!(actual, expected);
}

#[test]
fn filter_user_facing_window_pids_dedupes_multiple_windows_for_same_pid() {
    let actual = filter_user_facing_window_pids(vec![
        record(101, 0, 900.0, 700.0),
        record(101, 0, 1200.0, 800.0),
        record(202, 0, 900.0, 700.0),
    ]);
    let expected = HashSet::from([101, 202]);
    assert_eq!(actual, expected);
}

#[test]
fn filter_user_facing_window_pids_drops_fully_transparent_windows() {
    // Electron-style apps keep permanent invisible layer-0 windows alive
    // even when the user has closed every real window. Those must never
    // make the app count as user-facing.
    let actual = filter_user_facing_window_pids(vec![
        transparent_record(101, 900.0, 700.0),
        record(202, 0, 900.0, 700.0),
    ]);
    let expected = HashSet::from([202]);
    assert_eq!(actual, expected);
}

#[test]
fn filter_user_facing_window_pids_keeps_pid_with_one_real_window_among_noise() {
    // A single real window is enough, even when the same PID also owns
    // transparent or tiny helper surfaces.
    let actual = filter_user_facing_window_pids(vec![
        transparent_record(101, 900.0, 700.0),
        record(101, 0, 10.0, 10.0),
        record(101, 0, 800.0, 600.0),
    ]);
    let expected = HashSet::from([101]);
    assert_eq!(actual, expected);
}

// The numbers below are what macOS reported on a laptop with a notch and an
// external display above it.
const LAPTOP: (u32, (f64, f64, f64, f64)) = (1, (0.0, 0.0, 1728.0, 1117.0));
const EXTERNAL: (u32, (f64, f64, f64, f64)) = (3, (-284.0, -1080.0, 1920.0, 1080.0));
const DOCK: u32 = 647;

fn window(number: i64, owner_pid: u32, layer: i64, at: (f64, f64, f64, f64)) -> WindowRecord {
    WindowRecord {
        number,
        owner_pid,
        layer,
        x: at.0,
        y: at.1,
        width: at.2,
        height: at.3,
        alpha: 1.0,
    }
}

/// The full-screen Space of app 101 on the laptop, `shift` points to the side.
fn laptop_space(shift: f64) -> Vec<WindowRecord> {
    vec![
        // Below the notch, so it does not fill the display.
        window(11, 101, 0, (shift, 33.0, 1728.0, 1084.0)),
        window(
            12,
            DOCK,
            FULLSCREEN_BACKDROP_LAYER,
            (shift, 0.0, 1728.0, 1117.0),
        ),
    ]
}

#[test]
fn full_screen_apps_are_found_on_every_display() {
    let mut records = laptop_space(0.0);
    records.push(window(21, 202, 0, EXTERNAL.1));
    records.push(window(22, DOCK, FULLSCREEN_BACKDROP_LAYER, EXTERNAL.1));
    let view = sort_windows_in_view(&records, &[LAPTOP, EXTERNAL]);
    let found: Vec<_> = view
        .fullscreen
        .iter()
        .map(|w| (w.number, w.pid, w.display))
        .collect();
    assert_eq!(found, vec![(11, 101, LAPTOP), (21, 202, EXTERNAL)]);
    assert!(view.on_desktops.is_empty() && view.sliding.is_empty());
}

#[test]
fn a_maximised_window_on_a_desktop_is_not_full_screen() {
    let mut records = vec![window(31, 303, 0, (0.0, 34.0, 1728.0, 1083.0))];
    // A full-screen Space on the other display says nothing about this one.
    records.push(window(22, DOCK, FULLSCREEN_BACKDROP_LAYER, EXTERNAL.1));
    let view = sort_windows_in_view(&records, &[LAPTOP, EXTERNAL]);
    assert!(view.fullscreen.is_empty());
    assert_eq!(view.on_desktops, HashSet::from([303]));
}

#[test]
fn a_menu_bar_marker_identifies_full_screen_without_a_backdrop() {
    let records = vec![
        window(11, 101, 0, (0.0, 33.0, 1728.0, 1084.0)),
        window(13, 101, FULLSCREEN_MENUBAR_LAYER, (0.0, 0.0, 1728.0, 33.0)),
        window(21, 202, 0, EXTERNAL.1),
    ];
    let view = sort_windows_in_view(&records, &[LAPTOP, EXTERNAL]);
    let pids: Vec<_> = view.fullscreen.iter().map(|w| w.pid).collect();
    assert_eq!(pids, vec![101]);
    assert_eq!(view.on_desktops, HashSet::from([202]));
}

#[test]
fn a_borderless_game_behind_an_editor_stays_on_the_desktop() {
    let records = [
        window(31, 303, 0, (100.0, 100.0, 520.0, 352.0)),
        window(32, 404, 0, LAPTOP.1),
    ];
    let view = sort_windows_in_view(&records, &[LAPTOP]);
    assert!(view.fullscreen.is_empty());
    assert_eq!(view.on_desktops, HashSet::from([303, 404]));
}

#[test]
fn windows_of_a_sliding_display_count_as_neither() {
    // 1747 is further than the display is wide: there is a gap between Spaces.
    for shift in [101.0, -700.0, 1747.0] {
        let mut records = laptop_space(shift);
        records.push(window(31, 303, 0, (shift - 1700.0, 34.0, 1728.0, 1083.0)));
        records.push(window(21, 202, 0, EXTERNAL.1));
        records.push(window(22, DOCK, FULLSCREEN_BACKDROP_LAYER, EXTERNAL.1));
        let view = sort_windows_in_view(&records, &[LAPTOP, EXTERNAL]);
        assert_eq!(view.sliding, HashSet::from([LAPTOP.0]), "shift {shift}");
        assert!(!view.on_desktops.contains(&101));
        let pids: Vec<_> = view.fullscreen.iter().map(|w| w.pid).collect();
        assert_eq!(pids, vec![202], "the other display is unaffected");
    }
}

#[test]
fn blockers_own_windows_are_listed_with_their_place() {
    let me = std::process::id();
    let records = vec![window(41, me, 3, EXTERNAL.1)];
    let view = sort_windows_in_view(&records, &[LAPTOP, EXTERNAL]);
    assert_eq!(view.own.get(&41), Some(&EXTERNAL.1));
    assert!(view.fullscreen.is_empty() && view.on_desktops.is_empty());
}

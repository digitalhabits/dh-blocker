use super::{filter_fullscreen_window_pids, filter_user_facing_window_pids, WindowRecord};
use std::collections::HashSet;

fn record(owner_pid: u32, layer: i64, width: f64, height: f64) -> WindowRecord {
    WindowRecord {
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

#[test]
fn filter_fullscreen_window_pids_detects_native_fullscreen_and_ignores_maximized_desktop() {
    let displays = [(0.0, 0.0, 1728.0, 1117.0)];
    let records = vec![
        // Maximized desktop window below the 34px menu bar -> NOT full-screen.
        WindowRecord {
            owner_pid: 101,
            layer: 0,
            x: 0.0,
            y: 34.0,
            width: 1728.0,
            height: 1083.0,
            alpha: 1.0,
        },
        // Native macOS full-screen app owns a layer-26 menu-bar host window.
        WindowRecord {
            owner_pid: 202,
            layer: 26,
            x: 0.0,
            y: 0.0,
            width: 1728.0,
            height: 33.0,
            alpha: 0.0,
        },
        // Borderless display-filling full-screen window (e.g. game / non-notched display).
        WindowRecord {
            owner_pid: 303,
            layer: 0,
            x: 0.0,
            y: 0.0,
            width: 1728.0,
            height: 1117.0,
            alpha: 1.0,
        },
    ];
    let actual = filter_fullscreen_window_pids(&records, &displays);
    assert_eq!(actual, HashSet::from([202, 303]));
}

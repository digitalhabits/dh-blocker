use super::{
    filter_fullscreen_window_displays, filter_on_screen_window_pids,
    filter_user_facing_window_pids, WindowRecord,
};
use std::collections::{HashMap, HashSet};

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
fn full_screen_apps_are_found_with_the_display_they_are_on() {
    let laptop = (0.0, 0.0, 1728.0, 1117.0);
    let projector = (1728.0, 0.0, 1920.0, 1080.0);
    let displays = [laptop, projector];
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
    let actual = filter_fullscreen_window_displays(&records, &displays);
    assert_eq!(
        actual,
        HashMap::from([(202, Some(laptop)), (303, Some(laptop))])
    );

    // A full-screen app on the second display is placed there, so the cover
    // goes on that display and leaves the first alone.
    let on_projector = vec![WindowRecord {
        owner_pid: 404,
        layer: 26,
        x: 1728.0,
        y: 0.0,
        width: 1920.0,
        height: 33.0,
        alpha: 0.0,
    }];
    assert_eq!(
        filter_fullscreen_window_displays(&on_projector, &displays),
        HashMap::from([(404, Some(projector))])
    );
    // A window a fraction of a point off the shared edge still belongs to
    // the display it lies on, not the one its corner touches.
    let mut nudged = on_projector.clone();
    nudged[0].x = 1727.5;
    assert_eq!(
        filter_fullscreen_window_displays(&nudged, &displays),
        HashMap::from([(404, Some(projector))])
    );
    // A window filling one display outranks a menu-bar strip that seems to
    // be on another (a display stacked above, say), whichever comes first.
    let disagreeing = vec![
        WindowRecord {
            owner_pid: 505,
            layer: 26,
            x: 0.0,
            y: 1090.0,
            width: 1728.0,
            height: 20.0,
            alpha: 0.0,
        },
        WindowRecord {
            owner_pid: 505,
            layer: 0,
            x: 1728.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
            alpha: 1.0,
        },
    ];
    assert_eq!(
        filter_fullscreen_window_displays(&disagreeing, &displays),
        HashMap::from([(505, Some(projector))])
    );
    // With no display list the app still counts as full screen; the cover
    // then stays where it last was.
    assert_eq!(
        filter_fullscreen_window_displays(&on_projector, &[]),
        HashMap::from([(404, None)])
    );
}

#[test]
fn a_small_panel_does_not_make_an_app_count_as_open() {
    let actual = filter_on_screen_window_pids(vec![
        record(101, 0, 320.0, 240.0),
        record(202, 0, 240.0, 90.0),
        transparent_record(303, 900.0, 700.0),
        record(404, 25, 900.0, 700.0),
    ]);
    assert_eq!(actual, HashSet::from([101]));
}

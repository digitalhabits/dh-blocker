use super::*;
use crate::opening_pause::PausePage;
use serde_json::json;

fn pausing(app: &str, seen: bool, since: Instant) -> Pausing {
    Pausing {
        app: app.into(),
        pid: 1,
        again_minutes: 10,
        started: 0,
        frame: None,
        since,
        seen,
    }
}

#[test]
fn a_paused_app_in_front_starts_its_countdown_and_nothing_else_does() {
    let now = Instant::now();
    assert_eq!(
        next_step(&Front::Paused("Mail".into()), None, now),
        Step::Start
    );
    for front in [Front::Countdown, Front::Other, Front::Unknown] {
        assert_eq!(next_step(&front, None, now), Step::Nothing);
    }
}

#[test]
fn during_the_countdown() {
    let now = Instant::now();
    let fresh = pausing("Mail", false, now);
    let step = |front: Front, p: &Pausing, at: Instant| next_step(&front, Some(p), at);
    // A click on Mail, or on another of its windows.
    assert_eq!(step(Front::Paused("Mail".into()), &fresh, now), Step::Cover);
    assert_eq!(
        step(Front::Paused("Slack".into()), &fresh, now),
        Step::Start
    );
    assert_eq!(step(Front::Countdown, &fresh, now), Step::Nothing);
    // Not people leaving, until it has had the keyboard or had the time to get it.
    assert_eq!(step(Front::Other, &fresh, now), Step::Cover);
    assert_eq!(step(Front::Other, &fresh, now + SETTLE), Step::Close);
    let seen = pausing("Mail", true, now);
    assert_eq!(step(Front::Other, &seen, now), Step::Close);
    assert_eq!(step(Front::Unknown, &seen, now + SETTLE), Step::Nothing);
}

#[test]
fn the_settings_say_which_apps_and_a_focus_space_goes_first() {
    let dir = std::env::temp_dir().join(format!("app-pause-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("redd-block-data.json");
    let write = |data: &serde_json::Value| {
        std::fs::write(&path, data.to_string()).unwrap();
        crate::data_cache::invalidate(&path);
    };
    let mut data = json!({ "blocklists": [], "activeBlocks": [], "schedules": [], "settings": {} });
    write(&data);
    assert!(opening_pause::paused_apps(&path).is_none() && !accepted(&path));

    data["settings"] = json!({ "eulaAcceptedRevision": 1, "openingPause": { "apps": ["WhatsApp", "Mail"], "seconds": 5, "pauseAgainMinutes": 10 } });
    write(&data);
    assert!(accepted(&path));
    let (apps, page) = opening_pause::paused_apps(&path).unwrap();
    assert_eq!(
        (apps.as_slice(), page.seconds),
        (["WhatsApp".to_string(), "Mail".into()].as_slice(), 5)
    );
    assert!(!blocked_anyway(&path, "WhatsApp", None));

    // Open for a while after its countdown, and only that one.
    opening_pause::open_app(&path, "WhatsApp", page.again_minutes);
    assert_eq!(opening_pause::paused_apps(&path).unwrap().0, ["Mail"]);
    assert!(opening_pause::website_blocks(&path).is_empty());

    for (mode, apps, whatsapp, notes) in [
        ("blocklist", ["WhatsApp"], true, false),
        ("allowlist", ["Notes"], true, false),
    ] {
        data["blocklists"] = json!([{ "id": "b", "mode": mode, "websites": [], "apps": apps }]);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        data["activeBlocks"] =
            json!([{ "blocklistId": "b", "startTime": now - 1000, "endTime": now + 3_600_000 }]);
        write(&data);
        assert_eq!(blocked_anyway(&path, "WhatsApp", None), whatsapp, "{mode}");
        assert_eq!(blocked_anyway(&path, "Notes", None), notes, "{mode}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_countdown_takes_the_place_of_the_window() {
    let usual = (100.0, 50.0, 1000.0, 700.0);
    assert_eq!(roomy(usual, 1.0), usual);
    // A small window grows around its middle.
    let small = (500.0, 300.0, 200.0, 400.0);
    assert_eq!(roomy(small, 1.0), (360.0, 260.0, 480.0, 480.0));
}

#[test]
fn the_page_says_when_the_countdown_is_over() {
    let page = PausePage {
        seconds: 10,
        message: "Why?".into(),
        again_minutes: 10,
        language: None,
        just_paused: vec![],
    };
    let url = block_page::app_pause_url("file:///b/blocked.html", "Mail & more", &page, 7);
    assert!(url.contains("mode=pause&app=Mail%20%26%20more&startedAt=7&seconds=10"));
    let finished = |mark: &str| opening_pause::is_finished(&format!("{url}{mark}"), 100_000);
    assert!(finished("#open=99000"));
    // Still counting, answered with "Not now", or a leftover.
    assert!(!finished("") && !finished("#declined") && !finished("#open=1"));
}

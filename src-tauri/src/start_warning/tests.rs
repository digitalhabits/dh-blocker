use super::*;
use serde_json::{json, Value};

const START: u64 = 1_800_000_000_000;

/// The ids `starting` gives at `now_ms` for this data.
fn starting_at(tag: &str, data: &Value, now_ms: u64) -> Vec<String> {
    let path =
        std::env::temp_dir().join(format!("start-warning-{tag}-{}.json", std::process::id()));
    std::fs::write(&path, data.to_string()).unwrap();
    crate::data_cache::invalidate(&path);
    let ids = starting(&path, now_ms)
        .into_iter()
        .map(|b| b.blocklist_id)
        .collect();
    let _ = std::fs::remove_file(&path);
    ids
}

fn spaces(ids: &[&str]) -> Value {
    ids.iter()
        .map(|id| json!({"id": id, "name": id, "mode": "blocklist", "websites": ["a.invalid"], "apps": []}))
        .collect()
}

fn schedule(id: &str, from: u64, until: u64) -> Value {
    json!({"blocklistId": id, "segments": [{"activeFromTimestampMs": from, "activeUntilTimestampMs": until}]})
}

#[test]
fn a_start_is_found_two_minutes_ahead_and_not_later() {
    let data = json!({
        "blocklists": spaces(&["a"]), "activeBlocks": [],
        "schedules": [schedule("a", START, START + 3_600_000)]
    });
    let at = |before: u64| starting_at("lead", &data, START - before);
    assert!(at(121_000).is_empty());
    assert_eq!(at(120_000), ["a"]);
    assert_eq!(at(112_000), ["a"]);
    // The computer wakes up a minute before: "in 2 minutes" would be wrong.
    assert!(at(60_000).is_empty());
    assert!(starting_at("lead", &data, START + 1_000).is_empty());
}

#[test]
fn a_space_that_is_already_on_does_not_start() {
    // Two segments of one space, and a manual session that runs into its start.
    let back_to_back = json!({
        "blocklists": spaces(&["a"]), "activeBlocks": [],
        "schedules": [{"blocklistId": "a", "segments": [
            {"activeFromTimestampMs": START - 3_600_000, "activeUntilTimestampMs": START - 60_000},
            {"activeFromTimestampMs": START, "activeUntilTimestampMs": START + 3_600_000}
        ]}]
    });
    assert!(starting_at("back", &back_to_back, START - 118_000).is_empty());
    let manual = json!({
        "blocklists": spaces(&["a"]),
        "activeBlocks": [{"blocklistId": "a", "startTime": START - 3_600_000, "endTime": START + 60_000}],
        "schedules": [schedule("a", START, START + 3_600_000)]
    });
    assert!(starting_at("manual", &manual, START - 118_000).is_empty());
}

#[test]
fn the_end_of_a_pause_counts_and_a_switched_off_schedule_does_not() {
    let mut data = json!({
        "blocklists": spaces(&["a", "b"]),
        "activeBlocks": [{"blocklistId": "a", "startTime": 1, "endTime": START + 3_600_000,
            "isPaused": true, "pauseEndTime": START}],
        "schedules": [schedule("b", START, START + 3_600_000)]
    });
    data["schedules"][0]["isPaused"] = json!(true);
    assert_eq!(starting_at("pause", &data, START - 118_000), ["a"]);
}

fn texts() -> Texts {
    serde_json::from_value(json!({
        "startTitleFmt": "{name} starts", "blockBodyFmt": "From {time}, blocked.",
        "allowBodyFmt": "From {time}, only allowed.", "resumeTitleFmt": "{name} is back",
        "multiTitleFmt": "{count} start", "multiBodyFmt": "{names} start at {time}.",
        "unnamedSpace": "Your focus space"
    }))
    .unwrap()
}

fn space(name: Option<&str>, emoji: Option<&str>, mode: &str) -> BlockInfo {
    BlockInfo {
        blocklist_id: "x".into(),
        name: name.map(String::from),
        emoji: emoji.map(String::from),
        color: None,
        mode: mode.into(),
        domains: vec![],
        apps: vec![],
        source: "schedule",
        ends_at: None,
        started_at: None,
        pause: None,
    }
}

#[test]
fn the_wording_follows_the_kind_of_start() {
    let say = |spaces: &[BlockInfo], resumes| wording(&texts(), spaces, resumes, "22:00");
    let downtime = space(Some("Downtime"), Some("🌙"), "blocklist");
    let writing = space(Some("Writing"), None, "allowlist");
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        say(std::slice::from_ref(&downtime), false),
        pair("🌙 Downtime starts", "From 22:00, blocked.")
    );
    assert_eq!(
        say(std::slice::from_ref(&writing), true),
        pair("Writing is back", "From 22:00, only allowed.")
    );
    assert_eq!(
        say(&[downtime, writing], false),
        pair("2 start", "🌙 Downtime, Writing start at 22:00.")
    );
    assert_eq!(
        say(&[space(None, None, "blocklist")], false).0,
        "Your focus space starts"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn sends_under_the_id_windows_knows_the_build_by() {
    let store = || Some("Family_abc!App".to_string());
    let id = "com.reddblock";
    assert_eq!(sender_id(store(), id, false), store());
    assert_eq!(sender_id(None, id, false).as_deref(), Some(id));
    assert_eq!(sender_id(None, id, true), None);
}

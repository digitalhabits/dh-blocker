use super::*;

fn room(value: serde_json::Value) -> Room {
    let mut base = serde_json::json!({
        "roomId": "r", "joinEpoch": "e", "installId": "i", "token": "t", "name": "7B Danish",
        "studentName": "S", "startedAt": 0, "endsAt": 60_000, "mode": "allowlist",
        "websites": ["youtube.com"], "apps": [], "leave": { "type": "challenge", "words": 15 },
        "hide": [
            { "site": "youtube.com", "item": "youtubeRelated", "name": "Suggested videos" },
            { "site": "youtube.com", "item": "youtubeShorts", "name": "Shorts" }
        ]
    });
    for (key, item) in value.as_object().unwrap() {
        base[key] = item.clone();
    }
    serde_json::from_value(base).unwrap()
}

#[test]
fn a_room_from_before_hiding_loads_and_hides_nothing() {
    let mut old = serde_json::to_value(room(serde_json::json!({}))).unwrap();
    old.as_object_mut().unwrap().remove("hide");
    let old: Room = serde_json::from_value(old).unwrap();
    assert_eq!(ClassHiding::from_room(&old), None);
}

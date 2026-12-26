use super::*;
use serde_json::json;

static FIXTURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Fixture {
    path: PathBuf,
    started_at: u64,
}

impl Fixture {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let fixture = Self {
            // The clock alone can repeat across tests running side by side.
            path: std::env::temp_dir().join(format!(
                "redd-classroom-{stamp}-{}.json",
                FIXTURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            )),
            started_at: clock_ms(),
        };
        fixture.personal("lesson.example");
        fixture
    }

    fn personal(&self, blocked_site: &str) {
        let now = self.started_at;
        self.write(&self.path, &json!({
            "settings": { "eulaAcceptedRevision": EULA_REVISION },
            "blocklists": [
                { "id": "own-block", "websites": [blocked_site], "apps": ["Lesson Tool"] },
                { "id": "own-allow", "mode": "allowlist", "websites": ["personal.example"], "apps": ["Personal Tool"] }
            ],
            "activeBlocks": [
                { "blocklistId": "own-block", "startTime": now, "endTime": now + 60_000 },
                { "blocklistId": "own-allow", "startTime": now, "endTime": now + 60_000 }
            ]
        }));
    }

    fn write(&self, path: &Path, data: &impl Serialize) {
        crate::commands::write_data_file_atomic(path, &serde_json::to_vec(data).unwrap()).unwrap();
    }

    fn room(&self, mode: Mode, websites: &[&str], apps: &[&str]) -> Room {
        Room {
            room_id: "room-1".into(),
            join_epoch: "epoch-1".into(),
            install_id: "install".into(),
            token: "token".into(),
            name: "Lesson".into(),
            student_name: "Student".into(),
            started_at: self.started_at,
            ends_at: self.started_at + 60_000,
            mode,
            websites: websites.iter().map(|site| site.to_string()).collect(),
            apps: apps.iter().map(|app| app.to_string()).collect(),
            app_labels: Vec::new(),
            leave: Leave::Challenge { words: 15 },
            line: String::new(),
            teacher: String::new(),
            version: 1,
        }
    }

    fn join(&self, room: &Room) {
        save_room(&self.path, room, clock_ms()).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(room_path(&self.path));
    }
}

#[test]
fn saving_a_room_preserves_personal_data_and_requires_acceptance() {
    let fixture = Fixture::new();
    let room = fixture.room(Mode::Blocklist, &["room.example"], &[]);
    fixture.write(&fixture.path, &json!({ "settings": {} }));
    assert!(save_room(&fixture.path, &room, clock_ms()).is_err());
    fixture.personal("personal.example");
    let before = std::fs::read(&fixture.path).unwrap();
    fixture.join(&room);
    assert!(save_room(&fixture.path, &room, clock_ms()).is_err());
    assert!(active_room(&fixture.path, room.ends_at).is_none());
    assert_eq!(std::fs::read(&fixture.path).unwrap(), before);
}

#[test]
fn invalid_room_and_stale_release_do_not_change_enforcement() {
    let fixture = Fixture::new();
    let mut room = fixture.room(Mode::Allowlist, &["room.example"], &[]);
    room.ends_at = room.started_at + MAX_ROOM_MS + 1;
    assert!(save_room(&fixture.path, &room, clock_ms()).is_err());
    fixture.write(&room_path(&fixture.path), &room);
    assert!(active_room(&fixture.path, clock_ms()).is_none());
    room.ends_at -= 1;
    fixture.join(&room);
    assert!(!leave_room_if(&fixture.path, "old-epoch").unwrap());
    assert!(active_room(&fixture.path, clock_ms()).is_some());
    assert!(leave_room_if(&fixture.path, &room.join_epoch).unwrap());
    assert!(active_room(&fixture.path, clock_ms()).is_none());
}

#[test]
fn checks_teacher_code_locally_and_keeps_leading_zeroes() {
    let salt = "0123456789abcdef";
    let hash = format!("{:x}", Sha256::digest(format!("{salt}:0123")));
    assert!(matches_leave_code(" 0123 ", salt, &hash));
    assert!(!matches_leave_code("123", salt, &hash));
    assert!(!matches_leave_code("0124", salt, &hash));
}

#[test]
fn the_code_always_opens_the_way_out_and_typing_only_where_the_teacher_allows_it() {
    let salt = "0123456789abcdef";
    let hash = format!("{:x}", Sha256::digest(format!("{salt}:0123")));
    // As the room service sends them, so the field names are part of the test.
    let leave = |words: serde_json::Value| -> Leave {
        let mut rule = json!({ "type": "code", "salt": salt, "codeHash": hash });
        if !words.is_null() {
            rule["words"] = words;
        }
        serde_json::from_value(rule).unwrap()
    };
    let (locked, typing) = (leave(json!(null)), leave(json!(30)));
    // No typing exit: only the right code leaves.
    assert!(!leave_allowed(&locked, None));
    assert!(!leave_allowed(&locked, Some("")));
    assert!(!leave_allowed(&locked, Some("9999")));
    assert!(leave_allowed(&locked, Some("0123")));
    // A typing exit: the finished challenge leaves without a code, and a wrong code still does not.
    assert!(leave_allowed(&typing, None));
    assert!(leave_allowed(&typing, Some(" ")));
    assert!(leave_allowed(&typing, Some("0123")));
    assert!(!leave_allowed(&typing, Some("9999")));
    assert!(leave_allowed(&Leave::Challenge { words: 15 }, None));

    // The word count is bounded like a plain challenge's.
    let fixture = Fixture::new();
    let mut room = fixture.room(Mode::Blocklist, &["room.example"], &[]);
    room.leave = leave(json!(150));
    assert!(room.is_valid_at(fixture.started_at));
    room.leave = leave(json!(151));
    assert!(!room.is_valid_at(fixture.started_at));
    room.leave = leave(json!(0));
    assert!(!room.is_valid_at(fixture.started_at));
}

#[test]
fn wrong_codes_pause_further_tries() {
    let mut guard = CodeGuard::default();
    guard.record(false, 1_000);
    guard.record(false, 2_000);
    assert!(!guard.locked(2_000));
    guard.record(false, 3_000);
    assert!(guard.locked(3_000));
    assert!(guard.locked(3_000 + CODE_PAUSE_MS - 1));
    assert!(!guard.locked(3_000 + CODE_PAUSE_MS));
    // One more wrong try after the pause starts another; the right code clears the count.
    guard.record(false, 40_000);
    assert!(guard.locked(40_001));
    guard.record(true, 80_000);
    guard.record(false, 80_001);
    assert!(!guard.locked(80_002));
}

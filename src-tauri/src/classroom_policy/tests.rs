use super::*;
use serde_json::json;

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
            path: std::env::temp_dir().join(format!("redd-classroom-{stamp}.json")),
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
            leave: Leave::Challenge { words: 15 },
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

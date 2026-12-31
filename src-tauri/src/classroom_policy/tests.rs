use super::*;
use crate::native_host::{
    classroom_watcher_apps, derive_allowed_apps, derive_blocked_apps, derive_payload,
};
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
            hide: Vec::new(),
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
fn allow_room_replaces_both_personal_lists_and_expiry_restores_current_policy() {
    let fixture = Fixture::new();
    let mut room = fixture.room(Mode::Allowlist, &["www.lesson.example"], &["Lesson Tool"]);
    fixture.join(&room);
    let (blocked, blocks) = derive_payload(&fixture.path);
    assert!(blocked.is_empty());
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].domains, vec!["lesson.example"]);
    assert_eq!(blocks[0].source, "classroom");
    assert!(derive_blocked_apps(&fixture.path).is_empty());
    assert_eq!(derive_allowed_apps(&fixture.path), vec!["Lesson Tool"]);

    fixture.personal("later.example");
    assert_eq!(derive_payload(&fixture.path).1.len(), 1);
    room.started_at -= 60_000;
    room.ends_at = fixture.started_at;
    fixture.write(&room_path(&fixture.path), &room);
    let (blocked, blocks) = derive_payload(&fixture.path);
    assert_eq!(blocked, vec!["later.example"]);
    assert_eq!(blocks.len(), 2);
    assert_eq!(derive_blocked_apps(&fixture.path), vec!["Lesson Tool"]);
    assert_eq!(derive_allowed_apps(&fixture.path), vec!["Personal Tool"]);
}

#[test]
fn allow_room_keeps_personal_app_policy_when_it_lists_only_sites() {
    let fixture = Fixture::new();
    fixture.join(&fixture.room(Mode::Allowlist, &["lesson.example"], &[]));
    assert_eq!(derive_payload(&fixture.path).1.len(), 1);
    assert_eq!(derive_blocked_apps(&fixture.path), vec!["Lesson Tool"]);
    assert_eq!(derive_allowed_apps(&fixture.path), vec!["Personal Tool"]);
}

#[test]
fn allow_room_keeps_personal_website_policy_when_it_lists_only_apps() {
    let fixture = Fixture::new();
    fixture.join(&fixture.room(Mode::Allowlist, &[], &["Lesson Tool"]));
    let (blocked, blocks) = derive_payload(&fixture.path);
    assert_eq!(blocked, vec!["lesson.example"]);
    assert_eq!(blocks.len(), 2);
    assert!(derive_blocked_apps(&fixture.path).is_empty());
    assert_eq!(derive_allowed_apps(&fixture.path), vec!["Lesson Tool"]);
}

#[test]
fn block_room_adds_to_personal_rules_and_survives_clearing_personal_state() {
    let fixture = Fixture::new();
    let room = fixture.room(Mode::Blocklist, &["room.example"], &["Room Tool"]);
    fixture.join(&room);
    assert_eq!(
        derive_payload(&fixture.path).0,
        vec!["lesson.example", "room.example"]
    );
    assert_eq!(
        derive_blocked_apps(&fixture.path),
        vec!["Lesson Tool", "Room Tool"]
    );
    assert_eq!(derive_allowed_apps(&fixture.path), vec!["Personal Tool"]);

    fixture.write(
        &fixture.path,
        &json!({ "settings": { "eulaAcceptedRevision": EULA_REVISION } }),
    );
    assert_eq!(derive_payload(&fixture.path).0, vec!["room.example"]);
    assert_eq!(derive_blocked_apps(&fixture.path), vec!["Room Tool"]);
    assert!(derive_allowed_apps(&fixture.path).is_empty());
}

#[test]
fn teacher_changes_replace_the_rules_and_can_move_the_end_or_change_the_leave_rule() {
    let fixture = Fixture::new();
    let room = fixture.room(Mode::Blocklist, &["room.example"], &[]);
    fixture.join(&room);
    let rules = |version: u64, websites: &[&str]| RoomRules {
        hide: Vec::new(),
        name: " Maths ".into(),
        mode: Mode::Allowlist,
        websites: websites.iter().map(|site| site.to_string()).collect(),
        apps: vec!["Google Chrome".into()],
        app_aliases: Vec::new(),
        line: "Chapter 4".into(),
        teacher: " Ms Christensen ".into(),
        version,
        ends_at: None,
        leave: None,
    };
    let now = clock_ms();
    assert!(!replace_rules(&fixture.path, "other-epoch", rules(2, &["a.example"]), now).unwrap());
    assert!(!replace_rules(&fixture.path, "epoch-1", rules(1, &["a.example"]), now).unwrap());
    assert!(replace_rules(&fixture.path, "epoch-1", rules(2, &["a.example"]), now).unwrap());
    let updated = active_room(&fixture.path, now).unwrap();
    assert_eq!(updated.version, 2);
    assert_eq!(updated.name, "Maths");
    assert_eq!(updated.line, "Chapter 4");
    assert_eq!(updated.teacher, "Ms Christensen");
    assert_eq!(updated.websites, ["a.example"]);
    assert_eq!(updated.apps, ["Google Chrome", "chrome"]);
    // The student is shown the teacher's name for the app, not "chrome" too.
    assert_eq!(updated.display_apps(), ["Google Chrome"]);
    assert_eq!(updated.ends_at, room.ends_at);
    // A change that would leave nothing to enforce is refused and the room stays as it was.
    let mut empty = rules(3, &[]);
    empty.apps.clear();
    assert!(replace_rules(&fixture.path, "epoch-1", empty, now).is_err());
    assert_eq!(active_room(&fixture.path, now).unwrap().version, 2);
    // A new end time and leave rule replace the joined ones; an end already past is refused.
    let mut longer = rules(3, &["a.example"]);
    longer.ends_at = Some(room.ends_at + 30 * 60_000);
    longer.leave = Some(Leave::Challenge { words: 50 });
    assert!(replace_rules(&fixture.path, "epoch-1", longer, now).unwrap());
    let updated = active_room(&fixture.path, now).unwrap();
    assert_eq!(updated.ends_at, room.ends_at + 30 * 60_000);
    assert!(matches!(updated.leave, Leave::Challenge { words: 50 }));
    let mut past = rules(4, &["a.example"]);
    past.ends_at = Some(now - 1);
    assert!(replace_rules(&fixture.path, "epoch-1", past, now).is_err());
}

#[test]
fn a_room_update_brings_the_other_names_its_apps_run_under() {
    let fixture = Fixture::new();
    let room = fixture.room(Mode::Blocklist, &["room.example"], &[]);
    fixture.join(&room);
    // As the check-in reply carries it, so the field name is part of the test.
    let rules: RoomRules = serde_json::from_value(json!({
        "name": "Maths", "mode": "blocklist", "websites": [], "version": 2,
        "apps": ["Roblox", "Google Chrome"],
        "appAliases": [["Roblox", "RobloxPlayerBeta"], ["Google Chrome", "chrome"]],
    }))
    .unwrap();
    let now = clock_ms();
    assert!(replace_rules(&fixture.path, "epoch-1", rules, now).unwrap());
    assert_eq!(
        active_room(&fixture.path, now).unwrap().apps,
        ["Roblox", "RobloxPlayerBeta", "Google Chrome", "chrome"]
    );
    // A server that sends no names still gets the built-in ones.
    let plain: RoomRules = serde_json::from_value(json!({
        "name": "Maths", "mode": "blocklist", "websites": [], "version": 3,
        "apps": ["Microsoft Word"],
    }))
    .unwrap();
    assert!(replace_rules(&fixture.path, "epoch-1", plain, now).unwrap());
    assert_eq!(
        active_room(&fixture.path, now).unwrap().apps,
        ["Microsoft Word", "WINWORD"]
    );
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

#[test]
fn a_classroom_hides_the_apps_it_blocks_and_quits_only_what_the_student_blocked() {
    let fixture = Fixture::new();
    // "Lesson Tool" is also on the student's own block list.
    let room = fixture.room(
        Mode::Blocklist,
        &["room.example"],
        &["Room Tool", "Lesson Tool"],
    );
    fixture.join(&room);
    let (quit, hidden, allowed, allow_on) = classroom_watcher_apps(&fixture.path, &room);
    assert_eq!(quit, ["Lesson Tool"]);
    assert_eq!(hidden, ["Room Tool"]);
    assert_eq!(allowed, ["Personal Tool"]);
    assert!(allow_on);

    // An allow-only classroom names nothing to hide: allow mode already hides the rest.
    let allow_room = fixture.room(Mode::Allowlist, &[], &["Room Tool"]);
    let (quit, hidden, allowed, allow_on) = classroom_watcher_apps(&fixture.path, &allow_room);
    assert!(quit.is_empty() && hidden.is_empty());
    // System Settings is never hidden by a room's allow list.
    assert_eq!(
        allowed,
        ["Room Tool", "System Settings", "System Preferences"]
    );
    assert!(allow_on);

    // A class that needs Focus leaves the way to get it for Safari open.
    let mut room = fixture.room(Mode::Allowlist, &["dr.dk"], &["Room Tool"]);
    room.hide = serde_json::from_str(r#"[{"site":"dr.dk","selector":"aside"}]"#).unwrap();
    let (_, _, allowed, _) = classroom_watcher_apps(&fixture.path, &room);
    for app in ["App Store", "Digital Habits Focus"] {
        assert!(allowed.iter().any(|a| a == app), "{app}");
    }
}

#[test]
fn a_students_own_allow_space_still_hides_system_settings_in_a_room_that_only_blocks() {
    let fixture = Fixture::new();
    let room = fixture.room(Mode::Blocklist, &[], &["Room Tool"]);
    fixture.join(&room);
    let (_, _, allowed, allow_on) = classroom_watcher_apps(&fixture.path, &room);
    assert!(allow_on);
    assert_eq!(allowed, ["Personal Tool"]);
}

#[test]
#[cfg(target_os = "macos")] // the cover is macOS only
fn the_full_screen_cover_speaks_about_the_lesson_when_the_classroom_is_the_reason() {
    use crate::allow_shield::build_shield_payload;

    // A room that allows only some apps is the reason for every hidden app.
    let fixture = Fixture::new();
    fixture.join(&fixture.room(Mode::Allowlist, &[], &["Lesson Tool"]));
    let cover = build_shield_payload(&fixture.path, "Chess", false);
    let room = cover.classroom.expect("the classroom is the reason");
    assert_eq!(room.name, "Lesson");
    assert_eq!(room.ends_at, fixture.started_at + 60_000);
    assert!(!room.blocks_app);
    assert!(cover.space_names.is_empty());

    // A room that blocks apps is the reason for the apps it names. It has no
    // allowed list, which is where the cover used to give up and show nothing.
    let fixture = Fixture::new();
    fixture.join(&fixture.room(Mode::Blocklist, &[], &["Room Tool"]));
    let cover = build_shield_payload(&fixture.path, "Room Tool", true);
    assert!(
        cover
            .classroom
            .expect("the classroom is the reason")
            .blocks_app
    );

    // An app that room does not name is hidden by the student's own focus space.
    let cover = build_shield_payload(&fixture.path, "Chess", false);
    assert_eq!(cover.classroom, None);
    assert_eq!(cover.app_name, "Chess");
}

#[test]
fn a_room_shows_the_teachers_app_names_not_the_names_they_run_under() {
    let fixture = Fixture::new();
    // As the student app saves it on joining: `apps` expanded for matching,
    // `appLabels` as the teacher chose them.
    let mut room = fixture.room(Mode::Blocklist, &[], &["Calculator", "CalculatorApp"]);
    room.app_labels = vec!["Calculator".into()];
    assert_eq!(room.display_apps(), ["Calculator"]);
    // Matching still uses every name.
    assert_eq!(room.app_names().count(), 2);
    // A room saved before labels existed shows what it has.
    room.app_labels.clear();
    assert_eq!(room.display_apps(), ["Calculator", "CalculatorApp"]);
    // The field name is what the student app writes.
    let saved = serde_json::to_value(&room).unwrap();
    assert!(saved.get("appLabels").is_some());
}

/// The addresses a student can open in a class, as the app decides them.
#[test]
fn a_class_opens_and_closes_websites_as_the_teacher_chose() {
    let closed = |mode, websites: &[&str], apps: &[&str], url: &str| {
        let fixture = Fixture::new();
        fixture.write(
            &fixture.path,
            &json!({ "settings": { "eulaAcceptedRevision": EULA_REVISION } }),
        );
        fixture.join(&fixture.room(mode, websites, apps));
        crate::block_page::url_is_blocked(url, &derive_payload(&fixture.path).1)
    };

    let chosen = &["lesson.example", "www.school.example", "docs.google.com"];
    for url in [
        "https://lesson.example",
        "http://lesson.example/page?q=1#part",
        "https://WWW.Lesson.Example/",
        "https://deep.sub.lesson.example/",
        "https://school.example/",
        "https://docs.google.com/document/d/1",
        // Signing in to what was allowed.
        "https://accounts.google.com/",
    ] {
        assert!(!closed(Mode::Allowlist, chosen, &[], url), "open: {url}");
    }
    for url in [
        "https://chatgpt.com/",
        "https://chatgpt.com/codex",
        "https://www.google.com/search?q=lesson.example",
        "https://drive.google.com/",
        "https://notlesson.example/",
        "https://lesson.example.other.example/",
        "https://other.example/?next=https://lesson.example/",
        "https://lesson.example@other.example/",
        "https://93.184.216.34/",
    ] {
        assert!(closed(Mode::Allowlist, chosen, &[], url), "closed: {url}");
    }

    let chosen = &["chatgpt.com", "www.social.example"];
    for url in [
        "https://chatgpt.com/codex",
        "http://www.chatgpt.com",
        "https://CHATGPT.com/",
        "https://m.social.example/",
        "https://chatgpt.com./",
        "https://user@chatgpt.com/",
    ] {
        assert!(closed(Mode::Blocklist, chosen, &[], url), "closed: {url}");
    }
    for url in [
        "https://lesson.example/",
        "https://notchatgpt.com/",
        "https://lesson.example/?about=chatgpt.com",
    ] {
        assert!(!closed(Mode::Blocklist, chosen, &[], url), "open: {url}");
    }

    // Choosing only apps says nothing about websites.
    for mode in [Mode::Allowlist, Mode::Blocklist] {
        assert!(!closed(mode, &[], &["Lesson Tool"], "https://chatgpt.com/"));
    }
}

use std::collections::HashSet;
use std::time::Instant;

use super::*;
use crate::block_page::{
    build_blocked_url, pct_encode, plan_actions, url_is_blocked, Tab, TabAction,
};
use crate::native_host::BlockInfo;

const PAGE: &str = "file:///classroom-blocked/blocked.html";
const VIDEO: &str = "https://www.youtube.com/watch?v=abc";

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

fn class(state: FocusState) -> ClassFocus {
    let hiding = ClassHiding::from_room(&room(serde_json::json!({}))).unwrap();
    let keys = hiding.parts.iter().map(HiddenPart::key).collect();
    let class = match state {
        FocusState::Ready => ClassFocus::new(hiding, "chrome", keys),
        FocusState::Missing => ClassFocus::new(hiding, "chrome", vec![]),
    };
    assert_eq!(class.state, state);
    class
}

fn tab(url: &str) -> Tab {
    Tab {
        window_id: "1".into(),
        tab_ref: 7,
        url: url.into(),
    }
}

/// One tick for a class that allows YouTube only.
fn tick(url: &str, state: FocusState, waited: Duration, private: bool) -> Vec<TabAction> {
    let blocks = [BlockInfo {
        blocklist_id: "classroom:r".into(),
        name: Some("7B Danish".into()),
        emoji: None,
        color: None,
        mode: "allowlist".into(),
        domains: vec!["youtube.com".into()],
        apps: vec![],
        source: "classroom",
        ends_at: Some(60_000),
        started_at: Some(0),
    }];
    let tabs = [tab(url)];
    let mut actions = plan_actions(&tabs, &blocks, PAGE);
    let now = Instant::now() + Duration::from_secs(60);
    let private: HashSet<String> = private.then(|| "1".to_string()).into_iter().collect();
    let since = (state == FocusState::Missing).then(|| now - waited);
    adjust(
        &tabs,
        &mut actions,
        PAGE,
        &class(state),
        since,
        &private,
        now,
    );
    actions
}

const LONG: Duration = Duration::from_secs(30);

#[test]
fn hides_only_on_the_sites_a_class_allows() {
    let hiding = |value| {
        ClassHiding::from_room(&room(value))
            .map(|h| h.parts.iter().map(HiddenPart::key).collect::<Vec<_>>())
    };
    assert_eq!(
        hiding(serde_json::json!({})).unwrap(),
        ["youtube.com youtubeRelated", "youtube.com youtubeShorts"]
    );
    let picked = serde_json::json!([
        { "site": "da.wikipedia.org", "selector": "#sidebar > div", "name": "Menu" },
        { "site": "notwikipedia.org", "selector": "main", "name": "Main" }
    ]);
    assert_eq!(
        hiding(serde_json::json!({ "websites": ["wikipedia.org"], "hide": picked })).unwrap(),
        ["da.wikipedia.org #sidebar > div"]
    );
    assert_eq!(hiding(serde_json::json!({ "mode": "blocklist" })), None);
    assert_eq!(hiding(serde_json::json!({ "websites": ["dr.dk"] })), None);
}

/// Focus that cannot hide one part keeps that site closed, not every site.
#[test]
fn each_site_waits_for_its_own_parts_only() {
    let hiding = ClassHiding::from_room(&room(serde_json::json!({
        "websites": ["youtube.com", "dr.dk"],
        "hide": [
            { "site": "youtube.com", "item": "youtubeLater", "name": "Later" },
            { "site": "dr.dk", "selector": "aside", "name": "Most read" }
        ]
    })))
    .unwrap();
    let class = ClassFocus::new(hiding, "chrome", vec!["dr.dk aside".into()]);
    let now = Instant::now() + Duration::from_secs(60);
    let closed = |url: &str| {
        let mut actions = vec![];
        let since = Some(now - LONG);
        adjust(
            &[tab(url)],
            &mut actions,
            PAGE,
            &class,
            since,
            &HashSet::new(),
            now,
        );
        !actions.is_empty()
    };
    assert!(closed(VIDEO));
    assert!(closed("https://m.youtube.com/"));
    assert!(!closed("https://www.dr.dk/nyheder"));
}

#[test]
fn a_room_from_before_hiding_loads_and_hides_nothing() {
    let mut old = serde_json::to_value(room(serde_json::json!({}))).unwrap();
    old.as_object_mut().unwrap().remove("hide");
    let old: Room = serde_json::from_value(old).unwrap();
    assert_eq!(ClassHiding::from_room(&old), None);
}

#[test]
fn youtube_opens_when_focus_hides_what_was_asked() {
    assert!(tick(VIDEO, FocusState::Ready, LONG, false).is_empty());
}

#[test]
fn youtube_closes_without_focus_after_a_moment_to_answer() {
    assert!(tick(VIDEO, FocusState::Missing, Duration::from_secs(2), false).is_empty());
    let actions = tick(VIDEO, FocusState::Missing, LONG, false);
    assert_eq!(actions.len(), 1);
    let target = &actions[0].2;
    assert!(target.starts_with(PAGE), "{target}");
    assert!(target.contains("&focus=missing&browser=chrome"), "{target}");
    assert!(target.contains("&name=7B%20Danish"), "{target}");
}

#[test]
fn a_private_window_closes_even_with_focus_and_without_waiting() {
    for state in [FocusState::Ready, FocusState::Missing] {
        let actions = tick(VIDEO, state, Duration::ZERO, true);
        assert_eq!(actions.len(), 1);
        assert!(actions[0].2.contains("&focus=private"));
    }
}

#[test]
fn the_waiting_page_goes_back_to_youtube_only_once_focus_answers() {
    let parked = page_url(PAGE, VIDEO, &class(FocusState::Missing), "missing");
    assert!(tick(&parked, FocusState::Missing, LONG, false).is_empty());
    let actions = tick(&parked, FocusState::Ready, LONG, false);
    assert_eq!(actions[0].2, VIDEO);
}

#[test]
fn other_sites_keep_following_the_class() {
    let actions = tick("https://reddit.com/", FocusState::Missing, LONG, false);
    assert_eq!(actions.len(), 1);
    assert!(!actions[0].2.contains("focus="));
    assert!(tick(
        "https://music.youtube.com/",
        FocusState::Missing,
        LONG,
        false
    )
    .is_empty());
}

#[test]
fn only_focus_opens_in_the_extension_store() {
    let open = |url: &str| tick(url, FocusState::Missing, LONG, false).is_empty();
    let id = crate::native_host_install::CHROMIUM_EXT_ID;
    let store = "https://chromewebstore.google.com";
    assert!(open(&format!(
        "{store}/detail/redd-focus-hide-distracti/{id}"
    )));
    assert!(open(&format!("{store}/detail/{id}?hl=da")));
    assert!(!open(&format!("{store}/")));
    assert!(!open(&format!("{store}/detail/some-game/abcdef")));
    assert!(!open(&format!("{store}/detail/some-game/abcdef?x=/{id}")));
    assert!(!open(&format!("{store}/search/{id}")));
    assert!(!open(&format!("https://evil.example/detail/x/{id}")));
}

/// In the EU a fresh browser is sent through Google's cookie question on its
/// way to the store. Closing that left the student unable to add Focus.
#[test]
fn the_cookie_question_opens_on_the_way_to_focus_only() {
    let open = |url: &str| tick(url, FocusState::Missing, LONG, false).is_empty();
    let id = crate::native_host_install::CHROMIUM_EXT_ID;
    let focus = pct_encode(&format!(
        "https://chromewebstore.google.com/detail/redd-focus-hide-distracti/{id}"
    ));
    let consent = "https://consent.google.com";
    assert!(open(&format!("{consent}/ml?continue={focus}&gl=DK")));
    assert!(open(&format!("{consent}/c/o?hl=en-US&continue={focus}")));
    assert!(!open(&format!("{consent}/")));
    let game = pct_encode("https://chromewebstore.google.com/detail/some-game/abcdef");
    assert!(!open(&format!("{consent}/ml?continue={game}")));
    assert!(!open(&format!(
        "{consent}/ml?continue={}",
        pct_encode("https://www.google.com/search?q=games")
    )));
    assert!(!open(&format!("https://evil.example/ml?continue={focus}")));
}

#[test]
fn focus_can_be_added_whatever_the_class_blocks() {
    let block = |mode: &str, domain: &str| BlockInfo {
        blocklist_id: "classroom:r".into(),
        name: None,
        emoji: None,
        color: None,
        mode: mode.into(),
        domains: vec![domain.into()],
        apps: vec![],
        source: "classroom",
        ends_at: None,
        started_at: None,
    };
    let chrome = format!(
        "https://chromewebstore.google.com/detail/x/{}",
        crate::native_host_install::CHROMIUM_EXT_ID
    );
    let firefox = "https://addons.mozilla.org/da/firefox/addon/digitalhabits-focus/";
    // No YouTube in either class, so nothing is hidden and Focus is not asked for.
    for blocks in [
        [block("allowlist", "wikipedia.org")],
        [block("blocklist", "google.com")],
    ] {
        assert!(!url_is_blocked(&chrome, &blocks));
        assert!(url_is_blocked(
            "https://chromewebstore.google.com/",
            &blocks
        ));
    }
    let allow = [block("allowlist", "wikipedia.org")];
    assert!(!url_is_blocked(firefox, &allow));
    let safari = "https://apps.apple.com/dk/app/digital-habits-focus/id1660218371";
    assert!(!url_is_blocked(safari, &allow));
    assert!(url_is_blocked(
        "https://apps.apple.com/dk/app/some-game/id1",
        &allow
    ));
    assert!(url_is_blocked(
        "https://addons.mozilla.org/da/firefox/addon/some-game/",
        &allow
    ));
}

#[test]
fn a_confirmation_counts_while_fresh() {
    let path = std::env::temp_dir().join(format!("redd-focus-{}.json", std::process::id()));
    let both = ["youtube.com youtubeRelated", "dr.dk aside"].map(String::from);
    assert!(confirmed(&path, "chrome").is_empty());
    confirm(&path, "chrome", &both).unwrap();
    assert_eq!(confirmed(&path, "chrome"), both);
    assert!(confirmed(&path, "edge").is_empty(), "another browser");
    let file = confirmation_path(&path, "chrome");
    let old = std::time::SystemTime::now() - CONFIRM_FRESH * 2;
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert!(confirmed(&path, "chrome").is_empty(), "Focus went quiet");
    std::fs::remove_file(file).unwrap();
}

#[test]
#[cfg(target_os = "macos")]
fn safari_is_told_what_a_class_hides_and_then_nothing() {
    let folder = std::env::temp_dir().join(format!("redd-focus-safari-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let hiding = ClassHiding::from_room(&room(serde_json::json!({}))).unwrap();
    share(&folder, Some(&hiding)).unwrap();
    let told: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join(SAFARI_ASK)).unwrap()).unwrap();
    assert_eq!(told, serde_json::to_value(&hiding).unwrap());

    // As Focus's app writes it.
    let answer = folder.join(SAFARI_ANSWER);
    std::fs::write(&answer, r#"{"hiding":["dr.dk aside"]}"#).unwrap();
    assert_eq!(
        read_confirmation(&answer, CONFIRM_FRESH_SAFARI),
        ["dr.dk aside"]
    );

    share(&folder, None).unwrap();
    share(&folder, None).unwrap();
    assert!(!folder.join(SAFARI_ASK).exists());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn ordinary_block_pages_are_left_alone() {
    let parked = build_blocked_url(PAGE, "https://reddit.com/", &[]);
    assert!(tick(&parked, FocusState::Missing, LONG, false).is_empty());
}

/// One look at a Windows address bar in a class that allows YouTube only.
fn bar(text: &str, planned: Option<&str>, state: FocusState, waited: Duration) -> Option<String> {
    let now = Instant::now();
    let since = (state == FocusState::Missing).then(|| now - waited);
    let planned = planned.map(String::from);
    adjust_address_bar(text, planned, PAGE, &class(state), since, now)
}

#[test]
fn a_windows_address_bar_follows_the_same_rules() {
    let long = GRACE + Duration::from_secs(1);
    // Browsers leave "https://" out of the bar.
    let site = "youtube.com/watch?v=1";
    assert_eq!(bar(site, None, FocusState::Ready, long), None);
    assert_eq!(bar(site, None, FocusState::Missing, Duration::ZERO), None);
    let closed = bar(site, None, FocusState::Missing, long).unwrap();
    assert!(closed.starts_with(PAGE) && closed.contains("focus=missing"));

    // The ordinary plan would reopen it: the class allows the site.
    let back = Some("https://youtube.com/watch?v=1");
    assert_eq!(bar(&closed, back, FocusState::Missing, long), None);
    assert_eq!(bar(&closed, back, FocusState::Ready, long).as_deref(), back);
}

#[test]
fn a_windows_address_bar_elsewhere_keeps_the_ordinary_plan() {
    let long = GRACE + Duration::from_secs(1);
    let page = Some("file:///C:/x/blocked.html?u=reddit.com");
    for text in ["reddit.com", "", "just typing"] {
        let kept = bar(text, page, FocusState::Missing, long);
        assert_eq!(kept.as_deref(), page, "{text}");
        assert_eq!(bar(text, None, FocusState::Missing, long), None, "{text}");
    }
}

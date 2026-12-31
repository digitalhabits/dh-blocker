use super::*;
use crate::block_page::{build_blocked_url, plan_actions, Tab};
use serde_json::json;

const PAGE: &str = "file:///Applications/Blocker.app/blocked/blocked.html";

/// A data file of its own, removed again when the test is over.
struct Data(PathBuf);

impl Data {
    fn new(name: &str, data: Value) -> Self {
        let dir = std::env::temp_dir().join(format!("opening-pause-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("redd-block-data.json");
        std::fs::write(&path, data.to_string()).unwrap();
        Self(path)
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn settings(websites: &[&str], again: u64) -> Value {
    json!({ "blocklists": [], "activeBlocks": [], "schedules": [], "settings": { "language": "da",
        "openingPause": { "websites": websites, "seconds": 15, "message": "Hvorfor?", "pauseAgainMinutes": again } } })
}

/// Block `blocked` right now, on top of what is paused.
fn with_block(mut data: Value, mode: &str, blocked: &[&str]) -> Value {
    data["blocklists"] =
        json!([{ "id": "b", "name": "Deep work", "mode": mode, "websites": blocked, "apps": [] }]);
    let now = now_ms();
    data["activeBlocks"] =
        json!([{ "blocklistId": "b", "startTime": now - 1000, "endTime": now + 3_600_000 }]);
    data
}

fn plan(url: &str, blocks: &[BlockInfo]) -> Option<String> {
    let tab = Tab {
        window_id: "1".into(),
        tab_ref: 1,
        url: url.into(),
    };
    plan_actions(&[tab], blocks, PAGE)
        .pop()
        .map(|(_, _, target)| target)
}

fn finished(site: &str, at: u64, blocks: &[BlockInfo]) -> String {
    format!("{}#open={at}", build_blocked_url(PAGE, site, blocks))
}

#[test]
fn a_paused_site_goes_to_the_countdown_and_others_are_left_alone() {
    let data = Data::new("goes", settings(&["www.instagram.com"], 10));
    let blocks = website_blocks(&data.0);
    let target = plan("https://www.instagram.com/reels", &blocks).unwrap();
    for part in [
        "mode=pause",
        "seconds=15",
        "again=10",
        "message=Hvorfor%3F",
        "lang=da",
    ] {
        assert!(target.contains(part), "{part} is missing in {target}");
    }
    assert_eq!(plan(&target, &blocks), None, "it stays there meanwhile");
    assert_eq!(plan("https://example.com/", &blocks), None);
}

#[test]
fn after_the_countdown_the_site_is_open_also_for_the_next_look() {
    let data = Data::new("opens", settings(&["instagram.com", "reddit.com"], 10));
    let mut blocks = website_blocks(&data.0);
    let page = finished("https://www.instagram.com/p/1", now_ms(), &blocks);
    let_finished_through(&data.0, [page.as_str()].into_iter(), PAGE, &mut blocks);
    // Paused since the first look, so the page was open before.
    assert_eq!(
        plan(&page, &blocks),
        Some(crate::block_page::way_back(&page))
    );

    let next = website_blocks(&data.0);
    assert_eq!(plan("https://instagram.com/", &next), None);
    assert!(
        plan("https://reddit.com/", &next).is_some(),
        "only that site is open"
    );
}

#[test]
fn an_unfinished_or_old_countdown_opens_nothing() {
    let data = Data::new("old", settings(&["instagram.com"], 10));
    let mut blocks = website_blocks(&data.0);
    let site = "https://instagram.com/";
    let pages = [
        build_blocked_url(PAGE, site, &blocks),
        finished(site, now_ms() - 2 * FINISHED_LIFETIME_MS, &blocks),
        format!(
            "https://example.com/?mode=pause&u=https%3A%2F%2Finstagram.com#open={}",
            now_ms()
        ),
    ];
    let_finished_through(&data.0, pages.iter().map(String::as_str), PAGE, &mut blocks);
    assert!(plan(site, &blocks).is_some());
}

#[test]
fn it_pauses_again_when_the_time_is_up() {
    let data = settings(&["instagram.com"], 10);
    let open = json!({ "instagram.com": 5_000 })
        .as_object()
        .cloned()
        .unwrap();
    assert!(pause_block(&data, &open, 4_999).is_none());
    assert!(pause_block(&data, &open, 5_000).is_some());
    assert_eq!(open_until(1_000, 10), 601_000);
    // "Tomorrow" is the coming midnight.
    let now = now_ms();
    let midnight = open_until(now, 0);
    assert!(midnight > now && midnight <= now + DAY_MS);
    let (_, h, m, _) = native_host::local_time_components_full(midnight + 1000).unwrap();
    assert!((h, m) == (0, 0) || h == 1 || h == 23, "{h}:{m}");
}

#[test]
fn a_block_wins_over_a_pause_and_the_tab_follows_when_that_changes() {
    let site = "https://instagram.com/";
    let paused = Data::new("wins-paused", settings(&["instagram.com"], 10));
    let countdown = plan(site, &website_blocks(&paused.0)).unwrap();
    for (name, mode, sites) in [
        ("block", "blocklist", ["instagram.com"]),
        ("allow", "allowlist", ["wikipedia.org"]),
    ] {
        let both = Data::new(
            &format!("wins-{name}"),
            with_block(settings(&["instagram.com"], 10), mode, &sites),
        );
        let mut blocks = website_blocks(&both.0);
        let blocked = plan(site, &blocks).unwrap();
        assert!(blocked.contains(&format!("mode={mode}")), "{blocked}");
        // A tab waiting at the countdown goes to the block page, and back afterwards.
        assert_eq!(plan(&countdown, &blocks).as_deref(), Some(blocked.as_str()));
        let pauses = website_blocks(&paused.0);
        assert_eq!(plan(&blocked, &pauses), plan(site, &pauses));
        // A countdown that ended just as the block started does not open the site.
        let page = finished(site, now_ms(), &website_blocks(&paused.0));
        let_finished_through(&both.0, [page.as_str()].into_iter(), PAGE, &mut blocks);
        assert_eq!(plan(&page, &blocks).as_deref(), Some(blocked.as_str()));
    }
}

#[test]
fn a_pause_is_not_a_focus_space() {
    let data = Data::new("not-a-space", settings(&["instagram.com"], 10));
    let (domains, blocks) = native_host::derive_payload(&data.0);
    assert!(domains.is_empty() && blocks.is_empty());
}

/// The decision as it was before pauses existed.
fn plan_without_pauses(url: &str, blocks: &[BlockInfo]) -> Option<String> {
    use crate::block_page::{original_url_from_block_page, url_is_blocked, way_back};
    let is_http = |url: &str| url.starts_with("http://") || url.starts_with("https://");
    if is_block_page_url(url, PAGE) {
        return original_url_from_block_page(url)
            .filter(|original| is_http(original) && !url_is_blocked(original, blocks))
            .map(|_| way_back(url));
    }
    (is_http(url) && url_is_blocked(url, blocks)).then(|| build_blocked_url(PAGE, url, blocks))
}

#[test]
fn without_a_pause_every_decision_is_what_it_was() {
    let empty = settings(&[], 10);
    let mut never_set = empty.clone();
    never_set["settings"] = json!({});
    let rules = [
        empty.clone(),
        never_set,
        with_block(empty.clone(), "blocklist", &["reddit.com"]),
        with_block(empty.clone(), "allowlist", &["wikipedia.org"]),
        with_block(empty, "allowlist", &[]),
    ];
    let sites = [
        "https://reddit.com/r/all",
        "https://old.reddit.com",
        "https://da.wikipedia.org/",
        "https://digitalhabits.org",
        "http://localhost:3000",
        "https://",
        "about:blank",
        "file:///tmp/a.html",
    ];
    for (n, rule) in rules.into_iter().enumerate() {
        let data = Data::new(&format!("same-{n}"), rule);
        let mut blocks = website_blocks(&data.0);
        let (_, before) = native_host::derive_payload(&data.0);
        assert_eq!(blocks.len(), before.len());
        for site in sites {
            let parked = build_blocked_url(PAGE, site, &before);
            for url in [
                site.to_string(),
                parked.clone(),
                format!("{parked}#loaded"),
                format!("{parked}#open={}", now_ms()),
            ] {
                let_finished_through(&data.0, [url.as_str()].into_iter(), PAGE, &mut blocks);
                assert_eq!(
                    plan(&url, &blocks),
                    plan_without_pauses(&url, &before),
                    "{url}"
                );
            }
        }
        assert!(!open_path(&data.0).exists());
    }
}

#[test]
fn a_declined_countdown_stays_whatever_happens_to_the_site() {
    let paused = Data::new("declined", settings(&["instagram.com"], 10));
    let site = "https://instagram.com/";
    let declined = format!(
        "{}#declined",
        build_blocked_url(PAGE, site, &website_blocks(&paused.0))
    );
    let blocked = Data::new(
        "declined-block",
        with_block(
            settings(&["instagram.com"], 10),
            "blocklist",
            &["instagram.com"],
        ),
    );
    for blocks in [
        website_blocks(&paused.0),
        website_blocks(&blocked.0),
        vec![],
    ] {
        assert_eq!(plan(&declined, &blocks), None);
    }
}

/// A browser completes an address as it is typed with one it knows that starts the
/// same. Edge turned a new countdown into the end of an earlier one that way, over
/// and over.
#[test]
fn no_earlier_countdown_has_an_address_that_starts_like_a_new_one() {
    let data = settings(&["news.example"], 5);
    let address = |now| {
        let blocks: Vec<_> = pause_block(&data, &Map::new(), now).into_iter().collect();
        plan("https://news.example/", &blocks).unwrap()
    };
    let (earlier, new) = (address(1_000), address(2_000));
    for known in [
        earlier.clone(),
        crate::block_page::way_back(&earlier),
        format!("{earlier}#open=1500"),
        format!("{earlier}#declined"),
    ] {
        assert!(!known.starts_with(&new), "{known}");
    }
}

#[test]
fn only_a_page_that_was_in_use_goes_back_after_the_countdown() {
    let site = "https://instagram.com/p/1";
    let data = Data::new("in-use", settings(&["instagram.com"], 10));
    let mut blocks = website_blocks(&data.0);
    let page = |blocks: &mut Vec<BlockInfo>, just: &[&str]| {
        let pause = blocks[0].pause.as_mut().unwrap();
        pause.just_paused = just.iter().map(|s| s.to_string()).collect();
        plan(site, blocks).unwrap()
    };
    let used = page(&mut blocks, &["instagram.com"]);
    let opened = page(&mut blocks, &["reddit.com"]);
    assert_eq!(plan(&used, &[]), Some(crate::block_page::way_back(&used)));
    assert_eq!(plan(&opened, &[]).as_deref(), Some(site));
}

#[test]
fn a_site_has_just_paused_for_a_moment_after_each_time_it_was_open() {
    let (mut since, start) = (None, Instant::now());
    let both = ["a.com".to_string(), "b.com".to_string()];
    let later = start + JUST_PAUSED;
    assert_eq!(just_paused(&mut since, &both, start), both);
    assert!(just_paused(&mut since, &both, later).is_empty());
    // b.com was opened, and then its time ran out.
    assert!(just_paused(&mut since, &both[..1], later).is_empty());
    assert_eq!(just_paused(&mut since, &both, later), both[1..]);
    // The same when nothing is paused in between.
    assert!(just_paused(&mut since, &[], later).is_empty());
    assert_eq!(just_paused(&mut since, &both, later), both);
}

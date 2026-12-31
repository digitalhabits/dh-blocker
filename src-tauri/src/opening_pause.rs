//! "Pause before opening" on macOS and Windows: a countdown before a chosen website
//! or app opens.
//!
//! A paused site joins the rules of the browser watchers as one more block, last in
//! line, so a real block always wins. Its tab goes to the block page, which shows
//! the countdown instead (blocked/pause.js) and then marks its own address. The
//! watcher reads that address like any other and lets the site through for as long
//! as the settings say. A page that was in use when its time ran out comes back as
//! it was left (`just_paused`).
//!
//! The apps are for `app_pause`, which shows the same page in a window of its own.
//!
//! Only the watchers ask for these rules. A pause is not a focus space, so it must
//! not close browsers, warn before it starts or change what an allow list allows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::block_page::{domain_matches, hostname_of, is_block_page_url, query_param};
use crate::native_host::{self, normalize_website_entry, BlockInfo};

pub(crate) const MODE: &str = "pause";
/// The mark on the address of a page whose countdown is over: `#open=<unix ms>`.
const FINISHED: &str = "open=";
/// Added by the page after "Not now". It then stays as it is.
const DECLINED: &str = "declined";
/// An older mark is a leftover, such as a tab brought back the next day.
const FINISHED_LIFETIME_MS: u64 = 60_000;
/// Longer than any browser goes without a look: background ones get one every 5 s.
const JUST_PAUSED: Duration = Duration::from_secs(10);
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// What the countdown page needs to know.
#[derive(Debug, Clone, PartialEq)]
pub struct PausePage {
    pub seconds: u64,
    pub message: String,
    /// How long it stays open afterwards; 0 is until tomorrow.
    pub again_minutes: u64,
    pub language: Option<String>,
    /// The sites that were open until a moment ago. A tab that shows one was in use,
    /// so it can go back to its page after the countdown. For any other tab, the page
    /// may never have loaded, and Back would lead to the one before it.
    pub just_paused: Vec<String>,
}

/// The rules for a browser watcher: every active block, then the paused sites.
pub(crate) fn website_blocks(data_path: &Path) -> Vec<BlockInfo> {
    let (_domains, mut blocks) = native_host::derive_payload(data_path);
    if let Some(data) = crate::data_cache::read(data_path) {
        let mut pause = pause_block(&data, &open_sites(data_path), now_ms());
        if let Ok(mut since) = PAUSED_SINCE.lock() {
            let paused = pause.as_ref().map_or(&[][..], |block| &block.domains);
            let just = just_paused(&mut since, paused, Instant::now());
            if let Some(page) = pause.as_mut().and_then(|block| block.pause.as_mut()) {
                page.just_paused = just;
            }
        }
        blocks.extend(pause);
    }
    blocks
}

/// When each paused site was first seen to be paused. In memory: after a restart of
/// Blocker, the tabs that are open were open before it.
static PAUSED_SINCE: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

fn just_paused(
    since: &mut Option<HashMap<String, Instant>>,
    paused: &[String],
    now: Instant,
) -> Vec<String> {
    let since = since.get_or_insert_with(HashMap::new);
    since.retain(|site, _| paused.contains(site));
    paused
        .iter()
        .filter(|site| {
            let start = *since.entry(site.to_string()).or_insert(now);
            now.saturating_duration_since(start) < JUST_PAUSED
        })
        .cloned()
        .collect()
}

/// Opens the sites whose countdown has just ended, for these rules at once and in
/// the file for the next ones.
pub(crate) fn let_finished_through<'a>(
    data_path: &Path,
    urls: impl Iterator<Item = &'a str>,
    block_page_url: &str,
    blocks: &mut [BlockInfo],
) {
    let now = now_ms();
    let Some(block) = blocks.iter_mut().find(|b| b.pause.is_some()) else {
        return;
    };
    let minutes = block.pause.as_ref().map_or(0, |p| p.again_minutes);
    let hosts: Vec<String> = urls
        .filter_map(|url| finished_host(url, block_page_url, now))
        .collect();
    let opened: Vec<String> = block
        .domains
        .iter()
        .filter(|domain| hosts.iter().any(|host| domain_matches(host, domain)))
        .cloned()
        .collect();
    if opened.is_empty() {
        return;
    }
    block.domains.retain(|domain| !opened.contains(domain));
    keep_open(data_path, opened.into_iter(), minutes);
}

/// Notes that these are open from now on, for as long as the settings say.
fn keep_open(data_path: &Path, keys: impl Iterator<Item = String>, minutes: u64) {
    let now = now_ms();
    let mut open = open_sites(data_path);
    open.retain(|_, until| until.as_u64().is_some_and(|until| until > now));
    for key in keys {
        open.insert(key, Value::from(open_until(now, minutes)));
    }
    let result = serde_json::to_vec(&open)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            crate::commands::write_data_file_atomic(&open_path(data_path), &bytes)
                .map_err(|e| e.to_string())
        });
    crate::data_cache::invalidate(&open_path(data_path));
    if let Err(e) = result {
        // It pauses again on the next tick rather than staying open.
        log::warn!("opening_pause: could not save what is open: {e}");
    }
}

/// The paused apps that are not open right now, and what their countdown shows.
pub(crate) fn paused_apps(data_path: &Path) -> Option<(Vec<String>, PausePage)> {
    let data = crate::data_cache::read(data_path)?;
    let settings = &data["settings"];
    let saved = settings.get("openingPause")?;
    let (open, now) = (open_sites(data_path), now_ms());
    let apps: Vec<String> = saved["apps"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .filter(|app| !crate::app_watcher::is_protected_app_name(app))
        .filter(|app| !is_open(&open, &app_key(app), now))
        .map(String::from)
        .collect();
    (!apps.is_empty()).then(|| (apps, pause_page(settings, saved)))
}

/// Opens an app whose countdown has just ended.
pub(crate) fn open_app(data_path: &Path, app: &str, minutes: u64) {
    keep_open(data_path, std::iter::once(app_key(app)), minutes);
}

/// No website is called this, so apps and sites can share the file.
fn app_key(app: &str) -> String {
    format!("app:{}", app.to_lowercase())
}

fn is_open(open: &Map<String, Value>, key: &str, now: u64) -> bool {
    open.get(key)
        .and_then(Value::as_u64)
        .is_some_and(|until| until > now)
}

fn pause_page(settings: &Value, saved: &Value) -> PausePage {
    let number = |key: &str| saved.get(key).and_then(Value::as_u64).unwrap_or(10);
    let text = |value: &Value| value.as_str().map(String::from);
    PausePage {
        seconds: number("seconds"),
        message: text(&saved["message"]).unwrap_or_default(),
        again_minutes: number("pauseAgainMinutes"),
        language: text(&settings["language"]),
        just_paused: vec![],
    }
}

fn pause_block(data: &Value, open: &Map<String, Value>, now: u64) -> Option<BlockInfo> {
    let settings = &data["settings"];
    let saved = settings.get("openingPause")?;
    let domains: Vec<String> = saved
        .get("websites")?
        .as_array()?
        .iter()
        .filter_map(|site| site.as_str().map(normalize_website_entry))
        .filter(|site| !is_open(open, site, now))
        .collect();
    if domains.is_empty() {
        return None;
    }
    Some(BlockInfo {
        blocklist_id: "opening-pause".to_string(),
        name: None,
        emoji: None,
        color: None,
        mode: MODE.to_string(),
        domains,
        apps: vec![],
        source: MODE,
        ends_at: None,
        // Makes each countdown's address a new one. A browser where we type it
        // would otherwise complete it with an earlier one that starts the same.
        started_at: Some(now),
        pause: Some(pause_page(settings, saved)),
    })
}

/// Whether a countdown page was answered with "Not now".
pub(crate) fn is_declined(page: &str) -> bool {
    page.split_once('#')
        .is_some_and(|(_, mark)| mark == DECLINED)
}

/// The site behind a countdown page that has just finished.
fn finished_host(url: &str, block_page_url: &str, now: u64) -> Option<String> {
    if !is_block_page_url(url, block_page_url) || query_param(url, "mode")? != MODE {
        return None;
    }
    is_finished(url, now).then(|| hostname_of(&query_param(url, "u")?))?
}

/// Whether the countdown on this page has just ended.
pub(crate) fn is_finished(page: &str, now: u64) -> bool {
    page.split_once('#')
        .and_then(|(_, mark)| mark.strip_prefix(FINISHED)?.parse().ok())
        .is_some_and(|finished: u64| now.abs_diff(finished) <= FINISHED_LIFETIME_MS)
}

fn open_until(now: u64, minutes: u64) -> u64 {
    if minutes > 0 {
        return now + minutes * 60_000;
    }
    // Midnight, an hour off on the two days a year the clocks change.
    native_host::local_time_components_full(now).map_or(now + DAY_MS, |(_, h, m, s)| {
        let today = (u64::from(h) * 3600 + u64::from(m) * 60 + u64::from(s)) * 1000;
        now + DAY_MS - today
    })
}

/// Which sites are open, and until when. A file of its own: the app writes the
/// main data file, and two writers would undo each other's changes.
fn open_path(data_path: &Path) -> PathBuf {
    data_path.with_file_name("opening-pause-open.json")
}

fn open_sites(data_path: &Path) -> Map<String, Value> {
    crate::data_cache::read(&open_path(data_path))
        .and_then(|sites| sites.as_object().cloned())
        .unwrap_or_default()
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests;

//! Hiding parts of an allowed site during a class, through the Focus extension.
//!
//! A teacher can allow a website and hide parts of it, such as the recommended
//! videos on YouTube. Automation can only read and set a tab's address, so the
//! hiding itself is Focus's job. This module decides what is hidden, tells Focus
//! over a native-messaging host of its own (`native_host/classroom.rs`), or in
//! Safari through a shared folder (`tell_safari`), and keeps the site closed in browsers where Focus has not confirmed that it hides
//! everything asked for there. Other sites are not held up by it.
//!
//! The ordinary Blocker's host name is never used: only one program can answer
//! to it, so taking it would stop that Blocker's website blocking.
//!
//! Which way failures fall:
//! - Focus missing, turned off, too old to hide a part, or silent: that site is
//!   closed, with a page that says how to add Focus. Otherwise turning Focus off
//!   would bring back what the teacher hid.
//! - A browser that will not say whether a window is private: the site stays
//!   open. The teacher did allow it. Safari never says, so a private window
//!   there shows the hidden parts.
//! - A page picked parts no longer fit, because the site changed: Focus still
//!   answers, so the site opens with those parts showing.
//! - Windows does not say either which windows are private, so there too a
//!   private window shows the hidden parts.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::classroom_policy::{self, Room};

pub(crate) const HOST_NAME: &str = "org.digitalhabits.classroom";

/// One hidden part of a site: `item` is one of Focus's ready-made parts,
/// `selector` one the teacher picked. Which of them exist is for Focus to say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HiddenPart {
    /// The address without "www." or "m.", as Focus writes it too.
    pub(crate) site: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) selector: Option<String>,
    #[serde(default)]
    pub(crate) name: String,
}

impl HiddenPart {
    /// How Focus names the part when it confirms it.
    fn key(&self) -> String {
        let part = self.item.as_ref().or(self.selector.as_ref());
        format!("{} {}", self.site, part.map_or("", String::as_str))
    }
}

/// What the class hides right now, as sent to Focus.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClassHiding {
    pub(crate) parts: Vec<HiddenPart>,
    pub(crate) name: String,
    pub(crate) ends_at: u64,
}

impl ClassHiding {
    /// Only an allow list hides: it names the sites a class works on. A part of
    /// a site that is not on it is left out, since that is closed anyway.
    fn from_room(room: &Room) -> Option<Self> {
        let allowed = |part: &&HiddenPart| {
            room.websites.iter().any(|site| {
                let site = site.trim().to_ascii_lowercase();
                part.site == site || part.site.ends_with(&format!(".{site}"))
            })
        };
        let parts: Vec<_> = room.hide.iter().filter(allowed).cloned().collect();
        (room.is_allowlist() && !parts.is_empty()).then(|| Self {
            parts,
            name: room.name.clone(),
            ends_at: room.ends_at,
        })
    }
}

/// Whether students need Focus in this room, and so the way to get it.
pub(crate) fn needs_focus(room: &Room) -> bool {
    ClassHiding::from_room(room).is_some()
}

pub(crate) fn current(data_path: &Path) -> Option<ClassHiding> {
    classroom_policy::active_room(data_path, classroom_policy::clock_ms())
        .and_then(|room| ClassHiding::from_room(&room))
}

// ---- Adding Focus ---------------------------------------------------------

/// Focus's own page in a browser's extension store, or Google's cookie question
/// on the way there, which every fresh browser in the EU meets first. These
/// open whatever a class allows or blocks: a student must always be able to
/// add Focus. Only them: the rest of the store stays under the class's rules.
pub(crate) fn is_focus_store_page(url: &str) -> bool {
    use crate::block_page::{hostname_of, pct_decode};
    if hostname_of(url).as_deref() != Some("consent.google.com") {
        return is_focus_listing(url);
    }
    let query = url.split('#').next().and_then(|u| u.split_once('?'));
    query.is_some_and(|(_, query)| {
        query
            .split('&')
            .filter_map(|pair| pair.strip_prefix("continue="))
            .any(|next| is_focus_listing(&pct_decode(next)))
    })
}

fn is_focus_listing(url: &str) -> bool {
    use crate::native_host_install::{CHROMIUM_EXT_ID, EDGE_ADDONS_EXT_ID};
    let (folder, id) = match crate::block_page::hostname_of(url).as_deref() {
        Some("chromewebstore.google.com") => ("/detail/", CHROMIUM_EXT_ID),
        Some("microsoftedge.microsoft.com") => ("/detail/", EDGE_ADDONS_EXT_ID),
        Some("addons.mozilla.org") => ("/addon/", "digitalhabits-focus"),
        // For Safari, Focus is an app from the App Store.
        Some("apps.apple.com") => ("/app/", "id1660218371"),
        _ => return false,
    };
    let path = url.split(['?', '#']).next().unwrap_or("");
    path.contains(folder) && path.split('/').any(|part| part == id)
}

// ---- Focus's confirmation -------------------------------------------------

/// The host rewrites the confirmation this often while Focus stays connected.
pub(crate) const CONFIRM_EVERY: Duration = Duration::from_secs(2);
/// Older than this and Focus is taken to be gone. Two browser profiles can
/// share one file, so a closing host leaves it to go stale, not deletes it.
const CONFIRM_FRESH: Duration = Duration::from_secs(6);
/// Safari can slow an extension's timers down, so Focus gets longer there.
/// The price: this long until a student who turns Focus off loses the site.
#[cfg(target_os = "macos")]
const CONFIRM_FRESH_SAFARI: Duration = Duration::from_secs(20);

#[derive(Serialize, Deserialize)]
struct Confirmation {
    hiding: Vec<String>,
}

fn confirmation_path(data_path: &Path, browser: &str) -> PathBuf {
    data_path.with_extension(format!("focus-{browser}.json"))
}

pub(crate) fn confirm(data_path: &Path, browser: &str, hiding: &[String]) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(&Confirmation {
        hiding: hiding.to_vec(),
    })?;
    std::fs::write(confirmation_path(data_path, browser), bytes)
}

/// The parts Focus in `browser` recently confirmed that it hides.
fn confirmed(data_path: &Path, browser: &str) -> Vec<String> {
    if browser != "safari" {
        return read_confirmation(&confirmation_path(data_path, browser), CONFIRM_FRESH);
    }
    #[cfg(target_os = "macos")]
    if let Some(folder) = crate::app_group::path() {
        return read_confirmation(&folder.join(SAFARI_ANSWER), CONFIRM_FRESH_SAFARI);
    }
    Vec::new()
}

fn read_confirmation(path: &Path, max_age: Duration) -> Vec<String> {
    let fresh = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < max_age);
    fresh
        .then(|| std::fs::read(path).ok())
        .flatten()
        .and_then(|raw| serde_json::from_slice::<Confirmation>(&raw).ok())
        .map(|confirmation| confirmation.hiding)
        .unwrap_or_default()
}

// ---- Safari ---------------------------------------------------------------

// Safari only lets an extension talk to the app it came with. Focus's app and
// Classroom share an App Group folder, so the two messages lie there as files
// (Focus's side is `ClassroomLink` in its SafariWebExtensionHandler.swift).
#[cfg(target_os = "macos")]
const SAFARI_ASK: &str = "classroom-hiding.json";
#[cfg(target_os = "macos")]
const SAFARI_ANSWER: &str = "classroom-focus-safari.json";

/// Keep what the class hides where Focus in Safari reads it, and nothing there
/// when no class hides anything. Called on every tick, writes only on a change.
#[cfg(target_os = "macos")]
pub(crate) fn tell_safari(data_path: &Path) {
    static TOLD: std::sync::Mutex<Option<Option<ClassHiding>>> = std::sync::Mutex::new(None);
    let Ok(mut told) = TOLD.lock() else { return };
    let now = current(data_path);
    if told.as_ref() == Some(&now) {
        return;
    }
    let Some(folder) = crate::app_group::path() else {
        return;
    };
    match share(&folder, now.as_ref()) {
        Ok(()) => *told = Some(now),
        Err(error) => log::warn!("classroom: Focus in Safari was not told: {error}"),
    }
}

#[cfg(target_os = "macos")]
fn share(folder: &Path, hiding: Option<&ClassHiding>) -> std::io::Result<()> {
    let ask = folder.join(SAFARI_ASK);
    match hiding {
        Some(hiding) => crate::app_group::atomic_write(&ask, &serde_json::to_vec(hiding)?),
        None => match std::fs::remove_file(ask) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    }
}

pub(crate) use plan::*;

mod plan {
    use std::collections::HashSet;
    use std::time::Instant;

    use super::*;
    use crate::block_page::{
        hostname_of, is_block_page_url, original_url_from_block_page, pct_encode, Tab, TabAction,
    };

    /// How long Focus gets to answer before the site closes. Covers the start
    /// of a class and a browser that has just opened, where the page would
    /// otherwise flash up and go away again.
    pub(crate) const GRACE: Duration = Duration::from_secs(6);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum FocusState {
        Ready,
        Missing,
    }

    #[derive(Debug, Clone)]
    pub(crate) struct ClassFocus {
        pub(crate) hiding: ClassHiding,
        pub(crate) browser: &'static str,
        /// `Ready` once Focus hides every part. Until then a site opens as soon
        /// as its own parts are among `confirmed`.
        pub(crate) state: FocusState,
        pub(crate) confirmed: Vec<String>,
    }

    impl ClassFocus {
        pub(crate) fn new(
            hiding: ClassHiding,
            browser: &'static str,
            confirmed: Vec<String>,
        ) -> Self {
            let state = if hiding.parts.iter().all(|p| confirmed.contains(&p.key())) {
                FocusState::Ready
            } else {
                FocusState::Missing
            };
            Self {
                hiding,
                browser,
                state,
                confirmed,
            }
        }

        fn parts_on(&self, url: &str) -> Vec<&HiddenPart> {
            let site = site_of(url);
            self.hiding
                .parts
                .iter()
                .filter(|part| site.as_ref() == Some(&part.site))
                .collect()
        }

        /// Whether the class hides anything at this address. Other addresses
        /// only follow the class's website list.
        #[cfg(target_os = "macos")]
        pub(crate) fn hides_on(&self, url: &str) -> bool {
            !self.parts_on(url).is_empty()
        }

        /// Why the student cannot have this address yet, if so.
        pub(crate) fn reason(&self, url: &str, private: bool) -> Option<&'static str> {
            let parts = self.parts_on(url);
            if parts.is_empty() {
                return None;
            }
            if private {
                return Some("private");
            }
            match self.state {
                FocusState::Ready => None,
                FocusState::Missing => parts
                    .iter()
                    .any(|part| !self.confirmed.contains(&part.key()))
                    .then_some("missing"),
            }
        }
    }

    /// Whether Focus still has time to answer before its site closes.
    /// `missing_since` is when it was first found missing in this browser.
    pub(crate) fn still_waiting(missing_since: Option<Instant>, now: Instant) -> bool {
        missing_since.map_or(true, |at| now.saturating_duration_since(at) < GRACE)
    }

    /// `None` when the class hides nothing.
    pub(crate) fn class_focus(data_path: &Path, browser: &'static str) -> Option<ClassFocus> {
        let hiding = current(data_path)?;
        Some(ClassFocus::new(
            hiding,
            browser,
            confirmed(data_path, browser),
        ))
    }

    /// The address as a part names it: Focus treats these three as one site.
    fn site_of(url: &str) -> Option<String> {
        let lower = url.to_ascii_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            return None;
        }
        let host = hostname_of(&lower)?;
        let bare = host
            .strip_prefix("www.")
            .or_else(|| host.strip_prefix("m."))
            .unwrap_or(&host);
        Some(bare.to_owned())
    }

    /// The block page's address with what it needs to help the student along.
    pub(crate) fn page_url(page: &str, original: &str, class: &ClassFocus, why: &str) -> String {
        format!(
            "{page}?u={}&source=classroom&name={}&endsAt={}&focus={why}&browser={}",
            pct_encode(original),
            pct_encode(&class.hiding.name),
            class.hiding.ends_at,
            class.browser,
        )
    }

    /// Adjust the ordinary plan for one browser. `missing_since` is when Focus
    /// was first found missing there. `private` names its private windows,
    /// where extensions do not run unless the student turns that on.
    pub(crate) fn adjust(
        tabs: &[Tab],
        actions: &mut Vec<TabAction>,
        page: &str,
        class: &ClassFocus,
        missing_since: Option<Instant>,
        private: &HashSet<String>,
        now: Instant,
    ) {
        let waiting = class.state == FocusState::Missing && still_waiting(missing_since, now);
        for tab in tabs {
            let this = |a: &TabAction| a.0 == tab.window_id && a.1 == tab.tab_ref;
            let private = private.contains(&tab.window_id);
            if is_block_page_url(&tab.url, page) {
                let original = original_url_from_block_page(&tab.url);
                if original.is_some_and(|url| class.reason(&url, private).is_some()) {
                    actions.retain(|a| !this(a));
                }
            } else if let Some(why) = class.reason(&tab.url, private) {
                let held = why == "missing" && waiting;
                if !held && !actions.iter().any(this) {
                    let target = page_url(page, &tab.url, class, why);
                    actions.push((tab.window_id.clone(), tab.tab_ref, target));
                }
            }
        }
    }

    /// `adjust` for Windows, which reads one address bar at a time: where the
    /// window should go, given where the ordinary plan sends it.
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn adjust_address_bar(
        text: &str,
        planned: Option<String>,
        page: &str,
        class: &ClassFocus,
        missing_since: Option<Instant>,
        now: Instant,
    ) -> Option<String> {
        let Some(url) = crate::block_page::address_bar_text_to_url(text) else {
            return planned;
        };
        let tab = Tab {
            window_id: String::new(),
            tab_ref: 0,
            url,
        };
        let mut actions: Vec<TabAction> = planned
            .map(|target| (String::new(), 0, target))
            .into_iter()
            .collect();
        let tabs = std::slice::from_ref(&tab);
        let private = HashSet::new();
        adjust(
            tabs,
            &mut actions,
            page,
            class,
            missing_since,
            &private,
            now,
        );
        actions.pop().map(|(_, _, target)| target)
    }
}

#[cfg(test)]
mod tests;

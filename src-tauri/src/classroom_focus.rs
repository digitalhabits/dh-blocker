//! Hiding parts of an allowed site during a class, through the Focus extension.
//!
//! A teacher can allow a website and hide parts of it, such as the recommended
//! videos on YouTube. Automation can only read and set a tab's address, so the
//! hiding itself is Focus's job. This module decides what is hidden, tells Focus
//! over a native-messaging host of its own (`native_host/classroom.rs`),
//! and keeps the site closed in browsers where Focus has not confirmed that it hides
//! everything asked for there. Other sites are not held up by it.
//!
//! The ordinary Blocker's host name is never used: only one program can answer
//! to it, so taking it would stop that Blocker's website blocking.
//!
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::classroom_policy::{self, Room};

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

pub(crate) fn current(data_path: &Path) -> Option<ClassHiding> {
    classroom_policy::active_room(data_path, classroom_policy::clock_ms())
        .and_then(|room| ClassHiding::from_room(&room))
}

// ---- Focus's confirmation -------------------------------------------------

/// The host rewrites the confirmation this often while Focus stays connected.
pub(crate) const CONFIRM_EVERY: Duration = Duration::from_secs(2);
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

#[cfg(test)]
mod tests;

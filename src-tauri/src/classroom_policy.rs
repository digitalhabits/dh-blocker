//! The accepted room lives beside the personal data, with an independent
//! lifetime. A personal save, pause, or stop cannot replace room state.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::AppHandle;

const MAX_ROOM_MS: u64 = 4 * 60 * 60 * 1_000;
const MAX_CHALLENGE_WORDS: u16 = 150;
// Keep in step with CURRENT_EULA_REVISION in src/onboarding.js. Native
// messaging and app polling can run even before the window finishes loading.
const EULA_REVISION: u64 = 1;
// Keep join and compare-and-leave atomic relative to each other. The native
// messaging process reads only, and sees a complete file on either side.
static ROOM_WRITE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    Allowlist,
    Blocklist,
}

impl Mode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Allowlist => "allowlist",
            Self::Blocklist => "blocklist",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum Leave {
    Challenge { words: u16 },
    Code { salt: String, code_hash: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Room {
    pub(crate) room_id: String,
    pub(crate) join_epoch: String,
    pub(crate) install_id: String,
    pub(crate) token: String,
    pub(crate) name: String,
    student_name: String,
    pub(crate) started_at: u64,
    pub(crate) ends_at: u64,
    pub(crate) mode: Mode,
    pub(crate) websites: Vec<String>,
    pub(crate) apps: Vec<String>,
    leave: Leave,
    // The teacher's line and the rules version; rooms saved before these existed load as empty and 0.
    #[serde(default)]
    pub(crate) line: String,
    #[serde(default)]
    pub(crate) version: u64,
}

/// What a teacher can change while a room runs, as the check-in reply carries it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RoomRules {
    pub(crate) name: String,
    pub(crate) mode: Mode,
    pub(crate) websites: Vec<String>,
    pub(crate) apps: Vec<String>,
    // Further names the room's apps run under, such as a Windows program name.
    #[serde(default)]
    pub(crate) app_aliases: Vec<Vec<String>>,
    #[serde(default)]
    pub(crate) line: String,
    pub(crate) version: u64,
    // Older servers left out the end time and leave rule; the joined ones then stay.
    #[serde(default)]
    pub(crate) ends_at: Option<u64>,
    #[serde(default)]
    leave: Option<Leave>,
}

// macOS matches bundle names, Windows matches executable names. Keep in step
// with APP_ALIASES in src/edition/classroom-room.js, which expands at join.
// A room can send further names for its apps; these are the fallback. A name
// that matches nothing leaves a blocked app usable and an allowed app closed.
const APP_ALIASES: &[&[&str]] = &[
    &["Google Chrome", "chrome"],
    &["Microsoft Edge", "msedge"],
    &["Brave Browser", "brave"],
    &["Microsoft Word", "WINWORD"],
    &["Microsoft Excel", "EXCEL"],
    &["Microsoft PowerPoint", "POWERPNT"],
    &["Microsoft Outlook", "OUTLOOK", "olk"],
    &["Microsoft OneNote", "ONENOTE"],
    &["Microsoft Teams", "ms-teams"],
    &["Visual Studio Code", "Code"],
    &["zoom.us", "Zoom"],
    &["Adobe Acrobat Reader", "AcroRd32"],
];

fn expand_app_aliases(apps: &[String], sent: &[Vec<String>]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for app in apps {
        let original = app.trim();
        let lower = original.to_lowercase();
        let key = lower.strip_suffix(".exe").unwrap_or(&lower);
        let is_key = |name: &str| name.trim().to_lowercase() == key;
        let sent_names = sent
            .iter()
            .filter(|names| names.iter().any(|name| is_key(name)))
            .flat_map(|names| names.iter().map(|name| name.trim()));
        let built_in = APP_ALIASES
            .iter()
            .filter(|names| names.iter().any(|name| is_key(name)))
            .flat_map(|names| names.iter().copied());
        for name in std::iter::once(original).chain(sent_names).chain(built_in) {
            if !out.iter().any(|seen| seen.eq_ignore_ascii_case(name)) {
                out.push(name.to_owned());
            }
        }
    }
    out
}

fn is_lower_hex(text: &str) -> bool {
    text.bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Room {
    fn is_valid_at(&self, now_ms: u64) -> bool {
        !self.room_id.is_empty()
            && !self.join_epoch.is_empty()
            && !self.install_id.is_empty()
            && !self.token.is_empty()
            && !self.name.trim().is_empty()
            && !self.student_name.trim().is_empty()
            && self.started_at <= now_ms
            && now_ms < self.ends_at
            && self.ends_at - self.started_at <= MAX_ROOM_MS
            && !(self.websites.is_empty() && self.apps.is_empty())
            && self
                .websites
                .iter()
                .chain(&self.apps)
                .all(|s| !s.trim().is_empty())
            && match &self.leave {
                Leave::Challenge { words } => (1..=MAX_CHALLENGE_WORDS).contains(words),
                Leave::Code { salt, code_hash } => {
                    (16..=64).contains(&salt.len())
                        && is_lower_hex(salt)
                        && code_hash.len() == 64
                        && is_lower_hex(code_hash)
                }
            }
    }

    pub(crate) fn is_allowlist(&self) -> bool {
        self.mode == Mode::Allowlist
    }

    pub(crate) fn app_names(&self) -> impl Iterator<Item = &String> {
        self.apps
            .iter()
            .filter(|n| !crate::app_watcher::is_protected_app_name(n))
    }
}

fn matches_leave_code(input: &str, salt: &str, hash: &str) -> bool {
    let code = input.trim();
    code.len() == 4
        && code.bytes().all(|digit| digit.is_ascii_digit())
        && format!("{:x}", Sha256::digest(format!("{salt}:{code}"))) == hash
}

pub(crate) fn clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn room_path(data_path: &Path) -> PathBuf {
    // Derive from the entire filename so isolated test files can share a
    // parent directory without sharing classroom state.
    data_path.with_extension("classroom.json")
}

fn accepted_eula(data_path: &Path) -> bool {
    crate::data_cache::read(data_path).is_some_and(|data| {
        data.pointer("/settings/eulaAcceptedRevision")
            .and_then(|revision| revision.as_u64())
            == Some(EULA_REVISION)
    })
}

/// Unreadable, incomplete and expired rooms fall away, leaving personal
/// enforcement in place. A room missing its deadline could never release.
pub(crate) fn active_room(data_path: &Path, now_ms: u64) -> Option<Room> {
    let stored = crate::data_cache::read(&room_path(data_path))?;
    let room = Room::deserialize(stored.as_ref()).ok()?;
    (room.is_valid_at(now_ms) && accepted_eula(data_path)).then_some(room)
}

fn save_room(data_path: &Path, room: &Room, now_ms: u64) -> Result<(), String> {
    let _guard = ROOM_WRITE.lock().map_err(|error| error.to_string())?;
    if !room.is_valid_at(now_ms) || !accepted_eula(data_path) {
        return Err("room invalid or expired".into());
    }
    if active_room(data_path, now_ms).is_some() {
        return Err("already in a room".into());
    }
    let bytes = serde_json::to_vec(room).map_err(|error| error.to_string())?;
    crate::commands::write_data_file_atomic(&room_path(data_path), &bytes)
        .map_err(|error| error.to_string())
}

/// Apply the teacher's live changes to the room this device is in, end time and
/// leave rule included. Returns whether anything was written.
pub(crate) fn replace_rules(
    data_path: &Path,
    join_epoch: &str,
    rules: RoomRules,
    now_ms: u64,
) -> Result<bool, String> {
    let _guard = ROOM_WRITE.lock().map_err(|error| error.to_string())?;
    let Some(mut room) =
        active_room(data_path, now_ms).filter(|room| room.join_epoch == join_epoch)
    else {
        return Ok(false);
    };
    if rules.version <= room.version {
        return Ok(false);
    }
    room.name = rules.name.trim().to_owned();
    room.mode = rules.mode;
    room.websites = rules.websites;
    room.apps = expand_app_aliases(&rules.apps, &rules.app_aliases);
    room.line = rules.line.trim().chars().take(120).collect();
    room.version = rules.version;
    room.ends_at = rules.ends_at.unwrap_or(room.ends_at);
    room.leave = rules.leave.unwrap_or(room.leave);
    if !room.is_valid_at(now_ms) {
        return Err("room update invalid".into());
    }
    let bytes = serde_json::to_vec(&room).map_err(|error| error.to_string())?;
    crate::commands::write_data_file_atomic(&room_path(data_path), &bytes)
        .map_err(|error| error.to_string())
        .map(|()| true)
}

pub(crate) fn leave_room_if(data_path: &Path, join_epoch: &str) -> Result<bool, String> {
    let _guard = ROOM_WRITE.lock().map_err(|error| error.to_string())?;
    let path = room_path(data_path);
    let Some(stored) = crate::data_cache::read(&path) else {
        return Ok(false);
    };
    if stored.get("joinEpoch").and_then(|epoch| epoch.as_str()) != Some(join_epoch) {
        return Ok(false);
    }
    std::fs::remove_file(&path).map_err(|error| error.to_string())?;
    crate::data_cache::invalidate(&path);
    Ok(true)
}

#[tauri::command]
pub(crate) fn classroom_load_room(app: AppHandle) -> Option<Room> {
    active_room(&crate::commands::get_data_path(&app), clock_ms())
}

#[tauri::command]
pub(crate) fn classroom_save_room(app: AppHandle, room: Room) -> Result<(), String> {
    save_room(&crate::commands::get_data_path(&app), &room, clock_ms())?;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    crate::commands::app_blocking::sync_blocked_apps_from_disk(&app);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LeaveResult {
    Left,
    Gone,
    WrongCode,
}

#[tauri::command]
pub(crate) fn classroom_leave_room(
    app: AppHandle,
    join_epoch: &str,
    code: Option<&str>,
) -> Result<LeaveResult, String> {
    let path = crate::commands::get_data_path(&app);
    if let Some(room) = active_room(&path, clock_ms()).filter(|room| room.join_epoch == join_epoch)
    {
        if let Leave::Code { salt, code_hash } = room.leave {
            if !code.is_some_and(|input| matches_leave_code(input, &salt, &code_hash)) {
                return Ok(LeaveResult::WrongCode);
            }
        }
    }
    if !leave_room_if(&path, join_epoch)? {
        return Ok(LeaveResult::Gone);
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    crate::commands::app_blocking::sync_blocked_apps_from_disk(&app);
    Ok(LeaveResult::Left)
}

#[cfg(test)]
mod tests;

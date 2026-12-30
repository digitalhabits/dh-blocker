//! A notification 2 minutes before a focus space starts, or comes back on
//! after a pause. The desktop counterpart of `StartWarnings.swift`: same
//! moment, same wording, same Settings switch (`startWarningsEnabled`).
//!
//! Failure direction: any failure only means a missing notification. Nothing
//! here touches blocking.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use tauri::AppHandle;

use crate::native_host::{self, BlockInfo};

const LEAD_MS: u64 = 120_000;
/// A start counts as 2 minutes away for this long. Wide enough for the 2 s
/// loop to hit it, and narrow enough never to say so late, for example when
/// the computer wakes up a minute before.
const WINDOW_MS: u64 = 10_000;

/// The wording, from `src/i18n.js` in the user's language.
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Texts {
    start_title_fmt: String,
    block_body_fmt: String,
    allow_body_fmt: String,
    resume_title_fmt: String,
    multi_title_fmt: String,
    multi_body_fmt: String,
    unnamed_space: String,
}

static TEXTS: Mutex<Option<Texts>> = Mutex::new(None);
/// The spaces the last check found, so each start is announced once.
static ANNOUNCED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

#[tauri::command]
pub fn set_start_warning_texts(texts: Texts) {
    if let Ok(mut slot) = TEXTS.lock() {
        *slot = Some(texts);
    }
}

/// Called every 2 seconds.
pub(crate) fn check(app: &AppHandle) {
    if cfg!(feature = "e2e-webdriver") {
        return;
    }
    let path = crate::commands::canonical_data_path_static();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut starting = starting(&path, now_ms);
    if !starting.is_empty() && !enabled(&path) {
        starting.clear();
    }
    let ids = starting.iter().map(|b| b.blocklist_id.clone()).collect();
    let Ok(mut announced) = ANNOUNCED.lock() else {
        return;
    };
    let before = std::mem::replace(&mut *announced, ids);
    drop(announced);
    let new: Vec<_> = starting
        .into_iter()
        .filter(|b| !before.contains(&b.blocklist_id))
        .collect();
    let texts = TEXTS.lock().ok().and_then(|texts| texts.clone());
    let (Some(first), Some(texts)) = (new.first(), texts) else {
        return;
    };
    let resumes = is_paused(&path, &first.blocklist_id);
    let (title, body) = wording(&texts, &new, resumes, &clock(now_ms + LEAD_MS));
    log::info!(
        "start_warning: {} focus space(s) start in 2 minutes",
        new.len()
    );
    show(app, title, body);
}

#[cfg(not(target_os = "windows"))]
fn show(app: &AppHandle, title: String, body: String) {
    use tauri_plugin_notification::NotificationExt;
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        log::warn!("start_warning: could not show the notification: {e}");
    }
}

/// Not through the notification plugin: it always sends as the bundle
/// identifier. In a Store package Windows accepts that and shows nothing.
#[cfg(target_os = "windows")]
fn show(app: &AppHandle, title: String, body: String) {
    let app_id = sender_id(
        package_app_id(),
        &app.config().identifier,
        cfg!(debug_assertions),
    );
    tauri::async_runtime::spawn_blocking(move || {
        let mut notification = notify_rust::Notification::new();
        notification.summary(&title).body(&body);
        if let Some(app_id) = &app_id {
            notification.app_id(app_id);
        }
        if let Err(e) = notification.show() {
            log::warn!("start_warning: could not show the notification: {e}");
        }
    });
}

/// The app ID Windows knows this build by. Notifications sent under any other
/// ID are dropped without an error. `None` sends as PowerShell, because a
/// debug build is not registered with Windows at all.
#[cfg(target_os = "windows")]
fn sender_id(package: Option<String>, identifier: &str, debug: bool) -> Option<String> {
    if debug {
        return None;
    }
    // The NSIS installer registers the bundle identifier on its shortcut.
    Some(package.unwrap_or_else(|| identifier.to_string()))
}

/// The ID from the MSIX package this process runs in, if any.
#[cfg(target_os = "windows")]
fn package_app_id() -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Storage::Packaging::Appx::{
        GetCurrentApplicationUserModelId, APPLICATION_USER_MODEL_ID_MAX_LENGTH,
    };
    let mut buffer = [0u16; APPLICATION_USER_MODEL_ID_MAX_LENGTH as usize];
    let mut length = buffer.len() as u32;
    // SAFETY: `length` is the size of `buffer`, which outlives the call.
    let result =
        unsafe { GetCurrentApplicationUserModelId(&mut length, Some(PWSTR(buffer.as_mut_ptr()))) };
    // The returned length counts the terminating null.
    (result == ERROR_SUCCESS)
        .then(|| String::from_utf16_lossy(&buffer[..(length as usize).saturating_sub(1)]))
}

/// The spaces that are off now and go on 2 minutes from now.
fn starting(path: &Path, now_ms: u64) -> Vec<BlockInfo> {
    let on_at = |at_ms| native_host::derive_payload_at(path, at_ms).1;
    let mut soon = on_at(now_ms + LEAD_MS);
    soon.retain(|b| !b.domains.is_empty() || !b.apps.is_empty());
    for earlier in [now_ms, now_ms + LEAD_MS - WINDOW_MS] {
        // Most of the time nothing is about to start, and this ends here.
        if soon.is_empty() {
            return Vec::new();
        }
        let on = on_at(earlier);
        soon.retain(|b| !on.iter().any(|o| o.blocklist_id == b.blocklist_id));
    }
    soon.dedup_by(|a, b| a.blocklist_id == b.blocklist_id);
    soon
}

fn enabled(path: &Path) -> bool {
    crate::data_cache::read(path)
        .is_some_and(|data| data["settings"]["startWarningsEnabled"] != false)
}

/// Off because of a pause, rather than because its time has not come.
fn is_paused(path: &Path, id: &str) -> bool {
    crate::data_cache::read(path).is_some_and(|data| {
        ["activeBlocks", "schedules"]
            .iter()
            .filter_map(|list| data[*list].as_array())
            .flatten()
            .any(|entry| entry["blocklistId"] == id && entry["isPaused"] == true)
    })
}

/// The local time as `22:00`, like elsewhere in the app.
fn clock(at_ms: u64) -> String {
    native_host::local_time_components_full(at_ms)
        .map(|(_, hour, minute, _)| format!("{hour:02}:{minute:02}"))
        .unwrap_or_default()
}

fn wording(texts: &Texts, spaces: &[BlockInfo], resumes: bool, time: &str) -> (String, String) {
    let names: Vec<String> = spaces
        .iter()
        .map(|b| {
            let name = b.name.as_deref().filter(|name| !name.is_empty());
            let name = name.unwrap_or(&texts.unnamed_space);
            match b.emoji.as_deref().filter(|emoji| !emoji.is_empty()) {
                Some(emoji) => format!("{emoji} {name}"),
                None => name.to_string(),
            }
        })
        .collect();
    let (title, body) = if names.len() > 1 {
        (&texts.multi_title_fmt, &texts.multi_body_fmt)
    } else {
        let allows = native_host::blocklist_mode_is_allowlist(&spaces[0].mode);
        (
            if resumes {
                &texts.resume_title_fmt
            } else {
                &texts.start_title_fmt
            },
            if allows {
                &texts.allow_body_fmt
            } else {
                &texts.block_body_fmt
            },
        )
    };
    let names = names.join(", ");
    let fill = |text: &str| {
        text.replace("{count}", &spaces.len().to_string())
            .replace("{time}", time)
            .replace("{names}", &names)
            .replace("{name}", &names)
    };
    (fill(title), fill(body))
}

#[cfg(test)]
mod tests;

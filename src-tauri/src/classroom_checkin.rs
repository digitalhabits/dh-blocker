//! While a room is active, check in every 15 s: report whether blocking works,
//! and pick up the teacher's rule changes, a release or the end of the room.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use crate::classroom_policy::{self, Room, RoomRules};

const INTERVAL: Duration = Duration::from_secs(15);

pub(crate) fn register(app: &tauri::App) {
    let app = app.handle().clone();
    std::thread::spawn(move || loop {
        tick(&app);
        std::thread::sleep(INTERVAL);
    });
}

/// "partial" when websites can be opened freely in a running browser: its
/// extension is missing or off, a permission is not granted, Automation has
/// stalled, or it is one we cannot block in. A class without websites has
/// nothing to block there.
fn presence(app: &AppHandle, room: &Room) -> &'static str {
    let open = !room.websites.is_empty()
        && (!crate::enforcer::unenforced_running_browsers(app).is_empty()
            || unwatched_browser_open(room));
    if open {
        "partial"
    } else {
        "on"
    }
}

/// Browsers nothing here can block websites in: app name, Mac bundle id and
/// Windows program, empty where there is none or it passes for a watched one.
const UNWATCHED_BROWSERS: &[(&str, &str, &str)] = &[
    ("Opera", "com.operasoftware.Opera", "opera.exe"),
    ("Opera GX", "com.operasoftware.OperaGX", "opera.exe"),
    ("Arc", "company.thebrowser.Browser", "arc.exe"),
    ("Dia", "company.thebrowser.dia", ""),
    ("Vivaldi", "com.vivaldi.Vivaldi", "vivaldi.exe"),
    (
        "DuckDuckGo",
        "com.duckduckgo.macos.browser",
        "duckduckgo.exe",
    ),
    ("Chromium", "org.chromium.Chromium", ""),
    ("Zen", "app.zen-browser.zen", "zen.exe"),
    ("Orion", "com.kagi.kagimacOS", ""),
    ("Tor Browser", "org.torproject.torbrowser", ""),
];

#[cfg(target_os = "macos")]
fn unwatched_browser_open(room: &Room) -> bool {
    UNWATCHED_BROWSERS
        .iter()
        .any(|(name, id, _)| app_is_usable(room, name) && crate::running_apps::any_running(&[id]))
}

#[cfg(not(target_os = "macos"))]
fn unwatched_browser_open(room: &Room) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new();
    // Names only, as in `enforcer::running_browsers`.
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let running: std::collections::HashSet<String> = sys
        .processes()
        .values()
        .map(|process| process.name().to_string_lossy().to_ascii_lowercase())
        .collect();
    UNWATCHED_BROWSERS
        .iter()
        .any(|(name, _, exe)| running.contains(*exe) && app_is_usable(room, name))
}

/// Whether the class leaves this app open, rather than hiding it.
fn app_is_usable(room: &Room, name: &str) -> bool {
    let listed = room.apps.iter().any(|app| app.eq_ignore_ascii_case(name));
    if room.is_allowlist() {
        listed || room.apps.is_empty()
    } else {
        !listed
    }
}

fn tick(app: &AppHandle) {
    let path = crate::commands::get_data_path(app);
    let Some(room) = classroom_policy::active_room(&path, classroom_policy::clock_ms()) else {
        return;
    };
    let request = crate::classroom_transport::checkin(
        &room.room_id,
        &room.install_id,
        &room.token,
        presence(app, &room),
        room.version,
    );
    // Offline: keep the room. Its own end time still releases the device.
    let Ok(reply) = tauri::async_runtime::block_on(request) else {
        return;
    };
    let status = match reply.status {
        200 => reply
            .body
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or(""),
        // The token was replaced by a rejoin, or the room is gone from the server.
        403 => "released",
        404 => "ended",
        _ => return,
    };
    let changed = match status {
        "released" | "ended" => classroom_policy::leave_room_if(&path, &room.join_epoch),
        "active" => match reply.body.get("room").map(RoomRules::deserialize) {
            Some(Ok(rules)) => classroom_policy::replace_rules(
                &path,
                &room.join_epoch,
                rules,
                classroom_policy::clock_ms(),
            ),
            _ => Ok(false),
        },
        _ => Ok(false),
    };
    match changed {
        Ok(true) => {
            crate::commands::app_blocking::sync_blocked_apps_from_disk(app);
            notify(
                app,
                &room,
                if status == "active" {
                    "updated"
                } else {
                    status
                },
            );
        }
        Ok(false) => {}
        Err(error) => log::warn!("classroom check-in: {error}"),
    }
}

fn notify(app: &AppHandle, room: &Room, status: &str) {
    let payload = json!({ "roomId": room.room_id, "joinEpoch": room.join_epoch, "status": status });
    let _ = app.emit("classroom://room-status", payload);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_browser_the_class_leaves_open_counts() {
        let room = |mode: &str, apps: &[&str]| -> Room {
            serde_json::from_value(json!({
                "roomId": "r", "joinEpoch": "e", "installId": "i", "token": "t", "name": "7B",
                "studentName": "S", "startedAt": 0, "endsAt": 60_000, "mode": mode,
                "websites": ["wikipedia.org"], "apps": apps,
                "leave": { "type": "challenge", "words": 15 }
            }))
            .unwrap()
        };
        assert!(app_is_usable(&room("allowlist", &[]), "Arc"));
        assert!(app_is_usable(&room("allowlist", &["Arc"]), "Arc"));
        assert!(!app_is_usable(&room("allowlist", &["Safari"]), "Arc"));
        assert!(app_is_usable(&room("blocklist", &[]), "Arc"));
        assert!(!app_is_usable(&room("blocklist", &["arc"]), "Arc"));
    }
}

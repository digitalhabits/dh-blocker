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

/// "partial" when some browser cannot be enforced right now.
fn presence() -> &'static str {
    #[cfg(target_os = "windows")]
    let enforced = crate::uia_web_automation::watcher_running();
    // Firefox has no Automation on macOS, so a running Firefox is not covered.
    // Per-browser Automation permission is not checked yet.
    #[cfg(target_os = "macos")]
    let enforced = !crate::running_apps::any_running(&["org.mozilla.firefox"]);
    if enforced {
        "on"
    } else {
        "partial"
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
        presence(),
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

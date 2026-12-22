//! Read-only view of active desktop allow rules. A closed window stays closed
//! until the active session ends; neither the window nor its controls write rules.
use crate::{block_page::url_is_blocked, native_host};
use serde::Serialize;
use std::{collections::BTreeSet, path::Path, time::Duration};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

const LABEL: &str = "allow-indicator";

/// Show a brief calm notice in the floating allow-mode indicator (if open)
/// when a non-allowed app is tucked away, so the hide feels intentional.
pub fn notify_app_hidden(app: &AppHandle, app_name: &str) {
    if cfg!(feature = "e2e-webdriver") || app_name.trim().is_empty() {
        return;
    }
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.emit_to(LABEL, "allow-indicator-notice", app_name);
    }
}

#[derive(Serialize, Clone)]
struct Indicator {
    names: BTreeSet<String>,
    // None means unrestricted by allow mode. An empty set means every entry lost to a block.
    websites: Option<BTreeSet<String>>,
    apps: Option<BTreeSet<String>>,
    blocked_sites: bool,
    blocked_apps: bool,
    language: Option<String>,
    theme: Option<String>,
    // The teacher's line, in an allow-list classroom only.
    line: Option<String>,
}

fn snapshot(path: &Path) -> Option<Indicator> {
    let data = crate::data_cache::read(path)?;
    let settings = &data["settings"];
    // Match the current revision and legacy acceptance in src/onboarding.js.
    let accepted = match &settings["eulaAcceptedRevision"] {
        serde_json::Value::Null => settings["eulaAccepted"] == true,
        revision => revision == 1 || revision == "1",
    };
    if !accepted || settings["showAllowIndicator"] == false {
        return None;
    }
    let (blocked_sites, blocks) = native_host::derive_payload(path);
    let mut names = BTreeSet::new();
    let mut websites = BTreeSet::new();
    let mut apps = BTreeSet::new();
    let mut blocked_apps = BTreeSet::new();
    for block in &blocks {
        if native_host::blocklist_mode_is_allowlist(&block.mode) {
            if !block.domains.is_empty() || !block.apps.is_empty() {
                names.extend(block.name.iter().cloned());
            }
            websites.extend(block.domains.iter().cloned());
            // A classroom's block carries every name its apps run under, for
            // matching. Its apps are added below as the teacher named them.
            if block.source != "classroom" {
                apps.extend(block.apps.iter().cloned());
            }
        } else {
            blocked_apps.extend(block.apps.iter().map(|a| a.to_ascii_lowercase()));
        }
    }
    // An apps-only classroom is not in the website payload, so read it directly.
    let room = classroom_room(path);
    if let Some(room) = &room {
        names.insert(room.name.clone());
        apps.extend(room.apps.iter().cloned());
    }
    if websites.is_empty() && apps.is_empty() {
        return None;
    }
    let limit_websites = !websites.is_empty();
    let limit_apps = !apps.is_empty();
    websites.retain(|host| !url_is_blocked(&format!("https://{host}/"), &blocks));
    apps.retain(|app| !blocked_apps.contains(&app.to_ascii_lowercase()));
    Some(Indicator {
        names,
        websites: limit_websites.then_some(websites),
        apps: limit_apps.then_some(apps),
        blocked_sites: !blocked_sites.is_empty(),
        blocked_apps: !blocked_apps.is_empty(),
        language: settings["language"].as_str().map(String::from),
        theme: settings["themeMode"].as_str().map(String::from),
        line: room.and_then(|room| room.line),
    })
}

/// The running allow-list classroom, whose line replaces the summary when the teacher wrote one.
struct ClassroomRoom {
    name: String,
    apps: Vec<String>,
    line: Option<String>,
}

#[cfg(feature = "classroom")]
fn classroom_room(path: &Path) -> Option<ClassroomRoom> {
    let room = crate::classroom_policy::active_room(path, crate::classroom_policy::clock_ms())
        .filter(|room| room.is_allowlist())?;
    let line = room.line.trim();
    Some(ClassroomRoom {
        apps: room.display_apps(),
        line: (!line.is_empty()).then(|| line.to_string()),
        name: room.name,
    })
}

#[cfg(not(feature = "classroom"))]
fn classroom_room(_: &Path) -> Option<ClassroomRoom> {
    None
}

fn open_window(app: &AppHandle) -> tauri::Result<()> {
    const WIDTH: f64 = 300.0;
    let mut window =
        WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("allow-indicator.html".into()))
            .title(if cfg!(feature = "classroom") {
                "Digital Habits: Blocker Classroom"
            } else {
                "Digital Habits: Blocker"
            })
            .inner_size(WIDTH, 40.0)
            .decorations(false)
            .resizable(false)
            .visible(false)
            .focused(false)
            .focusable(false)
            .accept_first_mouse(true)
            .always_on_top(true)
            .visible_on_all_workspaces(true)
            .skip_taskbar(true);
    if let Some(monitor) = app.primary_monitor()? {
        let area = monitor.work_area();
        let pos = area.position.to_logical::<f64>(monitor.scale_factor());
        let size = area.size.to_logical::<f64>(monitor.scale_factor());
        // Below a typical title bar, so it doesn't cover window controls.
        window = window.position(pos.x + (size.width - WIDTH - 16.0).max(0.0), pos.y + 56.0);
    }
    let window = window.build()?;
    // This runs on the polling thread; AppKit must only be touched on main.
    #[cfg(target_os = "macos")]
    {
        let target = window.clone();
        window.run_on_main_thread(move || round_macos_corners(&target))?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = window;
    Ok(())
}

/// Undecorated macOS windows are square. Clip the content view to a rounded
/// rect and clear the window background so the corners are see-through, using
/// public AppKit only (no `macOSPrivateApi`). Windows 11 already rounds
/// undecorated windows that keep their DWM shadow, Tauri's default.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // Cocoa FFI pending migration to objc2.
fn round_macos_corners(window: &tauri::WebviewWindow) {
    use cocoa::appkit::{NSColor, NSView, NSWindow};
    use cocoa::base::{id, nil, NO, YES};
    use objc::{msg_send, sel, sel_impl};

    let Ok(ns_window) = window.ns_window() else {
        return;
    };
    let ns_window = ns_window as id;
    unsafe {
        ns_window.setOpaque_(NO);
        ns_window.setBackgroundColor_(NSColor::clearColor(nil));
        let view = ns_window.contentView();
        view.setWantsLayer(YES);
        let layer: id = msg_send![view, layer];
        let _: () = msg_send![layer, setCornerRadius: 10.0_f64];
        let _: () = msg_send![layer, setMasksToBounds: YES];
        ns_window.setHasShadow_(YES);
        let _: () = msg_send![ns_window, invalidateShadow];
    }
}

pub fn register(app: &tauri::App) {
    if cfg!(feature = "e2e-webdriver") {
        return;
    }
    let app = app.handle().clone();
    let path = crate::commands::canonical_data_path_static();
    std::thread::spawn(move || {
        let mut opened = false;
        loop {
            if let Some(state) = snapshot(&path) {
                if !opened {
                    opened = open_window(&app).is_ok();
                }
                // Repeat the small snapshot so a newly loaded webview needs no
                // handshake. Once dismissed, there is no recipient until reset.
                if let Some(window) = app.get_webview_window(LABEL) {
                    let _ = window.emit_to(LABEL, "allow-indicator", state);
                }
            } else if let Some(window) = app.get_webview_window(LABEL) {
                opened = window.destroy().is_err();
            } else {
                opened = false;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn snapshot_follows_consent_sessions_and_overlapping_rules() {
        let path =
            std::env::temp_dir().join(format!("allow-indicator-{}.json", std::process::id()));
        let mut data = json!({
            "settings": {},
            "blocklists": [
                {"id":"a","name":"Work","mode":"allowlist","websites":["work.org","a.blocked.org"],"apps":["Mail"]},
                {"id":"b","mode":"blocklist","websites":["blocked.org"],"apps":["mail"]}
            ],
            "activeBlocks": [{"blocklistId":"a","endTime":9999999999999u64},{"blocklistId":"b","endTime":9999999999999u64}]
        });
        let read = |value: &serde_json::Value| {
            std::fs::write(&path, value.to_string()).unwrap();
            crate::data_cache::invalidate(&path);
            snapshot(&path)
        };
        assert!(read(&data).is_none());
        data["settings"]["eulaAcceptedRevision"] = json!(1);
        assert!(read(&data).is_none(), "undated allowlists are inactive");
        data["activeBlocks"][0]["startTime"] = json!(std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64);
        let state = read(&data).unwrap();
        assert_eq!(state.websites.unwrap(), BTreeSet::from(["work.org".into()]));
        assert!(state.apps.unwrap().is_empty());
        // The "except…" footnote appears only while a blocklist actually blocks sites.
        assert!(state.blocked_sites && state.blocked_apps);
        data["activeBlocks"][1]["endTime"] = json!(1);
        let state = read(&data).unwrap();
        assert!(!state.blocked_sites && !state.blocked_apps);
        data["activeBlocks"][1]["endTime"] = json!(9999999999999u64);
        data["blocklists"][0]["apps"] = json!([]);
        assert!(read(&data).unwrap().apps.is_none());
        data["settings"]["showAllowIndicator"] = json!(false);
        assert!(read(&data).is_none());
        data["settings"]["showAllowIndicator"] = json!(true);
        data["activeBlocks"][0]["endTime"] = json!(1);
        assert!(read(&data).is_none());
        std::fs::remove_file(path).unwrap();
    }
}

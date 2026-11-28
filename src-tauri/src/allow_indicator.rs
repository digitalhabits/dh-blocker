//! Read-only view of active desktop allow rules. A closed window stays closed
//! until the active session ends; neither the window nor its controls write rules.
use crate::{block_page::url_is_blocked, native_host};
use serde::Serialize;
use std::{collections::BTreeSet, path::Path, time::Duration};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

const LABEL: &str = "allow-indicator";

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
            apps.extend(block.apps.iter().cloned());
        } else {
            blocked_apps.extend(block.apps.iter().map(|a| a.to_ascii_lowercase()));
        }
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
    })
}

fn open_window(app: &AppHandle) -> tauri::Result<()> {
    const WIDTH: f64 = 300.0;
    let mut window =
        WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("allow-indicator.html".into()))
            .title("Digital Habits: Blocker")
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
        window = window.position(pos.x + (size.width - WIDTH - 16.0).max(0.0), pos.y + 16.0);
    }
    window.build()?;
    Ok(())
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
        let state = read(&data).unwrap();
        assert_eq!(state.websites.unwrap(), BTreeSet::from(["work.org".into()]));
        assert!(state.apps.unwrap().is_empty());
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

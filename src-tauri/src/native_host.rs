// Native-messaging host mode for the ReDD Focus browser extension.
//
// The main binary is registered as the native-messaging host for the
// patched ReDD Focus extension on Chrome / Brave / Edge / Firefox (and
// on macOS, the Safari extension uses SafariWebExtensionHandler.swift
// directly — this file is not involved there).
//
// When the browser spawns this binary, it passes arguments like
// `--native-host chrome-extension://<id>/` (Chromium) or the extension
// id (Firefox). We detect the flag early in `main()` and branch into
// `run()` instead of starting the Tauri UI.
//
// Wire protocol (Chromium / Firefox):
//   each message is a 4-byte little-endian length followed by a
//   UTF-8 JSON payload. stdin = extension -> host, stdout = host ->
//   extension, stderr = free for logging.
//
// Responsibilities:
//   - read redd-block-data.json from the app-data dir,
//   - derive the current blocklist (active-blocks ∩ blocklists.websites
//     at time `now()`),
//   - push `{ "blocklist": [...] }` on connect,
//   - re-derive + re-push on file change (via notify) and every 30 s
//     (for time-only schedule transitions),
//   - drop the empty list when nothing is active so the extension
//     clears cleanly.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

const POLL_INTERVAL: Duration = Duration::from_secs(30);

/// The app writes a browser key here to ask that browser's extension to open
/// its own chrome://extensions page: Chromium drops such URLs from the command line.
pub const OPEN_SETTINGS_FILE: &str = "open-extension-settings";

enum HostEvent {
    Refresh,
    OpenSettings,
    Recv(String),
    StdinClosed,
    StdinError(String),
}

/// Return true if argv signals that the browser invoked us as a
/// native-messaging host. Native-messaging manifests can't pass custom
/// args, so we sniff for browser-supplied argv markers instead:
///   - explicit `--native-host` flag (smoke-test path)
///   - `chrome-extension://<id>/` (Chromium-family argv[1])
///   - the Firefox extension ID (Firefox argv[1])
///   - `--parent-window=...` (Windows argv suffix from chromium / Firefox)
pub fn is_native_host_invocation() -> bool {
    for arg in std::env::args().skip(1) {
        if arg == "--native-host" {
            return true;
        }
        if arg.starts_with("chrome-extension://") {
            return true;
        }
        if arg == crate::native_host_install::FIREFOX_EXT_ID {
            return true;
        }
        if arg.starts_with("--parent-window=") {
            return true;
        }
    }
    false
}

/// Entry point. Blocks until stdin closes.
pub fn run() -> ! {
    #[cfg(target_os = "windows")]
    crate::windows_process::set_native_host_process_directory();

    // `browser=` stays last: diagnostics reads everything after it.
    let launcher = launching_browser();
    log_to_file(&format!(
        "spawned pid={} exe={:?} argv={:?} browser={launcher}",
        std::process::id(),
        std::env::current_exe().ok(),
        std::env::args().collect::<Vec<_>>(),
    ));

    let data_path = match resolve_data_path() {
        Some(p) => p,
        None => {
            log_to_file("resolve_data_path returned None; exiting");
            std::process::exit(1);
        }
    };

    // Background refresh: file-watch + 30 s poll. Read stdin on its
    // own thread so native-host updates do not depend on the extension
    // sending heartbeat messages. Native messaging is commonly quiet
    // extension -> host after connect; blocking this thread on stdin
    // would otherwise prevent pause/stop updates from ever being
    // pushed until the browser writes something.
    let (tx, rx) = mpsc::channel::<HostEvent>();
    let settings_path = data_path.with_file_name(OPEN_SETTINGS_FILE);
    // Blocklist edits are fine at 2 s. The settings request is polled fast:
    // the app's foreground grant only lasts until the user's next input.
    let (slow, fast) = (Duration::from_secs(2), Duration::from_millis(250));
    spawn_file_watcher(&data_path, slow, tx.clone(), || HostEvent::Refresh);
    #[cfg(feature = "classroom")]
    spawn_file_watcher(
        &crate::classroom_policy::room_path(&data_path),
        slow,
        tx.clone(),
        || HostEvent::Refresh,
    );
    spawn_file_watcher(&settings_path, fast, tx.clone(), || HostEvent::OpenSettings);
    spawn_poller(tx.clone());
    spawn_stdin_reader(tx);

    // Push once on connect.
    let (domains, blocks) = derive_payload(&data_path);
    #[cfg(feature = "classroom")]
    let mut room_deadline = classroom_deadline(&blocks);
    send_payload(&domains, &blocks, false);

    // On any refresh signal (file-watch or poll tick), re-derive and
    // push. Stdin events only keep lifecycle/logging wired up.
    loop {
        #[cfg(not(feature = "classroom"))]
        let event = rx.recv();
        #[cfg(feature = "classroom")]
        let event = match room_deadline {
            Some(deadline) => {
                let delay = Duration::from_millis(
                    deadline.saturating_sub(crate::classroom_policy::clock_ms()),
                );
                match rx.recv_timeout(delay) {
                    Ok(event) => Ok(event),
                    Err(mpsc::RecvTimeoutError::Timeout) => Ok(HostEvent::Refresh),
                    Err(mpsc::RecvTimeoutError::Disconnected) => Err(mpsc::RecvError),
                }
            }
            None => rx.recv(),
        };
        match event {
            Ok(HostEvent::Refresh) => {
                log_to_file("refresh signal; deriving payload");
                let (domains, blocks) = derive_payload(&data_path);
                #[cfg(feature = "classroom")]
                {
                    room_deadline = classroom_deadline(&blocks);
                }
                send_payload(&domains, &blocks, false);
            }
            // A full payload, not a bare flag: older extensions replace their
            // rules with whatever a frame carries.
            Ok(HostEvent::OpenSettings) => {
                let key = std::fs::read_to_string(&settings_path).unwrap_or_default();
                let (domains, blocks) = derive_payload(&data_path);
                #[cfg(feature = "classroom")]
                {
                    room_deadline = classroom_deadline(&blocks);
                }
                send_payload(&domains, &blocks, opens_settings_for(&key, &launcher));
            }
            Ok(HostEvent::Recv(s)) => {
                log_to_file(&format!("recv: {s}"));
            }
            Ok(HostEvent::StdinClosed) => {
                log_to_file("stdin EOF; exiting");
                std::process::exit(0);
            }
            Ok(HostEvent::StdinError(e)) => {
                log_to_file(&format!("stdin read error: {e}; exiting"));
                std::process::exit(1);
            }
            Err(_) => {
                log_to_file("event channel closed; exiting");
                std::process::exit(1);
            }
        }
    }
}

/// The browser that launched us. Chromium on Windows goes through
/// `cmd.exe /d /s /c`, so step over it; Firefox (and macOS) launch directly.
/// "unknown" when a parent has gone or its PID was reused (it started after us).
fn launching_browser() -> String {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    let mut pid = Pid::from_u32(std::process::id());
    for _ in 0..2 {
        let Some(child) = sys.process(pid) else { break };
        let Some(parent) = child.parent().and_then(|p| sys.process(p)) else {
            break;
        };
        if parent.start_time() > child.start_time() {
            break;
        }
        let name = parent.name().to_string_lossy().to_lowercase();
        if name != "cmd.exe" {
            return format!("{name}{}", exe_version(parent.exe()));
        }
        pid = parent.pid();
    }
    "unknown".into()
}

/// Waits until `browser` (e.g. "chrome.exe") runs a host for our extension; a zero
/// timeout checks once.
/// Matched by the extension origin Chromium passes, so other extensions' hosts don't count.
#[cfg(target_os = "windows")]
pub fn wait_for_host(browser: &str, timeout: Duration) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let origins: Vec<String> = crate::native_host_install::chromium_extension_ids()
        .iter()
        .map(|id| format!("chrome-extension://{id}/"))
        .collect();
    let deadline = std::time::Instant::now() + timeout;
    let mut sys = System::new();
    loop {
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
        );
        let named = |pid: Option<sysinfo::Pid>, name: &str| {
            pid.and_then(|p| sys.process(p))
                .is_some_and(|p| p.name().eq_ignore_ascii_case(name))
        };
        let found = sys.processes().values().any(|p| {
            !p.name().eq_ignore_ascii_case("cmd.exe")
                && p.cmd()
                    .iter()
                    .any(|a| origins.iter().any(|o| a.to_string_lossy() == *o))
                && named(p.parent(), "cmd.exe")
                && named(p.parent().and_then(|c| sys.process(c)?.parent()), browser)
        });
        if found || std::time::Instant::now() >= deadline {
            return found;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(target_os = "windows")]
fn exe_version(exe: Option<&std::path::Path>) -> String {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    };
    let Some(exe) = exe else {
        return String::new();
    };
    let path = crate::native_host_install::to_wide(&exe.to_string_lossy());
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None);
        let mut buf = vec![0u8; size as usize];
        if size == 0
            || GetFileVersionInfoW(PCWSTR(path.as_ptr()), None, size, buf.as_mut_ptr().cast())
                .is_err()
        {
            return String::new();
        }
        let (mut info, mut len) = (std::ptr::null_mut(), 0u32);
        if !VerQueryValueW(buf.as_ptr().cast(), w!("\\"), &mut info, &mut len).as_bool()
            || info.is_null()
        {
            return String::new();
        }
        let f = &*(info as *const VS_FIXEDFILEINFO);
        let (ms, ls) = (f.dwProductVersionMS, f.dwProductVersionLS);
        format!(" {}.{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16, ls & 0xffff)
    }
}

#[cfg(not(target_os = "windows"))]
fn exe_version(_exe: Option<&std::path::Path>) -> String {
    String::new()
}

/// The extension only sends small messages; refuse larger ones before allocating.
const MAX_INBOUND_BYTES: usize = 1 << 20;

fn read_payload(reader: &mut impl Read, len: usize) -> std::io::Result<Vec<u8>> {
    if len > MAX_INBOUND_BYTES {
        return Err(std::io::Error::other("message too large"));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(payload)
}

fn spawn_stdin_reader(tx: mpsc::Sender<HostEvent>) {
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut stdin_lock = stdin.lock();
        loop {
            let mut len_buf = [0u8; 4];
            match stdin_lock.read_exact(&mut len_buf) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    let _ = tx.send(HostEvent::StdinClosed);
                    return;
                }
                Err(e) => {
                    let _ = tx.send(HostEvent::StdinError(e.to_string()));
                    return;
                }
            }
            let len = u32::from_le_bytes(len_buf) as usize;
            let payload = match read_payload(&mut stdin_lock, len) {
                Ok(payload) => payload,
                Err(e) => {
                    let _ = tx.send(HostEvent::StdinError(format!("payload: {e}")));
                    return;
                }
            };

            // We accept but don't currently act on extension -> host
            // messages beyond logging. Heartbeats from the extension
            // could live here later.
            if let Ok(s) = std::str::from_utf8(&payload) {
                let _ = tx.send(HostEvent::Recv(s.to_string()));
            }
        }
    });
}

/// Send a payload to the extension over stdout. Emits both the legacy flat
/// `blocklist` (domain strings) and the richer `blocks` array
/// (per-block metadata: name, emoji, color, mode, source, startedAt, endsAt).
/// `blocklist` remains the backward-compatible contract: only blocklist-mode
/// website domains belong there. `blocks` is additive, so allowlist-only
/// website sessions intentionally serialize as an empty flat `blocklist` plus
/// one or more allowlist entries in `blocks`.
fn send_payload(domains: &[String], blocks: &[BlockInfo], open_settings: bool) {
    let body = match payload_json(domains, blocks, open_settings) {
        Ok(b) => b,
        Err(e) => {
            log_to_file(&format!("serialize error: {e}"));
            return;
        }
    };
    let len = (body.len() as u32).to_le_bytes();
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    if lock
        .write_all(&len)
        .and_then(|_| lock.write_all(&body))
        .is_err()
    {
        // The browser likely closed the pipe; exit cleanly.
        std::process::exit(0);
    }
    let _ = lock.flush();
    log_to_file(&format!(
        "sent blocklist ({} domains, {} blocks)",
        domains.len(),
        blocks.len()
    ));
}

fn payload_json(
    domains: &[String],
    blocks: &[BlockInfo],
    open_settings: bool,
) -> serde_json::Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Msg<'a> {
        blocklist: &'a [String],
        blocks: &'a [BlockInfo],
        #[serde(
            rename = "openExtensionSettings",
            skip_serializing_if = "std::ops::Not::not"
        )]
        open_settings: bool,
    }
    let msg = Msg {
        blocklist: domains,
        blocks,
        open_settings,
    };
    serde_json::to_vec(&msg)
}

/// Whether the browser key the app wrote names the browser that launched us
/// (`launcher` is `launching_browser()`, e.g. "msedge.exe 156.0…").
fn opens_settings_for(key: &str, launcher: &str) -> bool {
    match key.trim() {
        "chrome" => launcher.starts_with("chrome.exe"),
        "edge" => launcher.starts_with("msedge.exe"),
        "brave" => launcher.starts_with("brave.exe"),
        _ => false,
    }
}

fn spawn_file_watcher(
    path: &std::path::Path,
    every: Duration,
    tx: mpsc::Sender<HostEvent>,
    event: fn() -> HostEvent,
) {
    let path = path.to_path_buf();
    // We poll mtime rather than depend on the `notify` crate so this
    // module stays dependency-light and works identically on every OS.
    let mut last = mtime(&path);
    std::thread::spawn(move || loop {
        std::thread::sleep(every);
        let current = mtime(&path);
        if current != last {
            last = current;
            let _ = tx.send(event());
        }
    });
}

fn spawn_poller(tx: mpsc::Sender<HostEvent>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(POLL_INTERVAL);
        let _ = tx.send(HostEvent::Refresh);
    });
}

fn mtime(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Per-block metadata sent alongside the flat `blocklist`. Mirrors the
/// additive `blocks[]` shape the ReDD Focus extension reads and forwards to
/// `blocked.html` for the pill / source / countdown UI. Consumers must treat
/// every field here as optional/backward-compatible and fall back to legacy
/// flat-blocklist behavior when `blocks` or `mode` are absent.
#[derive(Debug, Clone, Serialize)]
pub struct BlockInfo {
    #[serde(rename = "blocklistId")]
    pub blocklist_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// `"blocklist"` (default) or `"allowlist"`. In allowlist mode `domains`
    /// lists sites the user *may* visit; everything else is blocked.
    pub mode: String,
    pub domains: Vec<String>,
    /// Apps from the blocklist for this active segment (blocked or allowed
    /// depending on `mode`). Omitted on the extension wire when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    pub source: &'static str, // "schedule" | "activeBlock"
    #[serde(rename = "endsAt", skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<u64>,
    #[serde(rename = "startedAt", skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
}

#[cfg(test)]
fn default_blocklist_mode() -> String {
    "blocklist".to_string()
}

pub fn blocklist_mode_is_allowlist(mode: &str) -> bool {
    mode.eq_ignore_ascii_case("allowlist")
}

/// `(name, emoji, color, mode, websites_lowercased, apps)` for one blocklist.
type BlocklistMeta = (
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    Vec<String>,
    Vec<String>,
);

/// Read redd-block-data.json and compute (a) the deduped legacy flat
/// blocklist domain list, (b) the additive per-block metadata array sorted
/// ascending by `endsAt`. This is the single source of truth for what the
/// extension sees on every frame.
pub fn derive_payload(data_path: &std::path::Path) -> (Vec<String>, Vec<BlockInfo>) {
    // mtime-keyed parse cache: this runs on every watcher/enforcer tick,
    // but the file only changes on user actions. The derivation below
    // stays live (it depends on now()); only the parse is cached.
    let data = match crate::data_cache::read(data_path) {
        Some(d) => d,
        None => return (vec![], vec![]),
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    #[cfg(feature = "classroom")]
    let classroom = match crate::classroom_policy::active_room(data_path, now_ms)
        .filter(|room| !room.websites.is_empty())
    {
        // Personal rules cannot widen the room or block its required sites.
        Some(room) if room.is_allowlist() => {
            return (Vec::new(), vec![classroom_block_info(&room)])
        }
        room => room.map(|room| classroom_block_info(&room)),
    };

    let blocklists = data
        .get("blocklists")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let active = data
        .get("activeBlocks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let schedules = data
        .get("schedules")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let blocklist_meta = |id: &str| -> Option<BlocklistMeta> {
        blocklists
            .iter()
            .find(|b| b.get("id").and_then(|v| v.as_str()) == Some(id))
            .map(|b| {
                let name = b.get("name").and_then(|v| v.as_str()).map(String::from);
                let emoji = b.get("emoji").and_then(|v| v.as_str()).map(String::from);
                let color = b.get("color").and_then(|v| v.as_str()).map(String::from);
                let mode = b
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("blocklist")
                    .to_string();
                let websites: Vec<String> = b
                    .get("websites")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(normalize_website_entry))
                            .collect()
                    })
                    .unwrap_or_default();
                let apps: Vec<String> = b
                    .get("apps")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .filter(|n| !crate::app_watcher::is_protected_app_name(n))
                            .collect()
                    })
                    .unwrap_or_default();
                (name, emoji, color, mode, websites, apps)
            })
    };

    let mut domains: std::collections::BTreeSet<String> = Default::default();
    let mut blocks: Vec<BlockInfo> = Vec::new();

    for ab in &active {
        let start = ab.get("startTime").and_then(|v| v.as_u64()).unwrap_or(0);
        let end = ab.get("endTime").and_then(|v| v.as_u64()).unwrap_or(0);
        if one_off_pause_active(ab, now_ms) || now_ms < start || now_ms >= end {
            continue;
        }
        let id = match ab.get("blocklistId").and_then(|v| v.as_str()) {
            Some(s) => s,
            None => continue,
        };
        if let Some((name, emoji, color, mode, websites, apps)) = blocklist_meta(id) {
            // Flat `blocklist` is legacy extension blacklist semantics — only
            // blocklist-mode domains belong here. Allowlist enforcement reads
            // `blocks[].mode` + `blocks[].domains` instead.
            if !blocklist_mode_is_allowlist(&mode) {
                for w in &websites {
                    domains.insert(w.clone());
                }
            }
            blocks.push(BlockInfo {
                blocklist_id: id.to_string(),
                name,
                emoji,
                color,
                mode,
                domains: websites,
                apps,
                source: "activeBlock",
                ends_at: Some(end),
                started_at: Some(start),
            });
        }
    }

    for sch in &schedules {
        let m = match match_schedule_now(sch, now_ms) {
            Some(m) => m,
            None => continue,
        };
        let id = match sch.get("blocklistId").and_then(|v| v.as_str()) {
            Some(s) => s,
            None => continue,
        };
        if let Some((name, emoji, color, mode, websites, apps)) = blocklist_meta(id) {
            if !blocklist_mode_is_allowlist(&mode) {
                for w in &websites {
                    domains.insert(w.clone());
                }
            }
            blocks.push(BlockInfo {
                blocklist_id: id.to_string(),
                name,
                emoji,
                color,
                mode,
                domains: websites,
                apps,
                source: "schedule",
                ends_at: m.ends_at,
                started_at: m.started_at,
            });
        }
    }

    #[cfg(feature = "classroom")]
    if let Some(room) = classroom {
        domains.extend(room.domains.iter().cloned());
        blocks.push(room);
    }
    blocks.sort_by_key(|b| b.ends_at.unwrap_or(u64::MAX));
    (domains.into_iter().collect(), blocks)
}

#[cfg(feature = "classroom")]
fn classroom_block_info(room: &crate::classroom_policy::Room) -> BlockInfo {
    BlockInfo {
        blocklist_id: format!("classroom:{}", room.room_id),
        name: Some(room.name.clone()),
        emoji: None,
        color: None,
        mode: room.mode.as_str().to_string(),
        domains: room
            .websites
            .iter()
            .map(|site| normalize_website_entry(site))
            .collect(),
        apps: room.app_names().cloned().collect(),
        source: "classroom",
        ends_at: Some(room.ends_at),
        started_at: Some(room.started_at),
    }
}

#[cfg(feature = "classroom")]
fn classroom_deadline(blocks: &[BlockInfo]) -> Option<u64> {
    blocks
        .iter()
        .find(|block| block.source == "classroom")?
        .ends_at
}

/// Backward-compatible wrapper that returns just the flat domain list.
pub fn derive_blocklist(data_path: &std::path::Path) -> Vec<String> {
    derive_payload(data_path).0
}

/// Effective blocked-app set at `now()`, mirroring the frontend's
/// `updateBlockedApps` merge of active one-offs and live schedule
/// segments. App-only schedules (no websites) still contribute here
/// even though `derive_payload` only surfaces domains.
pub fn derive_blocked_apps(data_path: &std::path::Path) -> Vec<String> {
    #[cfg(feature = "classroom")]
    if let Some(room) =
        crate::classroom_policy::active_room(data_path, crate::classroom_policy::clock_ms())
    {
        return desired_classroom_apps(data_path, &room).0;
    }
    derive_personal_blocked_apps(data_path)
}

pub(crate) fn derive_personal_blocked_apps(data_path: &std::path::Path) -> Vec<String> {
    let data = match crate::data_cache::read(data_path) {
        Some(d) => d,
        None => return vec![],
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let blocklists = data
        .get("blocklists")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let active = data
        .get("activeBlocks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let schedules = data
        .get("schedules")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let blocklist_apps = |id: &str| -> Option<(String, Vec<String>)> {
        blocklists
            .iter()
            .find(|b| b.get("id").and_then(|v| v.as_str()) == Some(id))
            .map(|b| {
                let mode = b
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("blocklist")
                    .to_string();
                let apps: Vec<String> = b
                    .get("apps")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                (mode, apps)
            })
    };

    let mut apps: std::collections::BTreeSet<String> = Default::default();

    for ab in &active {
        let start = ab.get("startTime").and_then(|v| v.as_u64()).unwrap_or(0);
        let end = ab.get("endTime").and_then(|v| v.as_u64()).unwrap_or(0);
        if one_off_pause_active(ab, now_ms) || now_ms < start || now_ms >= end {
            continue;
        }
        let Some(id) = ab.get("blocklistId").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some((mode, block_apps)) = blocklist_apps(id) else {
            continue;
        };
        if blocklist_mode_is_allowlist(&mode) {
            continue;
        }
        for app in block_apps {
            if !crate::app_watcher::is_protected_app_name(&app) {
                apps.insert(app);
            }
        }
    }

    for sch in &schedules {
        if match_schedule_now(sch, now_ms).is_none() {
            continue;
        }
        let Some(id) = sch.get("blocklistId").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some((mode, block_apps)) = blocklist_apps(id) else {
            continue;
        };
        if blocklist_mode_is_allowlist(&mode) {
            continue;
        }
        for app in block_apps {
            if !crate::app_watcher::is_protected_app_name(&app) {
                apps.insert(app);
            }
        }
    }

    apps.into_iter().collect()
}

/// Effective allowed-app set for allowlist-mode blocks at `now()`.
/// Mirrors the frontend's `collectAllowedApps` merge.
pub fn derive_allowed_apps(data_path: &std::path::Path) -> Vec<String> {
    #[cfg(feature = "classroom")]
    if let Some(room) =
        crate::classroom_policy::active_room(data_path, crate::classroom_policy::clock_ms())
    {
        return desired_classroom_apps(data_path, &room).1;
    }
    derive_personal_allowed_apps(data_path)
}

pub(crate) fn derive_personal_allowed_apps(data_path: &std::path::Path) -> Vec<String> {
    let data = match crate::data_cache::read(data_path) {
        Some(d) => d,
        None => return vec![],
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let blocklists = data
        .get("blocklists")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let active = data
        .get("activeBlocks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let schedules = data
        .get("schedules")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let blocklist_apps = |id: &str| -> Option<(String, Vec<String>)> {
        blocklists
            .iter()
            .find(|b| b.get("id").and_then(|v| v.as_str()) == Some(id))
            .map(|b| {
                let mode = b
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("blocklist")
                    .to_string();
                let apps: Vec<String> = b
                    .get("apps")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                (mode, apps)
            })
    };

    let mut apps: std::collections::BTreeSet<String> = Default::default();

    for ab in &active {
        let start = ab.get("startTime").and_then(|v| v.as_u64()).unwrap_or(0);
        let end = ab.get("endTime").and_then(|v| v.as_u64()).unwrap_or(0);
        if one_off_pause_active(ab, now_ms) || now_ms < start || now_ms >= end {
            continue;
        }
        let Some(id) = ab.get("blocklistId").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some((mode, block_apps)) = blocklist_apps(id) else {
            continue;
        };
        if !blocklist_mode_is_allowlist(&mode) {
            continue;
        }
        for app in block_apps {
            if !crate::app_watcher::is_protected_app_name(&app) {
                apps.insert(app);
            }
        }
    }

    for sch in &schedules {
        if match_schedule_now(sch, now_ms).is_none() {
            continue;
        }
        let Some(id) = sch.get("blocklistId").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some((mode, block_apps)) = blocklist_apps(id) else {
            continue;
        };
        if !blocklist_mode_is_allowlist(&mode) {
            continue;
        }
        for app in block_apps {
            if !crate::app_watcher::is_protected_app_name(&app) {
                apps.insert(app);
            }
        }
    }

    apps.into_iter().collect()
}

#[cfg(feature = "classroom")]
pub(crate) fn desired_classroom_apps(
    data_path: &std::path::Path,
    room: &crate::classroom_policy::Room,
) -> (Vec<String>, Vec<String>, bool) {
    use std::collections::BTreeSet;
    let room_apps = room.app_names().cloned();
    if room.is_allowlist() && !room.apps.is_empty() {
        let allowed = room_apps.collect::<BTreeSet<_>>().into_iter().collect();
        return (Vec::new(), allowed, true);
    }
    let blocked = derive_personal_blocked_apps(data_path)
        .into_iter()
        .chain(room_apps)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let allowed = derive_personal_allowed_apps(data_path);
    let allowlist_active = !allowed.is_empty();
    (blocked, allowed, allowlist_active)
}

/// Apps a classroom's allow list never hides, whatever the teacher listed:
/// macOS System Settings, under its current and its older name.
#[cfg(feature = "classroom")]
const ROOM_ALWAYS_ALLOWED: &[&str] = &["System Settings", "System Preferences"];

/// What the app watcher enforces during a classroom, as (quit, hidden,
/// allowed, allow mode on). The room's own blocked apps are hidden, never
/// quit: the teacher chose them, and a quit can cost a student unsaved work.
/// An app the student also blocks for themself stays on the quit list, as
/// that choice was theirs.
#[cfg(feature = "classroom")]
pub(crate) fn classroom_watcher_apps(
    data_path: &std::path::Path,
    room: &crate::classroom_policy::Room,
) -> (Vec<String>, Vec<String>, Vec<String>, bool) {
    let (blocked, mut allowed, allowlist_active) = desired_classroom_apps(data_path, room);
    if room.is_allowlist() {
        // A student needs Wi-Fi, sound and display settings in class, and a
        // teacher's list will never think to name them. A student's own allow
        // space still hides System Settings: that choice was theirs.
        //
        // Failure direction: this leaves the place where website blocking can
        // be switched off within reach. The teacher's page shows that as
        // "Websites not blocked", so it is seen rather than prevented.
        if allowlist_active {
            allowed.extend(ROOM_ALWAYS_ALLOWED.iter().map(|app| app.to_string()));
        }
        return (blocked, Vec::new(), allowed, allowlist_active);
    }
    let personal = derive_personal_blocked_apps(data_path);
    let hidden: Vec<String> = room
        .app_names()
        .filter(|app| !personal.contains(app))
        .cloned()
        .collect();
    let quit = blocked
        .into_iter()
        .filter(|app| !hidden.contains(app))
        .collect();
    (quit, hidden, allowed, allowlist_active)
}

#[derive(Debug, Clone, Copy)]
struct ScheduleMatch {
    started_at: Option<u64>,
    ends_at: Option<u64>,
}

/// Whether a one-off block's pause still suppresses enforcement at `now_ms`.
///
/// Mirrors the schedule rule in `match_schedule_now`: a pause holds only until
/// `pauseEndTime`. Derivation must not wait for the frontend to clear
/// `isPaused` — that sweep is a 1 s JS interval in `src/render.js`, and macOS
/// throttles WKWebView timers while the window is hidden, which is the app's
/// normal tray state. Keying off the flag alone left a block silently
/// unenforced past its pause end.
///
/// A missing `pauseEndTime` reads as "not paused" for one-off blocks. The
/// app never writes that shape for a block (switching a Manual space off
/// deletes its block, and timed pauses always carry an end time), so it can
/// only come from a hand-edited data file — and then it fails safe, towards
/// blocking. Schedules are the deliberate exception: see `match_schedule_now`.
pub(crate) fn one_off_pause_active(active_block: &Value, now_ms: u64) -> bool {
    let paused = active_block
        .get("isPaused")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !paused {
        return false;
    }
    let pause_end = active_block
        .get("pauseEndTime")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    pause_end > now_ms
}

/// If any segment of `schedule` is active at `now_ms`, return the
/// absolute start/end epoch-ms of that segment occurrence. Mirrors the
/// frontend `isScheduleSegmentActiveNow` semantics including
/// cross-midnight, all-day, and pause-aware rules.
fn match_schedule_now(schedule: &Value, now_ms: u64) -> Option<ScheduleMatch> {
    let paused = schedule
        .get("isPaused")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    // `isPaused` with no `pauseEndTime` is a schedule the user switched OFF
    // (the card switch writes exactly this after the override challenge). The
    // frontend engine and iOS all read it as "paused until turned on
    // again", and desktop must agree or a switched-off space would keep
    // blocking on macOS/Windows only.
    if paused {
        match schedule.get("pauseEndTime").and_then(|v| v.as_u64()) {
            Some(end) if end <= now_ms => {} // timed pause already over
            _ => return None,                // still paused, or switched off
        }
    }
    let segments = schedule
        .get("resolvedSegments")
        .and_then(|v| v.as_array())
        .or_else(|| schedule.get("segments").and_then(|v| v.as_array()))?;
    let (wd, hour, minute, sec) = local_time_components_full(now_ms)?;
    let now_min = hour as u32 * 60 + minute as u32;

    // Today's local-midnight as epoch ms. Computed by subtracting the
    // local time-of-day offset from now_ms — works across DST jumps as
    // long as the local-time components themselves are correct.
    let today_offset_secs = (hour as u64) * 3600 + (minute as u64) * 60 + (sec as u64);
    let now_secs = now_ms / 1000;
    let midnight_today_ms = now_secs.saturating_sub(today_offset_secs) * 1000;
    let yesterday_midnight_ms = midnight_today_ms.saturating_sub(86_400_000);

    for seg in segments {
        if let (Some(active_from), Some(active_until)) = (
            seg.get("activeFromTimestampMs").and_then(|v| v.as_u64()),
            seg.get("activeUntilTimestampMs").and_then(|v| v.as_u64()),
        ) {
            if now_ms >= active_from && now_ms < active_until {
                return Some(ScheduleMatch {
                    started_at: Some(active_from),
                    ends_at: Some(active_until),
                });
            }
            continue;
        }

        let sh = seg.get("startHour").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let sm = seg.get("startMinute").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let eh = seg.get("endHour").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let em = seg.get("endMinute").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let start_min = sh * 60 + sm;
        let end_min = eh * 60 + em;
        let days: Vec<u8> = seg
            .get("days")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_u64().map(|x| x as u8))
                    .collect()
            })
            .unwrap_or_default();

        let all_day = start_min == end_min;
        if all_day {
            if days.contains(&wd) {
                return Some(ScheduleMatch {
                    started_at: Some(midnight_today_ms),
                    ends_at: Some(midnight_today_ms + 86_400_000),
                });
            }
            continue;
        }

        if start_min < end_min {
            if days.contains(&wd) && now_min >= start_min && now_min < end_min {
                return Some(ScheduleMatch {
                    started_at: Some(midnight_today_ms + start_min as u64 * 60_000),
                    ends_at: Some(midnight_today_ms + end_min as u64 * 60_000),
                });
            }
        } else {
            // Cross-midnight.
            let yesterday = (wd + 6) % 7;
            if days.contains(&wd) && now_min >= start_min {
                return Some(ScheduleMatch {
                    started_at: Some(midnight_today_ms + start_min as u64 * 60_000),
                    ends_at: Some(midnight_today_ms + 86_400_000 + end_min as u64 * 60_000),
                });
            }
            if days.contains(&yesterday) && now_min < end_min {
                return Some(ScheduleMatch {
                    started_at: Some(yesterday_midnight_ms + start_min as u64 * 60_000),
                    ends_at: Some(midnight_today_ms + end_min as u64 * 60_000),
                });
            }
        }
    }
    None
}

/// Return (weekday 0=Mon..6=Sun, hour 0..23, minute 0..59, second 0..59)
/// in the system local timezone. Uses libc `localtime_r` on unix and
/// `GetLocalTime` on Windows.
///
/// NOTE on weekday encoding: schedule `days` arrays in
/// `redd-block-data.json` are authored by `src/app.js` using the
/// JS Mon=0..Sun=6 convention (see
/// `isScheduleSegmentActiveNow`'s `currentDay` mapping). Both
/// `tm_wday` and Win32 `SYSTEMTIME.wDayOfWeek` are Sun=0..Sat=6, so
/// we shift here once at the source — *not* in `match_schedule_now`
/// — to keep the comparison sites identical to the JS predicate.
fn local_time_components_full(now_ms: u64) -> Option<(u8, u8, u8, u8)> {
    /// C-Sun=0..Sat=6 → JS-Mon=0..Sun=6.
    fn shift_weekday(c_wday: u8) -> u8 {
        if c_wday == 0 {
            6
        } else {
            c_wday - 1
        }
    }

    let secs = (now_ms / 1000) as i64;
    #[cfg(unix)]
    unsafe {
        let time: libc::time_t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&time, &mut tm).is_null() {
            return None;
        }
        Some((
            shift_weekday(tm.tm_wday as u8),
            tm.tm_hour as u8,
            tm.tm_min as u8,
            tm.tm_sec as u8,
        ))
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows::Win32::System::Time::FileTimeToSystemTime;
        // Convert unix seconds to a FILETIME (100ns ticks since 1601-01-01).
        const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
        let ticks = secs * 10_000_000 + EPOCH_DIFF_100NS;
        let ft = FILETIME {
            dwLowDateTime: (ticks as u32),
            dwHighDateTime: ((ticks >> 32) as u32),
        };
        let mut utc = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
        unsafe {
            if FileTimeToSystemTime(&ft, &mut utc).is_err() {
                return None;
            }
            if windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime(None, &utc, &mut local)
                .is_err()
            {
                return None;
            }
        }
        Some((
            shift_weekday(local.wDayOfWeek as u8),
            local.wHour as u8,
            local.wMinute as u8,
            local.wSecond as u8,
        ))
    }
}

/// Canonical app-data path for the running user.
///
/// The native host runs as a child of the user's browser (not as the
/// Tauri app), so it can't ask Tauri for `app_data_dir()`. It does not
/// need to: `canonical_data_path_static` resolves the same per-user path
/// without a handle, and routing through it is what keeps the host and
/// the app on one file. Both run as the same user — the browser that
/// spawned us was launched by them.
///
/// Order:
///   1. The canonical per-user path, if it already exists.
///   2. `<app data>/com.redd.block/...` — an earlier bundle id used by
///      some pre-v1.0 builds; keeps native-messaging working through the
///      migration window.
///   3. The canonical path regardless, so file-watch picks up its first
///      write.
pub fn resolve_data_path() -> Option<PathBuf> {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let canonical = crate::commands::canonical_data_path_static();
        if canonical.exists() {
            return Some(canonical);
        }
        if let Some(base) = dirs::data_dir() {
            let legacy = base.join("com.redd.block").join("redd-block-data.json");
            if legacy.exists() {
                return Some(legacy);
            }
        }
        Some(canonical)
    }
}

/// Append a line to a debug log alongside the app-data file. The
/// installed browser also captures stderr into its own log; this file
/// is just so the user (or us) can find out what happened.
fn log_to_file(msg: &str) {
    let Some(mut path) = resolve_data_path() else {
        return;
    };
    path.pop();
    path.push("native-host.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{ts}] {msg}");
    }
    // Also emit to stderr; browsers capture it.
    let _ = writeln!(std::io::stderr(), "{msg}");
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DerivedBlocklist {
    pub domains: Vec<String>,
}

/// Canonical form of a stored website entry: lowercased, without a leading
/// `www.` label. Matching is "host == entry or a subdomain of entry", so an
/// entry kept as `www.example.com` would never match `example.com` and the
/// block would silently miss the bare domain. The input field strips `www.`
/// too (`cleanDomainInput` in `src/website-input.js`); this covers data saved
/// before it did, imports, and hand-edited files. Deliberately widens the
/// entry to the whole site — for a blocklist that errs toward blocking, which
/// is what someone typing `www.` meant. `www.com` itself is left alone.
fn normalize_website_entry(entry: &str) -> String {
    let lower = entry.trim().to_lowercase();
    match lower.strip_prefix("www.") {
        Some(rest) if rest.contains('.') => rest.to_string(),
        _ => lower,
    }
}

#[cfg(test)]
mod tests;

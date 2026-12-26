// Install the native-messaging manifest(s) so the browser knows to
// spawn this binary when the extension calls `connectNative`.
//
// - macOS / Linux: write a JSON manifest into each browser's
//   NativeMessagingHosts directory. All user-scope; no admin needed.
// - Windows: write a JSON manifest to a user-scoped directory and
//   register its path in `HKCU\Software\<Vendor>\<Browser>\NativeMessagingHosts\<name>`.
//
// Safari is not covered here — Safari routes native messaging
// directly to `SafariWebExtensionHandler.swift` inside the signed app
// bundle; there is no manifest file.

use std::path::PathBuf;

use serde::Serialize;
use serde_json::json;

pub const HOST_NAME: &str = "com.ulriklyngs.mindshield";
pub const FIREFOX_EXT_ID: &str = "mindshield@example.com";
pub const CHROMIUM_EXT_ID: &str = "hhblkhfdjijdinijakbmcpkmdfhoadcd";
/// Microsoft Edge Add-ons listing ID — differs from the Chrome Web
/// Store ID when the user installs manually from edge://extensions.
pub const EDGE_ADDONS_EXT_ID: &str = "gmjfgjdhnhcegfelcddbdljdffiaepam";
/// Bundle identifier of the legacy bundled Safari Web Extension (no longer
/// shipped). Still referenced for duplicate-extension detection when a
/// user has both the App Store ReDD Focus and an old embedded copy.
pub const SAFARI_EXT_ID: &str = "com.reddblock.SafariExtension";

/// Every Chromium-family extension ID ReDD Blocker treats as ReDD Focus.
/// Includes both the Chrome Web Store ID (auto-install hint) and the
/// Edge Add-ons ID (manual install from Microsoft's store).
pub fn chromium_extension_ids() -> Vec<String> {
    let mut ids = vec![CHROMIUM_EXT_ID.to_string(), EDGE_ADDONS_EXT_ID.to_string()];
    if cfg!(debug_assertions) {
        if let Ok(extra) = std::env::var("REDD_DEV_EXT_ID") {
            for id in extra.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
                ids.push(id.to_string());
            }
        }
    }
    ids.sort();
    ids.dedup();
    ids
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BrowserTarget {
    Chrome,
    Brave,
    Edge,
    Firefox,
}

impl BrowserTarget {
    #[allow(dead_code)] // iterated by the non-macOS install path
    fn all() -> [BrowserTarget; 4] {
        [
            BrowserTarget::Chrome,
            BrowserTarget::Brave,
            BrowserTarget::Edge,
            BrowserTarget::Firefox,
        ]
    }

    /// Directory where the browser expects to find native-messaging
    /// host manifests. User-scope only.
    #[cfg_attr(target_os = "windows", allow(unused_variables))] // `home` is macOS/Linux only
    fn manifest_dir(self) -> Option<PathBuf> {
        let home = dirs::home_dir()?;
        #[cfg(target_os = "macos")]
        {
            let p = match self {
                BrowserTarget::Chrome => {
                    "Library/Application Support/Google/Chrome/NativeMessagingHosts"
                }
                BrowserTarget::Brave => {
                    "Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts"
                }
                BrowserTarget::Edge => {
                    "Library/Application Support/Microsoft Edge/NativeMessagingHosts"
                }
                BrowserTarget::Firefox => {
                    "Library/Application Support/Mozilla/NativeMessagingHosts"
                }
            };
            Some(home.join(p))
        }
        #[cfg(target_os = "windows")]
        {
            // Windows doesn't use a per-browser directory; the manifest
            // lives wherever we want and is referenced by registry key.
            let _ = self;
            Some(crate::product_identity::windows_primary_local_product_dir()?.join("native-host"))
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        {
            let p = match self {
                BrowserTarget::Chrome => ".config/google-chrome/NativeMessagingHosts",
                BrowserTarget::Brave => ".config/BraveSoftware/Brave-Browser/NativeMessagingHosts",
                BrowserTarget::Edge => ".config/microsoft-edge/NativeMessagingHosts",
                BrowserTarget::Firefox => ".mozilla/native-messaging-hosts",
            };
            Some(home.join(p))
        }
    }
}

/// Build the JSON manifest body for a given browser. Chromium and
/// Firefox have slightly different schemas:
///   - Chromium uses `allowed_origins` with chrome-extension://<id>/
///   - Firefox uses `allowed_extensions` with <addon@id>
///
/// In debug builds, comma-separated IDs from `REDD_DEV_EXT_ID` are
/// appended to `allowed_origins` so an unpacked dev extension can
/// connect alongside the production-store one. The env var is ignored
/// in release builds so production users only ever trust the store ID.
fn manifest_body(browser: BrowserTarget, binary_path: &str) -> serde_json::Value {
    let mut obj = json!({
        "name": HOST_NAME,
        "description": "Digital Habits Blocker native messaging host",
        "path": binary_path,
        "type": "stdio",
    });
    match browser {
        BrowserTarget::Firefox => {
            obj["allowed_extensions"] = json!([FIREFOX_EXT_ID]);
        }
        _ => {
            let origins: Vec<String> = chromium_extension_ids()
                .into_iter()
                .map(|id| format!("chrome-extension://{id}/"))
                .collect();
            obj["allowed_origins"] = json!(origins);
        }
    }
    obj
}

/// Path the native-messaging manifest will reference. We want the
/// currently-running Tauri binary so that spawning it with the
/// `--native-host` argument enters the stdio loop.
pub fn current_binary_path() -> Option<String> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(String::from))
}

/// Microsoft Store (MSIX) installs live under `WindowsApps`, which
/// browsers cannot spawn as a native-messaging host.
#[cfg(target_os = "windows")]
pub fn is_msix_packaged_exe_path(path: &std::path::Path) -> bool {
    path.to_string_lossy()
        .to_ascii_lowercase()
        .contains("windowsapps")
}

#[cfg(not(target_os = "windows"))]
pub fn is_msix_packaged_exe_path(_path: &std::path::Path) -> bool {
    false
}

/// Path the native-messaging manifest should reference right now.
/// Repairs a missing or outdated staged executable; otherwise only reads
/// metadata, so current installations are cheap to check during profile scans.
#[cfg(target_os = "windows")]
fn host_binary_path_for_manifest() -> std::io::Result<String> {
    let source = std::env::current_exe().map_err(|e| std::io::Error::other(e.to_string()))?;
    if is_msix_packaged_exe_path(&source) {
        let dest_dir = native_host_stage_dir()
            .ok_or_else(|| std::io::Error::other("cannot resolve LOCALAPPDATA"))?;
        let dest_exe = dest_dir.join(STAGED_NATIVE_HOST_EXE);
        if dest_exe.exists() {
            // The whole top level, not just the exe: the host also needs
            // the DLLs beside it, and status polls are now the only cheap
            // path that would notice one going missing.
            if source
                .parent()
                .map_or(true, |install_dir| stage_is_stale(install_dir, &dest_dir))
            {
                ensure_staged_native_host(&source)?;
            }
            return dest_exe
                .to_str()
                .map(String::from)
                .ok_or_else(|| std::io::Error::other("non-utf8 staged path"));
        }
        return ensure_staged_native_host(&source);
    }
    source
        .to_str()
        .map(String::from)
        .ok_or_else(|| std::io::Error::other("non-utf8 exe path"))
}

#[cfg(not(target_os = "windows"))]
fn host_binary_path_for_manifest() -> std::io::Result<String> {
    std::env::current_exe()
        .map_err(|e| std::io::Error::other(e.to_string()))?
        .to_str()
        .map(String::from)
        .ok_or_else(|| std::io::Error::other("non-utf8 exe path"))
}

/// Path written into native-messaging manifests. MSIX builds stage a
/// full copy of the install dir under `%LOCALAPPDATA%` (exe + DLLs).
fn manifest_binary_path() -> std::io::Result<String> {
    #[cfg(target_os = "windows")]
    {
        let source = std::env::current_exe().map_err(|e| std::io::Error::other(e.to_string()))?;
        if is_msix_packaged_exe_path(&source) {
            return ensure_staged_native_host(&source);
        }
    }
    host_binary_path_for_manifest()
}

#[cfg(target_os = "windows")]
fn staged_copy_stale(source_exe: &std::path::Path, dest_exe: &std::path::Path) -> bool {
    match (source_exe.metadata(), dest_exe.metadata()) {
        (Ok(src_meta), Ok(dest_meta)) => {
            src_meta.len() != dest_meta.len()
                || src_meta.modified().ok() > dest_meta.modified().ok()
        }
        _ => true,
    }
}

/// Metadata-only check of the MSIX staging dir against the install dir: a
/// top-level file missing, resized or older than its source, or a top-level
/// directory missing. Directory contents are not walked; a restage recopies
/// them wholesale anyway. An unreadable install dir counts as stale, so the
/// caller falls back to restaging rather than vouching for a copy it could
/// not compare.
#[cfg(target_os = "windows")]
fn stage_is_stale(install_dir: &std::path::Path, stage_dir: &std::path::Path) -> bool {
    let Ok(entries) = std::fs::read_dir(install_dir) else {
        return true;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return true;
        };
        let Ok(ft) = entry.file_type() else {
            return true;
        };
        let staged = stage_dir.join(entry.file_name());
        if ft.is_dir() {
            if !staged.is_dir() {
                return true;
            }
        } else if ft.is_file() && staged_copy_stale(&entry.path(), &staged) {
            return true;
        }
    }
    false
}

#[cfg(target_os = "windows")]
const STAGED_NATIVE_HOST_EXE: &str = "redd-block.exe";

#[cfg(target_os = "windows")]
fn native_host_stage_dir() -> Option<PathBuf> {
    Some(crate::product_identity::windows_primary_local_product_dir()?.join("native-host"))
}

/// Staged copy used for native messaging (and Store uninstall cleanup).
#[cfg(target_os = "windows")]
pub fn staged_native_host_exe() -> Option<PathBuf> {
    let path = native_host_stage_dir()?.join(STAGED_NATIVE_HOST_EXE);
    path.exists().then_some(path)
}

#[cfg(target_os = "windows")]
fn copy_if_newer(src: &std::path::Path, dest: &std::path::Path) -> std::io::Result<()> {
    let needs_copy = match (src.metadata(), dest.metadata()) {
        (Ok(src_meta), Ok(dest_meta)) => {
            src_meta.len() != dest_meta.len()
                || src_meta.modified().ok() > dest_meta.modified().ok()
        }
        _ => true,
    };
    if needs_copy {
        std::fs::copy(src, dest)?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn copy_dir_recursive(src: &std::path::Path, dest: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            copy_if_newer(&entry.path(), &target)?;
        }
    }
    Ok(())
}

/// A running host's exe refuses writers but allows renames, so a copy that
/// hits the lock (os error 32) parks the old file as `<name>.<ms>.old` and
/// copies again. Returns the processes that were running the parked file.
#[cfg(target_os = "windows")]
fn copy_over_running(
    src: &std::path::Path,
    dest: &std::path::Path,
) -> std::io::Result<Vec<sysinfo::Pid>> {
    match copy_if_newer(src, dest) {
        Err(e) if e.raw_os_error() == Some(32) => {
            let holders = processes_running(dest);
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis());
            let name = dest.file_name().unwrap_or_default().to_string_lossy();
            std::fs::rename(dest, dest.with_file_name(format!("{name}.{ms}.old")))?;
            std::fs::copy(src, dest)?;
            Ok(holders)
        }
        other => other.map(|()| Vec::new()),
    }
}

#[cfg(target_os = "windows")]
fn processes_running(exe: &std::path::Path) -> Vec<sysinfo::Pid> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    let want = exe.to_string_lossy();
    sys.processes()
        .iter()
        .filter(|(_, p)| {
            p.exe()
                .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(&want))
        })
        .map(|(pid, _)| *pid)
        .collect()
}

/// Stops hosts still running a parked exe. The extension reconnects on
/// disconnect, which launches the freshly staged copy. Only processes whose
/// exe lives in the stage dir are touched, in case a PID was reused.
#[cfg(target_os = "windows")]
fn stop_parked_hosts(pids: &[sysinfo::Pid], stage_dir: &std::path::Path) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(pids),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    for pid in pids {
        if let Some(p) = sys.process(*pid) {
            if p.exe()
                .and_then(|e| e.parent())
                .is_some_and(|d| d == stage_dir)
                && p.kill()
            {
                log::info!("native-host: stopped outdated host pid={pid}");
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn sync_install_dir_to_stage(
    source_dir: &std::path::Path,
    dest_dir: &std::path::Path,
) -> std::io::Result<()> {
    std::fs::create_dir_all(dest_dir)?;
    // Parked exes from an earlier pass; ones still running stay until next time.
    for entry in std::fs::read_dir(dest_dir)?.flatten() {
        if entry.file_name().to_string_lossy().ends_with(".old") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let mut copied = 0usize;
    let mut holders = Vec::new();
    for entry in std::fs::read_dir(source_dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        let dest = dest_dir.join(entry.file_name());
        if ft.is_dir() {
            if dest.exists() {
                let _ = std::fs::remove_dir_all(&dest);
            }
            copy_dir_recursive(&entry.path(), &dest)?;
            copied += 1;
        } else if ft.is_file() {
            holders.extend(copy_over_running(&entry.path(), &dest)?);
            copied += 1;
        }
    }
    log::info!(
        "native-host: staged {copied} item(s) from {} -> {}",
        source_dir.display(),
        dest_dir.display()
    );
    stop_parked_hosts(&holders, dest_dir);
    Ok(())
}

#[cfg(target_os = "windows")]
fn ensure_staged_native_host(source_exe: &std::path::Path) -> std::io::Result<String> {
    let source_dir = source_exe
        .parent()
        .ok_or_else(|| std::io::Error::other("exe has no parent dir"))?;
    let dest_dir = native_host_stage_dir()
        .ok_or_else(|| std::io::Error::other("cannot resolve LOCALAPPDATA"))?;
    sync_install_dir_to_stage(source_dir, &dest_dir)?;
    let dest_exe = dest_dir.join(STAGED_NATIVE_HOST_EXE);
    if !dest_exe.exists() {
        return Err(std::io::Error::other(format!(
            "staged exe missing at {}",
            dest_exe.display()
        )));
    }
    dest_exe
        .to_str()
        .map(String::from)
        .ok_or_else(|| std::io::Error::other("non-utf8 staged path"))
}

#[cfg(target_os = "windows")]
fn remove_staged_native_host() {
    if let Some(dir) = native_host_stage_dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
    // Prior product-folder staging dirs from rebrands.
    for legacy in crate::product_identity::windows_legacy_local_product_dirs() {
        let _ = std::fs::remove_dir_all(legacy.join("native-host"));
    }
}

#[cfg(target_os = "windows")]
fn windows_manifest_path(browser: BrowserTarget) -> Option<PathBuf> {
    let dir = browser.manifest_dir()?;
    Some(dir.join(format!("{HOST_NAME}-{}.json", browser_slug(browser))))
}

/// `true` when the manifest file, HKCU registry entry, host binary,
/// and manifest body (path, allowed origins, etc.) are all present and
/// consistent. Chrome discovers hosts via registry only — a manifest
/// file on disk without the key yields "host not found".
#[cfg(target_os = "windows")]
pub fn native_host_is_current(browser: BrowserTarget) -> bool {
    let Ok(expected) = host_binary_path_for_manifest() else {
        return false;
    };
    if !std::path::Path::new(&expected).exists() {
        return false;
    }
    let Some(manifest_path) = windows_manifest_path(browser) else {
        return false;
    };
    if !windows_registry_points_at_manifest(browser, &manifest_path) {
        return false;
    }
    manifest_is_current_at(browser, &expected, &manifest_path)
}

#[cfg(target_os = "windows")]
fn manifest_is_current_at(
    browser: BrowserTarget,
    expected: &str,
    manifest_path: &std::path::Path,
) -> bool {
    // The caller already resolved (and, if stale, repaired) the host. Do
    // not call manifest_binary_path here: on MSIX that is an installation
    // operation which deletes and recopies resource directories on every
    // status poll, even when the native host is already current.
    let Ok(raw) = std::fs::read_to_string(manifest_path) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return false;
    };
    val == manifest_body(browser, expected)
}

#[cfg(target_os = "windows")]
fn windows_registry_points_at_manifest(
    browser: BrowserTarget,
    manifest_path: &std::path::Path,
) -> bool {
    let Some(registered) = read_hkcu_default(&registry_key_path(browser, HOST_NAME)) else {
        return false;
    };
    std::path::Path::new(&registered) == manifest_path
}

#[cfg(not(target_os = "windows"))]
pub fn native_host_is_current(_browser: BrowserTarget) -> bool {
    false
}

/// Install the native-messaging manifest for every supported browser.
///
/// Marker-gated: if our own bookkeeping file says we already wrote
/// manifests for the current binary path, skip the cross-app writes
/// entirely. Each call to `install_one` does
/// `create_dir_all` + `write` inside another app's data dir, which on
/// macOS Sonoma+ fires the "ReDD Blocker would like to access data from
/// other apps" TCC prompt — even when the write would be a no-op.
/// Doing this on every launch was the dominant source of repeated
/// prompts during build → install iteration.
///
/// The marker lives at
/// `~/Library/Application Support/com.reddblock/native-host-install.v1`
/// (our own data dir — no cross-app touch to check or write it). It
/// stores the absolute binary path we last wrote manifests for. Any
/// change to the path (.app moved, .pkg installed somewhere else,
/// `tauri dev` vs installed) invalidates the marker and triggers a
/// fresh write pass. The schema-version suffix in the filename
/// (`v1`) lets us re-run for everyone if we ever change the manifest
/// format itself: bump to `v2`.
///
/// For an explicit "reinstall manifests now" affordance (e.g. user
/// hits a Reinstall hints button in the UI), use [`install_force`].
// macOS Firefox setup is manual; native-host manifests are synced separately
// for the Chromium browsers that explicitly use extension mode.
//
// A Windows dev build must not register its own exe. Chrome keeps that
// process running, which locks the file the next build replaces and
// takes the store app's host registration. MSIX still stages a copy
// outside WindowsApps and registers that.
//
// Classroom never touches it at all. Both editions answer to the one host
// name the extension calls, so a Classroom that registered itself would take
// the ordinary Blocker's browser connection and silently stop its website
// blocking; one that unregistered would do the same. Classroom blocks through
// Automation and Accessibility only (see `blocking_method`).
fn dev_build_leaves_native_host_alone() -> bool {
    cfg!(all(target_os = "windows", debug_assertions)) || classroom_leaves_native_host_alone()
}

fn classroom_leaves_native_host_alone() -> bool {
    cfg!(feature = "classroom")
}

/// Let the Focus extension reach Classroom in this browser, under Classroom's
/// own host name, once per browser and run. Only called once a class hides
/// something: the file goes in the browser's folder, which other classes have
/// no reason to touch.
#[cfg(all(feature = "classroom", not(target_os = "ios")))]
pub(crate) fn open_class_host(browser: BrowserTarget) {
    static DONE: std::sync::Mutex<Vec<BrowserTarget>> = std::sync::Mutex::new(Vec::new());
    let Ok(mut done) = DONE.lock() else { return };
    if done.contains(&browser) {
        return;
    }
    done.push(browser);
    if let Err(error) = install_class_host(browser) {
        log::warn!("classroom: Focus cannot connect in {browser:?}: {error}");
    }
}

#[cfg(all(feature = "classroom", not(target_os = "ios")))]
fn install_class_host(browser: BrowserTarget) -> std::io::Result<()> {
    let path = class_host_path(browser)
        .ok_or_else(|| std::io::Error::other("cannot resolve manifest dir"))?;
    let binary =
        current_binary_path().ok_or_else(|| std::io::Error::other("cannot resolve current exe"))?;
    let body = class_host_body(browser, &binary);
    let current = std::fs::read(&path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok());
    if current.as_ref() != Some(&body) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, serde_json::to_vec_pretty(&body)?)?;
    }
    // Windows browsers find the file through the registry.
    #[cfg(target_os = "windows")]
    {
        let key = registry_key_path(browser, crate::classroom_focus::HOST_NAME);
        let path = path.to_string_lossy();
        if read_hkcu_default(&key).as_deref() != Some(&*path) {
            write_hkcu_default(&key, &path)?;
        }
    }
    Ok(())
}

/// Where the file goes. On Windows that is Classroom's own folder, not
/// `manifest_dir`: the ordinary Blocker keeps its own files there.
#[cfg(all(feature = "classroom", not(target_os = "ios")))]
fn class_host_path(browser: BrowserTarget) -> Option<PathBuf> {
    let name = crate::classroom_focus::HOST_NAME;
    #[cfg(target_os = "windows")]
    return Some(
        dirs::data_local_dir()?
            .join(crate::product_identity::BUNDLE_ID)
            .join("native-host")
            .join(format!("{name}-{}.json", browser_slug(browser))),
    );
    #[cfg(not(target_os = "windows"))]
    Some(browser.manifest_dir()?.join(format!("{name}.json")))
}

#[cfg(all(feature = "classroom", not(target_os = "ios")))]
fn class_host_body(browser: BrowserTarget, binary: &str) -> serde_json::Value {
    let mut body = manifest_body(browser, binary);
    body["name"] = json!(crate::classroom_focus::HOST_NAME);
    body["description"] = json!("Digital Habits: Classroom");
    body
}

#[cfg(all(test, feature = "classroom"))]
#[test]
fn classroom_never_takes_the_ordinary_blockers_host() {
    let body = class_host_body(BrowserTarget::Chrome, "/Applications/Classroom");
    assert_eq!(body["name"], "org.digitalhabits.classroom");
    assert_ne!(body["name"], HOST_NAME);
    assert_eq!(body["path"], "/Applications/Classroom");
    let origins = body["allowed_origins"].to_string();
    assert!(origins.contains(CHROMIUM_EXT_ID), "{origins}");

    let body = class_host_body(BrowserTarget::Firefox, "/Applications/Classroom");
    assert_eq!(body["name"], "org.digitalhabits.classroom");
    assert_eq!(body["allowed_extensions"], json!([FIREFOX_EXT_ID]));
}

#[cfg(all(feature = "classroom", not(target_os = "ios")))]
fn uninstall_class_hosts() {
    for browser in BrowserTarget::all() {
        if let Some(path) = class_host_path(browser) {
            let _ = std::fs::remove_file(path);
        }
        #[cfg(target_os = "windows")]
        let _ = delete_hkcu_key(&registry_key_path(
            browser,
            crate::classroom_focus::HOST_NAME,
        ));
    }
}

#[cfg(target_os = "macos")]
pub fn install() -> std::io::Result<()> {
    log::info!("native_host_install::install() skipped on macOS — Firefox setup is manual");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn install() -> std::io::Result<()> {
    if dev_build_leaves_native_host_alone() {
        log::info!("native-host install skipped: dev build");
        return Ok(());
    }
    let binary =
        current_binary_path().ok_or_else(|| std::io::Error::other("cannot resolve current exe"))?;

    log::info!("tcc-probe: native_host_install::install() entered, binary={binary}");

    if startup_install_already_done_for(&binary) {
        #[cfg(target_os = "windows")]
        {
            if let Ok(source) = std::env::current_exe() {
                if is_msix_packaged_exe_path(&source) {
                    if let Err(e) = ensure_staged_native_host(&source) {
                        log::warn!("native-host: MSIX stage refresh failed: {e}");
                    }
                }
            }
            let stale = install_targets()
                .iter()
                .any(|b| !native_host_is_current(*b));
            if stale {
                log::info!("native-host: repairing stale manifests or missing registry keys");
                let manifest_binary = manifest_binary_path()?;
                install_inner(&manifest_binary);
                mark_startup_install_done_for(&binary);
                return Ok(());
            }
        }
        log::info!(
            "tcc-probe: native_host_install::install() marker matches binary path, skipping (no cross-app touches)"
        );
        return Ok(());
    }

    let manifest_binary = manifest_binary_path()?;
    install_inner(&manifest_binary);
    mark_startup_install_done_for(&binary);
    log::info!(
        "tcc-probe: native_host_install::install() exited (wrote manifests + dropped marker)"
    );
    Ok(())
}

/// Install the native-messaging manifest for one browser. Used when the
/// user opts into extension mode on macOS Chromium.
pub fn install_native_host_for(browser: BrowserTarget) -> std::io::Result<()> {
    if dev_build_leaves_native_host_alone() {
        log::info!("native-host install for {browser:?} skipped: dev build");
        return Ok(());
    }
    let binary = manifest_binary_path()?;
    install_one(browser, &binary)
}

/// `true` when the browser's manifest is missing or differs from the
/// manifest we would write right now (binary path, allowed origins, etc).
pub fn manifest_needs_update(browser: BrowserTarget, binary: &str) -> bool {
    let Some(dir) = browser.manifest_dir() else {
        return true;
    };
    let path = dir.join(format!("{HOST_NAME}.json"));
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return true;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return true;
    };
    val != manifest_body(browser, binary)
}

/// On macOS, ensure every Chromium browser set to extension mode has an
/// up-to-date native-messaging manifest. Skips browsers already pointing
/// at the current binary so startup does not re-touch other apps' data
/// dirs (and re-trigger TCC) on every launch.
#[cfg(target_os = "macos")]
pub fn sync_extension_mode_native_hosts(
    path: &std::path::Path,
    force: bool,
) -> std::io::Result<()> {
    use crate::blocking_method::{self, Method, MAC_CHROMIUM_KEYS};

    let binary =
        current_binary_path().ok_or_else(|| std::io::Error::other("cannot resolve current exe"))?;

    for key in MAC_CHROMIUM_KEYS {
        if blocking_method::method_for_key_at_path(path, key) != Method::Extension {
            continue;
        }
        let Some(target) = blocking_method::native_host_target(key) else {
            continue;
        };
        if !force && !manifest_needs_update(target, &binary) {
            log::debug!("native-host sync: {key} manifest already current, skipping");
            continue;
        }
        log::info!("native-host sync: writing manifest for {key}");
        if let Err(e) = install_one(target, &binary) {
            log::warn!("native-host sync for {key} failed: {e}");
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn sync_extension_mode_native_hosts(
    _path: &std::path::Path,
    _force: bool,
) -> std::io::Result<()> {
    Ok(())
}

/// macOS Firefox: write the native-messaging manifest when missing or stale.
/// No-op when Firefox is not installed. Skips the write when already current
/// unless `force` is true (explicit user refresh).
#[cfg(target_os = "macos")]
pub fn sync_firefox_native_host(force: bool) -> std::io::Result<()> {
    if classroom_leaves_native_host_alone() || !crate::profile_scan::firefox_app_installed() {
        return Ok(());
    }
    let binary =
        current_binary_path().ok_or_else(|| std::io::Error::other("cannot resolve current exe"))?;
    if !force && !manifest_needs_update(BrowserTarget::Firefox, &binary) {
        log::debug!("native-host sync: firefox manifest already current, skipping");
        return Ok(());
    }
    log::info!("native-host sync: writing manifest for firefox");
    install_one(BrowserTarget::Firefox, &binary)
}

#[cfg(not(target_os = "macos"))]
pub fn sync_firefox_native_host(_force: bool) -> std::io::Result<()> {
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn firefox_native_host_is_current() -> bool {
    let Some(binary) = current_binary_path() else {
        return false;
    };
    !manifest_needs_update(BrowserTarget::Firefox, &binary)
}

#[cfg(not(target_os = "macos"))]
#[allow(clippy::needless_return)] // cfg dispatch: the return is load-bearing on the other platform
pub fn firefox_native_host_is_current() -> bool {
    #[cfg(target_os = "windows")]
    {
        return native_host_is_current(BrowserTarget::Firefox);
    }
    #[cfg(not(target_os = "windows"))]
    {
        true
    }
}

/// Remove the native-messaging manifest for one browser.
pub fn uninstall_native_host_for(browser: BrowserTarget) -> std::io::Result<()> {
    uninstall_one(browser)
}

/// Force-write the native-messaging manifest for every supported
/// browser, ignoring the marker. Use for the user-driven "Reinstall
/// hints" command — they're explicitly asking us to refresh, so the
/// TCC prompt is contextually expected. Drops the marker on success
/// so the next startup call stays silent.
#[cfg(target_os = "macos")]
pub fn install_force() -> std::io::Result<()> {
    log::info!("native_host_install::install_force() skipped on macOS — Firefox setup is manual");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn install_force() -> std::io::Result<()> {
    if dev_build_leaves_native_host_alone() {
        log::info!("native-host install skipped: dev build");
        return Ok(());
    }
    let binary =
        current_binary_path().ok_or_else(|| std::io::Error::other("cannot resolve current exe"))?;
    log::info!("tcc-probe: native_host_install::install_force() entered, binary={binary}");
    let manifest_binary = manifest_binary_path()?;
    install_inner(&manifest_binary);
    mark_startup_install_done_for(&binary);
    log::info!("tcc-probe: native_host_install::install_force() exited");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn install_inner(binary: &str) {
    for browser in install_targets() {
        log::info!("tcc-probe: native_host_install::install_one({browser:?}) start");
        if let Err(e) = install_one(browser, binary) {
            // Don't fail the whole operation for a single browser
            // (e.g. Firefox not installed). Log and continue.
            log::warn!("native-host install for {browser:?} failed: {e}");
        }
        log::info!("tcc-probe: native_host_install::install_one({browser:?}) done");
    }
}

/// Browsers that receive a native-messaging manifest on this platform.
fn install_targets() -> Vec<BrowserTarget> {
    #[cfg(target_os = "macos")]
    {
        vec![BrowserTarget::Firefox]
    }
    #[cfg(not(target_os = "macos"))]
    {
        BrowserTarget::all().to_vec()
    }
}

/// Remove the manifest for every supported browser. Safe to call even
/// if install never ran. Also clears the install marker so the next
/// `install()` call definitely re-writes (uninstall is rare and the
/// re-write cost on the next install is acceptable).
pub fn uninstall() -> std::io::Result<()> {
    // Only its own: the rest belongs to the ordinary Blocker.
    #[cfg(all(feature = "classroom", not(target_os = "ios")))]
    if classroom_leaves_native_host_alone() {
        uninstall_class_hosts();
        return Ok(());
    }
    for browser in install_targets() {
        if let Err(e) = uninstall_one(browser) {
            log::warn!("native-host uninstall for {browser:?} failed: {e}");
        }
    }
    #[cfg(target_os = "windows")]
    remove_staged_native_host();
    clear_startup_install_marker();
    Ok(())
}

// ---- Marker bookkeeping ---------------------------------------------------

/// Absolute path of the per-machine "we already wrote manifests for
/// this binary path" marker. Lives in our own app-data dir so the
/// stat/read/write to maintain it never touches another app's
/// territory. Returns `None` when `dirs::data_local_dir` can't
/// resolve (extremely rare; would imply a broken `$HOME`).
fn startup_install_marker_path() -> Option<PathBuf> {
    let base = dirs::data_local_dir()?;
    Some(base.join("com.reddblock").join("native-host-install.v1"))
}

#[derive(serde::Serialize, serde::Deserialize)]
#[cfg(not(target_os = "macos"))]
struct StartupInstallMarker {
    binary_path: String,
}

/// `true` when the marker exists AND records the same binary path
/// we're about to write for. Any mismatch — missing marker, parse
/// failure, different binary path — returns `false` so we re-run the
/// install. The asymmetric "default to re-run on any uncertainty"
/// is deliberate: the failure mode for a needless re-run is at most
/// one extra TCC prompt, but the failure mode for a wrongly-skipped
/// install is broken native messaging until the user notices.
#[cfg(not(target_os = "macos"))]
fn startup_install_already_done_for(binary: &str) -> bool {
    let Some(path) = startup_install_marker_path() else {
        return false;
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Ok(marker) = serde_json::from_str::<StartupInstallMarker>(&raw) else {
        return false;
    };
    marker.binary_path == binary
}

#[cfg(not(target_os = "macos"))]
fn mark_startup_install_done_for(binary: &str) {
    let Some(path) = startup_install_marker_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let payload = StartupInstallMarker {
        binary_path: binary.to_string(),
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    let _ = std::fs::write(&path, bytes);
}

fn clear_startup_install_marker() {
    let Some(path) = startup_install_marker_path() else {
        return;
    };
    let _ = std::fs::remove_file(&path);
}

#[cfg(not(target_os = "windows"))]
fn install_one(browser: BrowserTarget, binary: &str) -> std::io::Result<()> {
    if classroom_leaves_native_host_alone() {
        return Ok(());
    }
    let dir = browser
        .manifest_dir()
        .ok_or_else(|| std::io::Error::other("cannot resolve manifest dir"))?;
    log::info!(
        "tcc-probe: about to create_dir_all (cross-app) {} [browser={browser:?}]",
        dir.display()
    );
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{HOST_NAME}.json"));
    let body = manifest_body(browser, binary);
    log::info!(
        "tcc-probe: about to write (cross-app) {} [browser={browser:?}]",
        path.display()
    );
    std::fs::write(path, serde_json::to_vec_pretty(&body)?)?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn uninstall_one(browser: BrowserTarget) -> std::io::Result<()> {
    if classroom_leaves_native_host_alone() {
        return Ok(());
    }
    let dir = browser
        .manifest_dir()
        .ok_or_else(|| std::io::Error::other("cannot resolve manifest dir"))?;
    let path = dir.join(format!("{HOST_NAME}.json"));
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    // Remove the dir only if we created it and it's now empty.
    if let Ok(mut rd) = std::fs::read_dir(&dir) {
        if rd.next().is_none() {
            let _ = std::fs::remove_dir(&dir);
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn install_one(browser: BrowserTarget, binary: &str) -> std::io::Result<()> {
    if classroom_leaves_native_host_alone() {
        return Ok(());
    }
    // 1. Write the manifest to %LOCALAPPDATA%\Digital Habits Blocker\native-host\.
    let dir = browser
        .manifest_dir()
        .ok_or_else(|| std::io::Error::other("cannot resolve manifest dir"))?;
    std::fs::create_dir_all(&dir)?;
    let manifest_path = dir.join(format!("{HOST_NAME}-{}.json", browser_slug(browser)));
    let body = manifest_body(browser, binary);
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&body)?)?;

    // 2. Register the manifest path in HKCU.
    let registry_key = registry_key_path(browser, HOST_NAME);
    let manifest_str = manifest_path
        .to_str()
        .ok_or_else(|| std::io::Error::other("non-utf8 manifest path"))?;
    write_hkcu_default(&registry_key, manifest_str)?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn uninstall_one(browser: BrowserTarget) -> std::io::Result<()> {
    if classroom_leaves_native_host_alone() {
        return Ok(());
    }
    // Remove registry key + manifest file.
    let _ = delete_hkcu_key(&registry_key_path(browser, HOST_NAME));
    if let Some(dir) = browser.manifest_dir() {
        let manifest_path = dir.join(format!("{HOST_NAME}-{}.json", browser_slug(browser)));
        if manifest_path.exists() {
            let _ = std::fs::remove_file(&manifest_path);
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn browser_slug(browser: BrowserTarget) -> &'static str {
    match browser {
        BrowserTarget::Chrome => "chrome",
        BrowserTarget::Brave => "brave",
        BrowserTarget::Edge => "edge",
        BrowserTarget::Firefox => "firefox",
    }
}

#[cfg(target_os = "windows")]
fn registry_key_path(browser: BrowserTarget, host: &str) -> String {
    // All HKCU — no UAC. Chrome/Brave/Edge use the same schema under
    // their vendor key; Firefox uses Mozilla\NativeMessagingHosts.
    match browser {
        BrowserTarget::Chrome => {
            format!(r"Software\Google\Chrome\NativeMessagingHosts\{host}")
        }
        BrowserTarget::Brave => {
            format!(r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\{host}")
        }
        BrowserTarget::Edge => format!(r"Software\Microsoft\Edge\NativeMessagingHosts\{host}"),
        BrowserTarget::Firefox => format!(r"Software\Mozilla\NativeMessagingHosts\{host}"),
    }
}

#[cfg(target_os = "windows")]
fn read_hkcu_default(path: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
        REG_VALUE_TYPE,
    };

    unsafe {
        let mut hkey: HKEY = HKEY::default();
        let subkey = to_wide(path);
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        );
        if status != ERROR_SUCCESS {
            return None;
        }
        let mut reg_type = REG_VALUE_TYPE::default();
        let mut buf_size: u32 = 0;
        let _ = RegQueryValueExW(
            hkey,
            PCWSTR::null(),
            None,
            Some(&mut reg_type),
            None,
            Some(&mut buf_size),
        );
        if buf_size == 0 {
            let _ = RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u8; buf_size as usize];
        let status = RegQueryValueExW(
            hkey,
            PCWSTR::null(),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr()),
            Some(&mut buf_size),
        );
        let _ = RegCloseKey(hkey);
        if status != ERROR_SUCCESS || reg_type != REG_SZ {
            return None;
        }
        let wide_len = (buf_size as usize / 2).saturating_sub(1);
        let wide = std::slice::from_raw_parts(buf.as_ptr() as *const u16, wide_len);
        String::from_utf16(wide).ok()
    }
}

#[cfg(target_os = "windows")]
fn write_hkcu_default(path: &str, value: &str) -> std::io::Result<()> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    unsafe {
        let mut hkey: HKEY = HKEY::default();
        let subkey = to_wide(path);
        let status = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        );
        if status != ERROR_SUCCESS {
            return Err(std::io::Error::other(format!(
                "RegCreateKeyExW failed: {status:?}"
            )));
        }
        let data_wide = to_wide(value);
        let bytes_len = (data_wide.len() * 2) as u32;
        let data_bytes =
            std::slice::from_raw_parts(data_wide.as_ptr() as *const u8, bytes_len as usize);
        let _ = w!("");
        let status = RegSetValueExW(hkey, PCWSTR::null(), Some(0), REG_SZ, Some(data_bytes));
        let _ = RegCloseKey(hkey);
        if status != ERROR_SUCCESS {
            return Err(std::io::Error::other(format!(
                "RegSetValueExW failed: {status:?}"
            )));
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn delete_hkcu_key(path: &str) -> std::io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegDeleteKeyW, HKEY_CURRENT_USER};

    unsafe {
        let wide = to_wide(path);
        let status = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(wide.as_ptr()));
        if status != ERROR_SUCCESS {
            return Err(std::io::Error::other(format!(
                "RegDeleteKeyW failed: {status:?}"
            )));
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn to_wide(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Tauri command wrappers.
///
/// `install_native_host` is the explicit "Reinstall hints" affordance,
/// so it bypasses the startup-install marker — the user clicked a
/// button asking us to refresh, and they'll accept the TCC prompt
/// (or have already granted it) as part of that action. The startup
/// auto-install path in `lib.rs::run` uses [`install`] (marker-gated)
/// instead.
#[tauri::command]
pub fn install_native_host(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let path = crate::commands::canonical_data_path(&app)
            .ok_or_else(|| "no app data path".to_string())?;
        sync_extension_mode_native_hosts(&path, true).map_err(|e| e.to_string())?;
        sync_firefox_native_host(true).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        install_force().map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub fn ensure_firefox_native_host() -> Result<(), String> {
    sync_firefox_native_host(true).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn uninstall_native_host() -> Result<(), String> {
    uninstall().map_err(|e| e.to_string())
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn a_stage_missing_a_dll_is_stale() {
        let root = std::env::temp_dir().join(format!(
            "native-host-stage-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let install = root.join("install");
        let stage = root.join("stage");
        std::fs::create_dir_all(install.join("resources")).unwrap();
        std::fs::write(install.join(STAGED_NATIVE_HOST_EXE), b"exe").unwrap();
        std::fs::write(install.join("WebView2Loader.dll"), b"dll").unwrap();
        std::fs::write(install.join("resources").join("a.txt"), b"a").unwrap();
        sync_install_dir_to_stage(&install, &stage).unwrap();
        assert!(!stage_is_stale(&install, &stage));

        std::fs::remove_file(stage.join("WebView2Loader.dll")).unwrap();
        assert!(stage_is_stale(&install, &stage), "missing DLL");
        sync_install_dir_to_stage(&install, &stage).unwrap();
        assert!(!stage_is_stale(&install, &stage));

        std::fs::write(stage.join("WebView2Loader.dll"), b"truncated-or-other").unwrap();
        assert!(stage_is_stale(&install, &stage), "resized DLL");
        sync_install_dir_to_stage(&install, &stage).unwrap();

        std::fs::remove_dir_all(stage.join("resources")).unwrap();
        assert!(stage_is_stale(&install, &stage), "missing resource dir");

        assert!(stage_is_stale(&root.join("no-such-install"), &stage));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_running_staged_exe_is_parked_and_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::env::temp_dir().join(format!(
            "native-host-locked-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (install, stage) = (root.join("install"), root.join("stage"));
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&stage).unwrap();
        std::fs::write(install.join(STAGED_NATIVE_HOST_EXE), b"new host").unwrap();
        std::fs::write(stage.join(STAGED_NATIVE_HOST_EXE), b"old").unwrap();
        let parked = || {
            std::fs::read_dir(&stage)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".old"))
                .count()
        };

        // How Windows holds a running exe: readers and renames allowed, writers not.
        let running = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x4) // FILE_SHARE_READ | FILE_SHARE_DELETE
            .open(stage.join(STAGED_NATIVE_HOST_EXE))
            .unwrap();
        assert_eq!(
            std::fs::copy(
                install.join(STAGED_NATIVE_HOST_EXE),
                stage.join(STAGED_NATIVE_HOST_EXE)
            )
            .unwrap_err()
            .raw_os_error(),
            Some(32),
            "the lock reproduces the update failure"
        );
        sync_install_dir_to_stage(&install, &stage).unwrap();
        assert_eq!(
            std::fs::read(stage.join(STAGED_NATIVE_HOST_EXE)).unwrap(),
            b"new host"
        );
        assert!(!stage_is_stale(&install, &stage));
        assert_eq!(parked(), 1);

        drop(running);
        std::fs::write(install.join("other.dll"), b"dll").unwrap();
        sync_install_dir_to_stage(&install, &stage).unwrap();
        assert_eq!(parked(), 0, "a parked exe no longer running is removed");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn status_checks_use_the_resolved_host_without_restaging() {
        let root = std::env::temp_dir().join(format!(
            "native-host-status-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let manifest = root.join("host.json");
        // A previously resolved MSIX staging path, deliberately distinct
        // from this test runner. Checking it must not resolve/stage again.
        let expected = root.join("redd-block.exe");
        let expected = expected.to_str().unwrap();
        for browser in BrowserTarget::all() {
            let body = manifest_body(browser, expected);
            std::fs::write(&manifest, body.to_string()).unwrap();
            assert!(manifest_is_current_at(browser, expected, &manifest));
            assert!(manifest_is_current_at(browser, expected, &manifest));
            assert_eq!(
                std::fs::read_to_string(&manifest).unwrap(),
                body.to_string()
            );

            assert!(!manifest_is_current_at(browser, "C:\\wrong.exe", &manifest));
            let mut wrong_origin = body;
            let field = if matches!(browser, BrowserTarget::Firefox) {
                "allowed_extensions"
            } else {
                "allowed_origins"
            };
            wrong_origin[field] = json!([]);
            std::fs::write(&manifest, wrong_origin.to_string()).unwrap();
            assert!(!manifest_is_current_at(browser, expected, &manifest));
        }
        std::fs::write(&manifest, "invalid JSON").unwrap();
        assert!(!manifest_is_current_at(
            BrowserTarget::Chrome,
            expected,
            &manifest
        ));
        std::fs::remove_file(&manifest).unwrap();
        assert!(!manifest_is_current_at(
            BrowserTarget::Chrome,
            expected,
            &manifest
        ));
        std::fs::remove_dir(&root).unwrap();
    }
}

//! macOS in-app uninstall.
//!
//! Removes the launch-at-login entry, scrubs per-browser
//! native-messaging manifests, moves the .app bundle to the user's
//! Trash, and exits. User data in
//! `~/Library/Application Support/com.reddblock/` and
//! `~/Library/Preferences/com.reddblock.plist` is preserved so a future
//! reinstall picks the user's blocklists / schedules / settings back
//! up.
//!
//! Why an in-app command (and only on macOS):
//!   - macOS .pkg installers are install-only by design — they don't
//!     ship a sibling uninstaller, and the menu-bar accessory model +
//!     applicationShouldTerminate interceptor mean a user can't quit
//!     the app or drag-trash the bundle while it's running. So uninstall
//!     has to be self-driven from inside the app.
//!   - Windows uninstall lives in `windows/hooks.nsh`'s
//!     NSIS_HOOK_PREUNINSTALL macro, driven by the OS-provided
//!     uninstaller (Settings → Apps → Uninstall). No in-app command is
//!     needed there.
//!
//! Confirm the bundle reached the Trash before changing saved data,
//! browser registrations or launch-at-login. A failed move leaves the
//! app running so the user can fix permissions and retry.

#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};

#[cfg(target_os = "macos")]
use crate::native_host_install;

#[cfg(target_os = "macos")]
const PKG_BUNDLE: &str = "/Applications/Digital Habits Blocker.app";
#[cfg(target_os = "macos")]
const PKG_LAUNCH_AGENT: &str = "/Library/LaunchAgents/org.digitalhabits.blocker.plist";

#[cfg(target_os = "macos")]
pub(crate) fn uses_pkg_launch_agent() -> bool {
    app_bundle_path().is_some_and(|bundle| uses_pkg_launch_agent_for(&bundle, PKG_LAUNCH_AGENT))
}

#[cfg(target_os = "macos")]
fn uses_pkg_launch_agent_for(bundle: &str, agent: impl AsRef<std::path::Path>) -> bool {
    use std::os::unix::fs::MetadataExt;

    bundle == PKG_BUNDLE
        && std::fs::symlink_metadata(agent).is_ok_and(|metadata| {
            metadata.is_file() && metadata.uid() == 0 && metadata.mode() & 0o022 == 0
        })
}

/// Move the app to the Trash, then clean up and exit.
#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn uninstall_self_macos(
    app: tauri::AppHandle,
    delete_user_data: Option<bool>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        // Finder can prompt for permission. Keep the UI responsive and only
        // allow one uninstall attempt to change the installation at a time.
        static UNINSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = UNINSTALL
            .try_lock()
            .map_err(|_| "uninstall is already running".to_string())?;
        let bundle =
            app_bundle_path().ok_or_else(|| "could not resolve app bundle path".to_string())?;
        let trash = if uses_pkg_launch_agent_for(&bundle, PKG_LAUNCH_AGENT) {
            trash_pkg_installation
        } else {
            move_bundle_to_trash
        };
        finish_after_trash(&bundle, trash, || {
            finish_uninstall(&app, &bundle, delete_user_data.unwrap_or(false));
        })
    })
    .await
    .map_err(|e| format!("uninstall worker failed: {e}"))?
}

#[cfg(target_os = "macos")]
fn trash_pkg_installation(bundle: &str) -> Result<(), String> {
    const APPLESCRIPT: &str = include_str!("uninstall/package.applescript");
    const CLEANUP: &str = include_str!("uninstall/package-cleanup.sh");

    const STOP_APPS: &str = include_str!("../../../scripts/macos-pkg/scripts/stop-apps.sh");
    let cleanup = CLEANUP.replace("__STOP_INSTALLED_APPS__", STOP_APPS);

    // The scripts are embedded in the binary. osascript receives the caller's
    // numeric UID separately so the privileged cleanup can leave our GUI alive.
    debug_assert_eq!(bundle, PKG_BUNDLE);
    let uid = unsafe { libc::getuid() }.to_string();
    let script = APPLESCRIPT.replace(
        "__PACKAGE_CLEANUP__",
        &cleanup.replace('\\', "\\\\").replace('"', "\\\""),
    );
    let output = Command::new("/usr/bin/osascript")
        .env_clear()
        .args(["-e", &script, &uid])
        .output()
        .map_err(|e| format!("could not run package uninstall: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    // The first line names the directory the bundle was moved through.
    let details = String::from_utf8_lossy(&output.stdout);
    for warning in details
        .lines()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
    {
        log::warn!("package uninstall: {warning}");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn finish_after_trash(
    bundle: &str,
    move_to_trash: impl FnOnce(&str) -> Result<(), String>,
    finish: impl FnOnce(),
) -> Result<(), String> {
    move_to_trash(bundle)?;
    match std::fs::symlink_metadata(bundle) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            log::info!("uninstall_self_macos: bundle moved to Trash: {bundle}");
            finish();
            Ok(())
        }
        Err(e) => Err(format!("could not verify that the app moved to Trash: {e}")),
        Ok(_) => Err("the app bundle is still at its original path".to_string()),
    }
}

#[cfg(target_os = "macos")]
fn move_bundle_to_trash(bundle: &str) -> Result<(), String> {
    try_trash_via_nsfilemanager(bundle).or_else(|error| {
        log::warn!("uninstall_self_macos: native Trash move failed ({error}); trying Finder");
        let output = Command::new("/usr/bin/osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "set bundleToTrash to POSIX file (item 1 of argv) as alias",
                "-e",
                r#"tell application "Finder" to delete bundleToTrash"#,
                "-e",
                "end run",
                bundle,
            ])
            .output()
            .map_err(|e| format!("could not ask Finder to move the app to Trash: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let finder_error = String::from_utf8_lossy(&output.stderr);
            Err(format!(
                "could not move the app to Trash: {error}\nFinder: {}",
                finder_error.trim()
            ))
        }
    })
}

#[cfg(target_os = "macos")]
fn finish_uninstall(app: &tauri::AppHandle, bundle: &str, delete_user_data: bool) {
    use tauri_plugin_autostart::ManagerExt;

    if delete_user_data {
        super::data::wipe_user_data(app);
    }

    // Remove per-browser native-messaging manifests + their
    //    enclosing NativeMessagingHosts directories if empty. Same
    //    cleanup the Windows NSIS preuninstall hook runs via
    //    `redd-block.exe --uninstall`.
    if let Err(e) = native_host_install::uninstall() {
        log::warn!("uninstall_self_macos: native-host uninstall failed: {e}");
    }

    // Remove the External-Extensions hints we dropped at install
    //    time so a clean uninstall doesn't leave hooks pointing at a
    //    non-existent app. The extension itself stays installed in
    //    each browser — we only own the auto-install hint.
    if let Err(e) = crate::extension_install::uninstall() {
        log::warn!("uninstall_self_macos: extension-install uninstall failed: {e}");
    }

    // Spawn a detached killer for any native-messaging host children
    //    that browsers spawned from this bundle. These are siblings of
    //    ours (parented to Chrome / Firefox / Edge / Brave), so quitting
    //    the main app doesn't take them down — they linger in Activity
    //    Monitor until the browser closes the stdio pipe. The killer
    //    waits ~1 s for our own PID to exit first, so it's structurally
    //    impossible for it to land on us; matches by full bundle path
    //    so a parallel `cargo run` dev build at `target/debug/redd-block`
    //    is left alone.
    if let Err(e) = spawn_native_host_killer(bundle) {
        log::warn!("uninstall_self_macos: native-host killer spawn failed: {e}");
    }

    if let Err(e) = app.autolaunch().disable() {
        log::warn!("uninstall_self_macos: autostart.disable failed: {e}");
    }
    // The LaunchAgent sweep can terminate this process if launchd started it.
    // Give the IPC reply a chance to land before the sweep and exit.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(200));
        scrub_all_autostart_plists();
        log::info!("uninstall_self_macos: exiting now");
        std::process::exit(0);
    });
}

/// Spawn a detached `bash` that waits for the GUI process to exit, then
/// `pkill`s any remaining redd-block processes spawned from this bundle.
/// These are browser-parented native-messaging host children (same
/// binary, invoked by Chrome/Firefox/Edge/Brave via stdio); the main
/// app's `std::process::exit` doesn't reach them.
///
/// Why deferred + path-matched:
///   - Deferred so the kill runs only after our own PID is gone, which
///     makes accidental self-kill impossible.
///   - Path-matched (the bundle's MacOS dir, not just the `redd-block`
///     basename) so a developer running `cargo run` from
///     `target/debug/redd-block` isn't taken out alongside an installed
///     copy. After NSFileManager moves the bundle to `~/.Trash/`, the
///     child processes' argv still reflects their launched path
///     (containing `ReDD Blocker.app/Contents/MacOS/redd-block`), so
///     matching on that substring catches them whether the bundle has
///     been trashed yet or not.
#[cfg(target_os = "macos")]
fn spawn_native_host_killer(bundle: &str) -> std::io::Result<()> {
    // Pull just the bundle name (e.g. "ReDD Blocker.app") so the match
    // works both pre- and post-trash. We don't want to pin to
    // /Applications/ — users sometimes install elsewhere.
    let bundle_name = std::path::Path::new(bundle)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Digital Habits Blocker.app");
    let match_pattern = format!("{bundle_name}/Contents/MacOS/redd-block");

    let log_path = uninstall_log_path();
    let log_q = log_path.replace('\'', r"'\''");
    let pat_q = match_pattern.replace('\'', r"'\''");

    let script = format!(
        r#"exec >>'{log_q}' 2>&1
echo ""
echo "[$(date '+%Y-%m-%d %H:%M:%S')] native-host killer starting; pattern='{pat_q}'"
sleep 1
PIDS=$(/usr/bin/pgrep -f '{pat_q}' || true)
if [ -z "$PIDS" ]; then
    echo "  no matching processes"
    exit 0
fi
echo "  matched pids: $PIDS"
/bin/kill $PIDS 2>>'{log_q}' || true
sleep 1
STRAGGLERS=$(/usr/bin/pgrep -f '{pat_q}' || true)
if [ -n "$STRAGGLERS" ]; then
    echo "  still alive after TERM: $STRAGGLERS; sending KILL"
    /bin/kill -KILL $STRAGGLERS 2>>'{log_q}' || true
fi
echo "  done"
exit 0
"#,
    );

    Command::new("/bin/bash")
        .arg("-c")
        .arg(&script)
        .arg("redd-block-host-killer")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

/// Move the bundle to `~/.Trash/` using `NSFileManager.trashItemAtURL:`,
/// the same API Finder uses internally. No subprocess, no AppleScript,
/// no Automation TCC prompt. Returns the underlying `NSError`'s
/// `localizedDescription` on failure so it can be logged for
/// diagnostics.
#[cfg(target_os = "macos")]
fn try_trash_via_nsfilemanager(bundle: &str) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};

    let manager = NSFileManager::defaultManager();
    let path_ns = NSString::from_str(bundle);
    // `isDirectory: true` because a `.app` bundle is a directory; the
    // flag lets NSURL skip a stat() to figure that out.
    let url = NSURL::fileURLWithPath_isDirectory(&path_ns, true);

    match manager.trashItemAtURL_resultingItemURL_error(&url, None) {
        Ok(()) => Ok(()),
        Err(err) => Err(err.localizedDescription().to_string()),
    }
}

/// Resolve the path to the running app bundle (e.g.
/// "/Applications/ReDD Blocker.app"). Walks up from the executable
/// location until we find the `.app` parent. Returns `None` if the
/// binary isn't inside an `.app` (e.g. a debug build run via
/// `cargo run`), in which case the caller should bail rather than
/// rm-rf'ing some random path.
#[cfg(target_os = "macos")]
fn app_bundle_path() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let mut p = exe.as_path();
    while let Some(parent) = p.parent() {
        if parent.extension().map(|e| e == "app").unwrap_or(false) {
            return parent.to_str().map(String::from);
        }
        p = parent;
    }
    None
}

/// Remove stale user LaunchAgents from Fristed / ReDD Block / older
/// ReDD Blocker builds. Idempotent — silently ignores missing files
/// or dirs. We don't trust any one filename pattern because
/// `tauri-plugin-autostart`'s plist naming has shifted between
/// versions (e.g. `Fristed.plist` vs `redd-block.plist`).
///
/// Legacy plists only — safe to call at startup. The uninstall path
/// uses [`scrub_all_autostart_plists`], which also removes the current
/// bundle's plist.
#[cfg(target_os = "macos")]
// Called from the release-only autostart bootstrap in lib.rs, so it reads as
// dead in a debug build.
#[allow(dead_code)]
pub(crate) fn scrub_stale_autostart_plists(pkg_managed: bool) {
    // The old plugin's jobs use RunAtLoad, so unlinking their files is enough
    // for the next login. On a package upgrade, bootout could kill the GUI
    // that is currently migrating its own login item.
    scrub_autostart_plists(false, !pkg_managed);
}

/// Uninstall-only: also removes the CURRENT bundle's LaunchAgent.
/// Never call at startup — see `should_scrub_autostart_plist`.
#[cfg(target_os = "macos")]
pub(crate) fn scrub_all_autostart_plists() {
    scrub_autostart_plists(true, true);
}

#[cfg(target_os = "macos")]
fn scrub_autostart_plists(include_current: bool, bootout: bool) {
    use std::fs;
    use std::io::Read;

    let Some(home) = dirs::home_dir() else {
        return;
    };
    let dir = home.join("Library/LaunchAgents");
    let Ok(rd) = fs::read_dir(&dir) else {
        return;
    };
    let uid = unsafe { libc::getuid() };
    let domain = format!("gui/{uid}");

    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("plist") {
            continue;
        }
        let Some(filename) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let mut content = String::new();
        if let Ok(mut f) = fs::File::open(&path) {
            let _ = f.read_to_string(&mut content);
        }
        if !should_scrub_autostart_plist(filename, &content, include_current) {
            continue;
        }
        log::info!(
            "scrub_autostart_plists(include_current={include_current}, bootout={bootout}): remove {}",
            path.display()
        );
        if bootout {
            let _ = Command::new("/bin/launchctl")
                .args(["bootout", &domain, &path.to_string_lossy()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = fs::remove_file(&path);
    }
}

#[cfg(target_os = "macos")]
fn should_scrub_autostart_plist(filename: &str, content: &str, include_current: bool) -> bool {
    let lower = filename.to_ascii_lowercase();
    if lower.contains("reddblock") || lower.contains("redd-block") {
        return true;
    }
    // Fristed-era autostart used the product name verbatim as the
    // LaunchAgent filename/label — avoid a broad *fristed* substring
    // match that could catch unrelated plists.
    if lower == "fristed.plist" {
        return true;
    }
    if content.contains("/Applications/Fristed.app")
        || content.contains("/Applications/ReDD Block.app")
        || content.contains("/Applications/ReDD Blocker.app")
    {
        return true;
    }
    // The CURRENT bundle's plist may only be scrubbed on uninstall
    // (include_current). The startup self-heal must never match it:
    // when the app was launched at login *by* that plist, `launchctl
    // bootout` on it terminates the running job — i.e. the app kills
    // itself mid-startup and launch-at-login silently stops working.
    include_current
        && content.contains(&format!(
            "/Applications/{}.app",
            crate::product_identity::PRODUCT_DIR_NAME
        ))
}

/// Resolve the path of `~/Library/Logs/com.reddblock/uninstall.log`,
/// creating the parent dir if needed. Falls back to
/// `/tmp/redd-block-uninstall.log` if the home dir is somehow
/// unavailable. Lives under the user's home rather than inside the
/// .app so it survives the bundle move and shows up in the
/// Diagnostics zip alongside the other logs.
#[cfg(target_os = "macos")]
fn uninstall_log_path() -> String {
    if let Some(home) = dirs::home_dir() {
        let dir = home.join("Library/Logs/com.reddblock");
        let _ = std::fs::create_dir_all(&dir);
        return dir.join("uninstall.log").to_string_lossy().into_owned();
    }
    "/tmp/redd-block-uninstall.log".to_string()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn failed_trash_move_preserves_installation() {
        let error = finish_after_trash(
            "/unused",
            |_| Err("Finder refused the move".into()),
            || panic!("failed uninstall must leave the installation intact"),
        )
        .unwrap_err();
        assert_eq!(error, "Finder refused the move");
    }

    #[test]
    fn apparent_success_does_not_allow_cleanup_while_the_path_exists() {
        let existing_path = std::env::current_exe().unwrap();
        let error = finish_after_trash(
            existing_path.to_str().unwrap(),
            |_| Ok(()),
            || panic!("unverified uninstall must leave the installation intact"),
        )
        .unwrap_err();
        assert_eq!(error, "the app bundle is still at its original path");
    }
}

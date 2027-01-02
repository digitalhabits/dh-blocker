// In-process app watcher.
//
// Replaces the helper-daemon's privileged watcher. Runs as the user
// and works without elevation, AppleScript, or Accessibility/Automation
// TCC. Polling sysinfo is dumber than NSWorkspace notifications but
// reliable — the previous AppleScript-based observer was unable to
// deliver activate-notifications because AppleScript's `delay` doesn't
// pump the Cocoa run loop.
//
// A blocked app is put away but keeps running, so unsaved work survives and a
// wrong match costs little.
//
// macOS hides it at once, in the same sweep as allow mode (`sweep_allowlist`),
// and shows it again when no space blocks it any more (`restore.rs`). A
// full-screen app cannot be hidden and is covered instead (`allow_shield.rs`).
// Failure direction: an app that ignores the hide without being full screen
// stays usable, and is asked again on every sweep. An app that lives in the
// menu bar cannot be hidden either: that one is asked to quit, once, and never
// forced.
//
// Windows can still end up closing an app that will not minimize, so there an
// app that is running when a block starts gets a warning first (per PID):
//
//   1. **AwaitingUserAck.** First sighting raises the always-on-top
//      "Let's go!" warning (`app-blocking://warning-show`) and waits: it is
//      the user's chance to save unsaved work.
//   2. **PreQuit.** When the user clicks Let's go (`lets_go_acknowledge`),
//      they get 30 seconds to save.
//   3. **Enforcement** (`windows_block.rs`), at once for an app opened while
//      the block already runs: minimize and check IsIconic. Only a window
//      still accessible after that is closed: politely first
//      (`taskkill /PID`), then by force.
//
// PIDs that disappear at any phase just dissolve out of the state machine;
// the warning hides cleanly.
//
// `is_protected` keeps us from ever hiding or closing ReDD Blocker, the OS
// loginwindow, Finder, etc.

#[cfg(target_os = "windows")]
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

#[cfg(any(target_os = "macos", target_os = "windows", test))]
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

#[cfg(any(target_os = "windows", test))]
mod minimize_attempts;
#[cfg(target_os = "windows")]
mod windows_block;
#[cfg(target_os = "windows")]
mod windows_names;

pub type BlockedApps = Arc<RwLock<HashSet<String>>>;

#[cfg(target_os = "macos")]
use crate::window_inventory::user_facing_window_pids;

/// Steady-state poll cadence while a schedule is active but no blocked
/// app is currently being tracked — the common idle case. We only need
/// to notice a newly-launched blocked app within a couple of seconds,
/// so polling slower here roughly halves background CPU/battery cost
/// versus the old fixed 1s sweep.
const POLL_INTERVAL: Duration = Duration::from_millis(2000);
/// Faster cadence while at least one PID is mid-countdown (PreQuit /
/// PostQuit) so the warning overlay and grace timers stay responsive. See
/// `has_active_entries` for tracked apps that do not need it.
const POLL_INTERVAL_ACTIVE: Duration = Duration::from_millis(1000);
/// Fast follow-up cadence during the brief burst after an event wake, so a
/// newly launched app whose window maps slightly after launch is caught right
/// away instead of waiting for the safety net. Also the steady allow-mode
/// cadence when no events are available at all (hook or observer install
/// failed).
const POLL_INTERVAL_ALLOWLIST_FAST: Duration = Duration::from_millis(350);
/// Number of fast follow-up sweeps after an event wake while allow mode is
/// active (~1.4 s total before returning to the safety net).
const ALLOWLIST_BURST_TICKS: u8 = 4;
/// Safety-net cadence when NSWorkspace launch/activation events are
/// driving wakeups (macOS). Events cover the normal cases — a blocked
/// app launching, a non-allowed app coming frontmost — within
/// milliseconds; this slow sweep only catches what AppKit can't see
/// (raw binaries exec'd outside LaunchServices). Never used while a
/// countdown is in flight.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const EVENTED_SAFETY_NET: Duration = Duration::from_secs(15);
/// Safety-net cadence when WinEvents are driving wakeups (Windows). The
/// hooks report foreground changes and restores, which is how a user reaches
/// an app allow mode should minimise. They do not report a process starting
/// or a window shown behind the foreground one, so the net stays at the
/// ordinary idle cadence instead of macOS's 15 s: a blocked app is still
/// noticed as quickly as before, and a window the hooks missed stays up for
/// two seconds at most.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const WINDOW_EVENTS_SAFETY_NET: Duration = POLL_INTERVAL;

/// Wake handle shared with `workspace_events` (macOS), `window_events`
/// (Windows) and `set_policy`: flag + condvar so a wake that lands mid-sweep
/// is never lost.
type WakePair = (Mutex<bool>, Condvar);

/// The idle cadence to fall back on while OS events are waking the sweep
/// loop: NSWorkspace notifications on macOS, WinEvent hooks on Windows.
/// `None` when no events are installed (or their install failed) — callers
/// then keep the polling cadences.
fn evented_safety_net() -> Option<Duration> {
    #[cfg(target_os = "macos")]
    {
        crate::workspace_events::events_active().then_some(EVENTED_SAFETY_NET)
    }
    #[cfg(target_os = "windows")]
    {
        crate::window_events::events_active().then_some(WINDOW_EVENTS_SAFETY_NET)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

/// Raise the wake flag and notify — from `set_policy`, `stop`, and OS
/// events (macOS launch/activation/screen wake; Windows foreground/restore).
fn notify_wake(wake: &WakePair) {
    let (flag, cvar) = wake;
    if let Ok(mut raised) = flag.lock() {
        *raised = true;
    }
    cvar.notify_all();
}

/// Sleep until `timeout` elapses or the wake flag is raised, consuming
/// the flag. Returns `true` when woken by a signal (policy change, app
/// launch/activation, screen wake) and `false` on timeout. Spurious sweeps
/// are harmless — sweeps are idempotent.
fn wait_for_wake(wake: &WakePair, timeout: Duration) -> bool {
    let (flag, cvar) = wake;
    let Ok(mut raised) = flag.lock() else {
        std::thread::sleep(timeout);
        return false;
    };
    let deadline = Instant::now() + timeout;
    let mut woken = false;
    while !*raised {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        match cvar.wait_timeout(raised, deadline - now) {
            Ok((guard, wait_result)) => {
                raised = guard;
                if wait_result.timed_out() {
                    break;
                }
            }
            Err(_) => return false,
        }
    }
    if *raised {
        woken = true;
        *raised = false;
    }
    woken
}

/// Whether any tracked app still needs the active cadence.
///
/// A blocked Windows app that is minimised or only in the tray stays tracked
/// for as long as it runs, with nothing left to time. Restoring it or bringing
/// it to the foreground wakes the watcher, so it can wait for the safety net.
/// Failure direction: a window that reappears without either event stays up
/// for `WINDOW_EVENTS_SAFETY_NET` at most. Without the hooks nothing would
/// report a restore, so those apps keep the active cadence.
fn has_active_entries(entries: &HashMap<sysinfo::Pid, PidEntry>, events_active: bool) -> bool {
    entries
        .values()
        .any(|entry| !(events_active && entry.phase.is_waiting_for_window()))
}

/// Choose the next sleep interval for the watcher loop.
/// Pure function so cadence transitions can be asserted without sleeping.
fn next_poll_interval(
    has_active_entries: bool,
    allowlist_active: bool,
    allowlist_burst_remaining: u8,
    evented_safety_net: Option<Duration>,
) -> Duration {
    if has_active_entries {
        POLL_INTERVAL_ACTIVE
    } else if allowlist_active && allowlist_burst_remaining > 0 {
        POLL_INTERVAL_ALLOWLIST_FAST
    } else if let Some(safety_net) = evented_safety_net {
        safety_net
    } else if allowlist_active {
        POLL_INTERVAL_ALLOWLIST_FAST
    } else {
        POLL_INTERVAL
    }
}

/// After the user clicks "Let's go!", how long they get to save before the
/// watcher minimises the app.
#[cfg(any(target_os = "windows", test))]
const PREQUIT_DURATION: Duration = Duration::from_secs(30);
/// After asking a Windows app that will not minimise to close, how long to
/// wait before forcing it. Long enough to clear a "save?" prompt, short
/// enough that the user can't stall forever.
#[cfg(any(target_os = "windows", test))]
const POSTQUIT_GRACE: Duration = Duration::from_secs(10);

/// Set by the `lets_go_acknowledge` Tauri command. The next sweep
/// observes the flag (atomically swapping it back to false) and
/// transitions every PID currently in `AwaitingUserAck` to `PreQuit`.
static USER_ACK_PENDING: AtomicBool = AtomicBool::new(false);

/// PIDs currently waiting on the Let's go overlay (`AwaitingUserAck`).
/// Kept separately from the watcher thread's private `entries` map so the
/// frontend can replay any `warning-show` events it missed — Tauri events
/// are fire-and-forget, and on cold start the watcher often emits before
/// JS has called `listen`.
static PENDING_WARNING_ACKS: OnceLock<Mutex<HashMap<u32, PendingAck>>> = OnceLock::new();

/// What a replayed `warning-show` needs to carry, minus the pid it is keyed by.
struct PendingAck {
    name: String,
    process: String,
    origin: WarningOrigin,
}

fn pending_warning_acks_map() -> &'static Mutex<HashMap<u32, PendingAck>> {
    PENDING_WARNING_ACKS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn user_acknowledge_warning() {
    USER_ACK_PENDING.store(true, Ordering::SeqCst);
    // Acked PIDs leave the overlay path (PreQuit); drop them from the
    // replay set so a late `list_pending_blocking_warnings` does not
    // re-raise Let's go after the user already clicked through.
    if let Ok(mut map) = pending_warning_acks_map().lock() {
        map.clear();
    }
}

/// Snapshot of PIDs still awaiting Let's go — used to seed the frontend
/// after listeners attach (see `list_pending_blocking_warnings`).
pub fn pending_warning_acks() -> Vec<PendingBlockingWarning> {
    match pending_warning_acks_map().lock() {
        Ok(map) => map
            .iter()
            .map(|(&pid, ack)| PendingBlockingWarning {
                pid,
                name: ack.name.clone(),
                process: ack.process.clone(),
                origin: ack.origin,
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(target_os = "windows")]
fn remember_pending_warning_ack(pid: u32, name: &str, process: &str, origin: WarningOrigin) {
    if let Ok(mut map) = pending_warning_acks_map().lock() {
        map.insert(
            pid,
            PendingAck {
                name: name.to_string(),
                process: process.to_string(),
                origin,
            },
        );
    }
}

fn forget_pending_warning_ack(pid: u32) {
    if let Ok(mut map) = pending_warning_acks_map().lock() {
        map.remove(&pid);
    }
}

const PROTECTED: &[&str] = &[
    "Digital Habits Blocker",
    "Digital Habits: Blocker",
    "ReDD Blocker",
    "Fristed",
    "ReDD Block",
    "redd-block",
    "ReddBlock",
    "System Events",
    "Finder",
    "loginwindow",
    "WindowServer",
    "explorer.exe",
    "dwm.exe",
    "winlogon.exe",
    "svchost.exe",
    // Hosts the window of every Store-style app (Settings, Calculator,
    // Photos…). A window's PID resolves to this, never to the app itself, so
    // killing it closes all of them at once — allowed apps included. The
    // failure this picks: allow mode does not close Store-style apps at all
    // until the real app behind the frame is resolved.
    "ApplicationFrameHost.exe",
    "Taskmgr",
    "Task Manager",
];

/// Apps allow mode leaves alone even though they are not on the allowed
/// list. Interrupting installation or disk operations can leave the machine
/// broken, and closing assistive tools can leave the user unable to use it.
///
/// Deliberately NOT part of `PROTECTED`: that list also stops a name being
/// blocked at all, and someone may have good reason to block one of these in
/// blocklist mode. It is also deliberately short — every entry is a hole in
/// an allow-only block, so an app belongs here only to avoid serious harm
/// to the system or its usability. System Settings stays blockable because
/// it is where Automation can be switched off.
///
/// Matched like a user's own app label — by process name, and on macOS also
/// by bundle path, because `NSRunningApplication` reports the *localised*
/// name ("Installer" is "Installationsprogram" in Danish).
const ALLOW_MODE_NEVER_CLOSE: &[&str] = &[
    // macOS
    "Installer",
    "Disk Utility",
    "Migration Assistant",
    // Windows
    "msiexec",
    "wusa",
];

fn is_allow_mode_exempt(proc_name: &str, proc_exe: Option<&std::path::Path>) -> bool {
    #[cfg(target_os = "macos")]
    if proc_exe.is_some_and(is_macos_upgrade_or_partition_utility) {
        return true;
    }
    #[cfg(target_os = "windows")]
    if is_windows_upgrade_install_or_accessibility_tool(proc_name, proc_exe) {
        return true;
    }
    ALLOW_MODE_NEVER_CLOSE
        .iter()
        .any(|label| app_is_let_through(label, proc_name, proc_exe))
        && !only_borrows_a_protected_name(proc_name, proc_exe)
}

#[cfg(target_os = "macos")]
fn is_macos_upgrade_or_partition_utility(executable: &Path) -> bool {
    let Some(path) = executable.to_str() else {
        return false;
    };
    let path = path.to_ascii_lowercase();
    let Some((bundle, binary)) = path.rsplit_once("/contents/macos/") else {
        return false;
    };
    match binary {
        "boot camp assistant" => matches!(
            bundle,
            "/system/applications/utilities/boot camp assistant.app"
                | "/applications/utilities/boot camp assistant.app"
        ),
        "install in progress" => bundle == "/system/library/coreservices/install in progress.app",
        "installer progress" => bundle == "/system/library/coreservices/installer progress.app",
        // Apple supports moving the downloaded installer, including to a
        // bootable volume. Match its bundle and entry point together.
        "installassistant" => bundle.rsplit('/').next().is_some_and(|name| {
            name.strip_prefix("install macos ")
                .and_then(|version| version.strip_suffix(".app"))
                .is_some_and(|version| !version.is_empty())
        }),
        _ => false,
    }
}

#[cfg(target_os = "windows")]
fn is_windows_upgrade_install_or_accessibility_tool(
    proc_name: &str,
    executable: Option<&Path>,
) -> bool {
    let filename = executable
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or(proc_name)
        .to_ascii_lowercase();
    let stem = strip_exe_suffix(&filename);
    let update_assistant = matches!(
        stem,
        "windows10upgraderapp" | "windows11installationassistant"
    ) || stem
        .strip_prefix("windows10upgrade")
        .is_some_and(|build| build.len() <= 5 && build.bytes().all(|byte| byte.is_ascii_digit()));
    let renamed = || executable.is_some_and(windows_names::is_renamed);
    // We do not know what every version of the assistants calls itself, and
    // putting one away is worse than letting another Microsoft app through.
    if (update_assistant
        && (!renamed() || executable.is_some_and(windows_names::is_from_microsoft)))
        || (is_blocker_windows_setup_filename(&filename) && !renamed())
    {
        return true;
    }

    let parent = executable.and_then(Path::parent);
    match stem {
        "narrator" | "magnify" | "osk" => {
            // When the path cannot be queried, favour keeping the in-box
            // assistive tool running. A known path must be one of Windows' own.
            executable.map_or(true, windows_names::is_in_windows_folder)
        }
        "setup" | "setuphost" | "setupprep" | "setupplatform" => {
            windows_system_root().is_some_and(|root| {
                root.parent().is_some_and(|drive| {
                    windows_parent_is(parent, &drive.join(r"$WINDOWS.~BT\Sources"))
                })
            })
        }
        // The Tauri NSIS bundle writes uninstall.exe beside our executable.
        "uninstall" => std::env::current_exe().is_ok_and(|own_exe| {
            own_exe
                .parent()
                .is_some_and(|own_dir| windows_parent_is(parent, own_dir))
        }),
        _ if stem == "un" || matches!(stem.as_bytes(), [b'a'..=b'z', b'u', b'_']) => {
            parent.is_some_and(|folder| is_nsis_uninstaller_copy(stem, folder))
        }
        _ => false,
    }
}

#[cfg(target_os = "windows")]
fn windows_system_root() -> Option<std::path::PathBuf> {
    std::env::var_os("SystemRoot").map(std::path::PathBuf::from)
}

#[cfg(target_os = "windows")]
fn is_nsis_uninstaller_copy(stem: &str, folder: &Path) -> bool {
    let Some(name) = folder.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    // NSIS launches a temporary copy of the uninstaller. Older versions
    // used ~nsu.tmp/Au_.exe, Bu_.exe, etc. Newer ones use ~nsu<hex>.tmp/Un.exe.
    let name = name.to_ascii_lowercase();
    let valid_folder = if stem == "un" {
        name.strip_prefix("~nsu")
            .and_then(|rest| rest.strip_suffix(".tmp"))
            .is_some_and(|serial| {
                (1..=4).contains(&serial.len())
                    && serial.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    } else {
        name == "~nsu.tmp"
    };
    valid_folder
        && (windows_parent_is(folder.parent(), &std::env::temp_dir())
            || windows_system_root()
                .is_some_and(|root| windows_parent_is(folder.parent(), &root.join("Temp"))))
}

#[cfg(target_os = "windows")]
fn windows_parent_is(parent: Option<&Path>, expected: &Path) -> bool {
    // In-process and process-table APIs may spell the same drive path with
    // or without the Win32 extended-length prefix.
    fn without_prefix(path: &str) -> &str {
        path.strip_prefix(r"\\?\")
            .unwrap_or(path)
            .trim_end_matches(['\\', '/'])
    }
    match (parent.and_then(Path::to_str), expected.to_str()) {
        (Some(parent), Some(expected)) => {
            without_prefix(parent).eq_ignore_ascii_case(without_prefix(expected))
        }
        _ => false,
    }
}

#[cfg(target_os = "windows")]
fn is_blocker_windows_setup_filename(filename: &str) -> bool {
    // Current and legacy release filenames used by the in-app updater and
    // release workflow. Do not exempt generic "*-setup.exe" applications.
    let Some((product, version_and_arch)) = filename.split_once('_') else {
        return false;
    };
    let Some((version, target)) = version_and_arch.split_once('_') else {
        return false;
    };
    matches!(
        product,
        "digital-habits-blocker" | "digital habits blocker" | "redd-blocker"
    ) && matches!(target, "x64-setup.exe" | "arm64-setup.exe")
        && version.split('.').count() == 3
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn is_protected(name: &str) -> bool {
    is_protected_app_name(name)
}

fn is_self_pid(pid: sysinfo::Pid) -> bool {
    std::process::id() == pid.as_u32()
}

fn is_protected_process(name: &str, exe: Option<&std::path::Path>, pid: sysinfo::Pid) -> bool {
    is_self_pid(pid) || (is_protected(name) && !only_borrows_a_protected_name(name, exe))
}

/// Whether the program in `exe` was given a protected name by renaming it.
///
/// Failure direction: where a program runs from cannot always be read, least
/// of all for Windows' own. Those stay protected.
#[cfg(target_os = "windows")]
fn only_borrows_a_protected_name(name: &str, exe: Option<&Path>) -> bool {
    const PARTS_OF_WINDOWS: &[&str] = &[
        "explorer",
        "dwm",
        "winlogon",
        "svchost",
        "ApplicationFrameHost",
        "Taskmgr",
        "msiexec",
        "wusa",
    ];
    let Some(exe) = exe else {
        return false;
    };
    let stem = strip_exe_suffix(name);
    if PARTS_OF_WINDOWS
        .iter()
        .any(|part| stem.eq_ignore_ascii_case(part))
    {
        !windows_names::is_in_windows_folder(exe)
    } else {
        windows_names::is_renamed(exe)
    }
}

#[cfg(not(target_os = "windows"))]
fn only_borrows_a_protected_name(_name: &str, _exe: Option<&std::path::Path>) -> bool {
    false
}

/// `name` without a trailing `.exe`, whatever its case — Windows reports
/// `NOTEPAD.EXE` as readily as `notepad.exe`.
fn strip_exe_suffix(name: &str) -> &str {
    let split = name.len().saturating_sub(4);
    match name.get(split..) {
        Some(tail) if tail.eq_ignore_ascii_case(".exe") => &name[..split],
        _ => name,
    }
}

/// Invisible direction/format marks a platform can carry in a process name —
/// macOS reports WhatsApp as "\u{200E}WhatsApp". Left in, the name never
/// equals the label the user picked. Mirrors the frontend strip in
/// `blocklist-utils.js`.
const INVISIBLE_MARKS: &[char] = &[
    '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}',
    '\u{2067}', '\u{2068}', '\u{2069}', '\u{FEFF}',
];

fn strip_invisible_marks(name: &str) -> std::borrow::Cow<'_, str> {
    if name.contains(INVISIBLE_MARKS) {
        std::borrow::Cow::Owned(name.replace(INVISIBLE_MARKS, ""))
    } else {
        std::borrow::Cow::Borrowed(name)
    }
}

/// Whether an app label must never be killed by the watcher. The suffix is
/// dropped from both sides, so a listed `explorer.exe` covers a bare
/// `explorer` and a listed `Taskmgr` covers `Taskmgr.exe`.
pub fn is_protected_app_name(name: &str) -> bool {
    let name = strip_invisible_marks(name);
    let stem = strip_exe_suffix(&name);
    PROTECTED
        .iter()
        .any(|p| stem.eq_ignore_ascii_case(strip_exe_suffix(p)))
}

fn exe_file_name_matches_label(label: &str, proc_exe: Option<&std::path::Path>) -> bool {
    proc_exe
        .and_then(std::path::Path::file_name)
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|file_name| {
            let file_name = strip_invisible_marks(file_name);
            label.eq_ignore_ascii_case(&file_name)
                || label.eq_ignore_ascii_case(strip_exe_suffix(&file_name))
        })
}

/// Match a running process against a user-facing app label.
/// On macOS the label may be either the `.app` bundle name (e.g.
/// "Android Studio") or its `CFBundleExecutable` (e.g. "studio",
/// "sublime_text") while allow-mode checks pass `NSRunningApplication`'s
/// localized display name — match against the executable basename and the
/// `/<label>.app/` bundle segment as well as `proc_name`.
pub(crate) fn process_matches_app_label(
    label: &str,
    proc_name: &str,
    proc_exe: Option<&std::path::Path>,
) -> bool {
    let label = strip_invisible_marks(label);
    let proc_name = strip_invisible_marks(proc_name);
    let stem = strip_exe_suffix(&proc_name);
    // One expression: with the macOS branch compiled out, an early `return true`
    // followed by `false` trips clippy::needless_bool on Windows.
    label.eq_ignore_ascii_case(&proc_name)
        || label.eq_ignore_ascii_case(stem)
        // The general Outlook label covers both Windows clients. Exact
        // executable rules still select only the requested client.
        || (cfg!(target_os = "windows")
            && label.eq_ignore_ascii_case("Microsoft Outlook")
            && (stem.eq_ignore_ascii_case("olk") || stem.eq_ignore_ascii_case("outlook")))
        || exe_file_name_matches_label(&label, proc_exe)
        || (cfg!(target_os = "macos")
            && proc_exe.is_some_and(|exe| {
                let exe_lower = exe.to_string_lossy().to_ascii_lowercase();
                let needle = format!("/{}.app", label.to_ascii_lowercase());
                exe_lower.contains(&format!("{needle}/")) || exe_lower.ends_with(&needle)
            }))
}

fn process_matches_blocked(
    blocked: &str,
    proc_name: &str,
    proc_exe: Option<&std::path::Path>,
) -> bool {
    process_matches_app_label(blocked, proc_name, proc_exe)
}

/// The blocked app that this process is, by its file name or, on Windows, by
/// what it calls itself.
fn find_blocked<'a>(
    blocked: &'a [String],
    proc_name: &str,
    proc_exe: Option<&std::path::Path>,
) -> Option<&'a String> {
    blocked
        .iter()
        .find(|label| process_matches_blocked(label, proc_name, proc_exe))
        .or_else(|| find_by_own_name(blocked, proc_exe))
}

/// The one of `labels` that the app calls itself, whatever its file is called.
#[cfg(target_os = "windows")]
fn find_by_own_name<'a>(labels: &'a [String], exe: Option<&Path>) -> Option<&'a String> {
    if labels.is_empty() {
        return None;
    }
    let own_name = windows_names::own_name(exe?)?;
    labels
        .iter()
        .find(|label| process_matches_app_label(label, &own_name, None))
}

#[cfg(not(target_os = "windows"))]
fn find_by_own_name<'a>(
    _labels: &'a [String],
    _exe: Option<&std::path::Path>,
) -> Option<&'a String> {
    None
}

fn process_is_allowed(
    allowed: &[String],
    proc_name: &str,
    proc_exe: Option<&std::path::Path>,
) -> bool {
    allowed
        .iter()
        .any(|label| app_is_let_through(label, proc_name, proc_exe))
        || find_by_own_name(allowed, proc_exe).is_some()
        || is_a_picked_app(allowed, proc_exe)
}

/// Whether the app calls itself what an allowed app did when it was picked.
#[cfg(target_os = "windows")]
fn is_a_picked_app(allowed: &[String], exe: Option<&Path>) -> bool {
    exe.and_then(windows_names::own_name).is_some_and(|own| {
        allowed.iter().any(|label| {
            windows_names::saved_name(label).is_some_and(|saved| saved.eq_ignore_ascii_case(&own))
        })
    })
}

#[cfg(not(target_os = "windows"))]
fn is_a_picked_app(_allowed: &[String], _exe: Option<&std::path::Path>) -> bool {
    false
}

/// `process_matches_app_label`, for letting an app through. Renaming an app to
/// an allowed one must not open it (#365).
fn app_is_let_through(label: &str, proc_name: &str, proc_exe: Option<&std::path::Path>) -> bool {
    process_matches_app_label(label, proc_name, proc_exe)
        && !proc_exe.is_some_and(|exe| only_the_file_name_matches(label, exe))
}

/// Whether `label` is what the `.app` around `exe` is called in Finder, but not
/// what the app calls itself in its Info.plist. Text added after its own name
/// is fine, as in "PyCharm 2026.1" or "Notes copy".
///
/// Failure direction: an app whose own names cannot be read is let through, so
/// an allowed app is never hidden over a file we could not open.
#[cfg(target_os = "macos")]
fn only_the_file_name_matches(label: &str, exe: &std::path::Path) -> bool {
    let label = strip_invisible_marks(label);
    if exe_file_name_matches_label(&label, Some(exe)) {
        return false;
    }
    let Some(bundle) = exe.ancestors().find(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
            && path
                .file_stem()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|stem| strip_invisible_marks(stem).eq_ignore_ascii_case(&label))
    }) else {
        return false;
    };
    own_app_names(bundle).is_some_and(|names| !is_own_app_name(&label, &names))
}

/// The name to save for the program in `exe`: its file name, or what it calls
/// itself when that is something else, since allow mode does not trust a file
/// name then.
#[cfg(target_os = "windows")]
pub(crate) fn name_to_save(exe: &Path) -> Option<String> {
    if windows_names::is_renamed(exe) {
        return windows_names::own_name(exe);
    }
    Some(exe.file_stem()?.to_string_lossy().into_owned())
}

/// What the app in `exe` calls itself, to save with a picked app.
#[cfg(target_os = "windows")]
pub(crate) fn own_name_to_save(exe: &Path) -> Option<String> {
    windows_names::name_inside(exe)
}

/// Replace what the allowed apps are known to call themselves.
#[cfg(target_os = "windows")]
pub(crate) fn set_saved_own_names(names: Vec<(String, String)>) {
    windows_names::set_saved_names(names);
}

/// Whether the file name is all that `exe` has in common with the allowed app
/// `label`. That app may be known to have a name inside; then a file without
/// one is not it.
#[cfg(target_os = "windows")]
fn only_the_file_name_matches(label: &str, exe: &std::path::Path) -> bool {
    windows_names::is_renamed(exe)
        || (windows_names::saved_name(label).is_some() && windows_names::says_nothing(exe))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn only_the_file_name_matches(_label: &str, _exe: &std::path::Path) -> bool {
    false
}

/// What the `.app` at `bundle` calls itself, which renaming it in Finder does
/// not change. `None` when that cannot be read.
#[cfg(target_os = "macos")]
pub(crate) fn own_app_names(bundle: &std::path::Path) -> Option<Vec<String>> {
    let info = plist::Value::from_file(bundle.join("Contents/Info.plist")).ok()?;
    let info = info.as_dictionary()?;
    let names: Vec<String> = ["CFBundleExecutable", "CFBundleName", "CFBundleDisplayName"]
        .iter()
        .filter_map(|key| info.get(key)?.as_string())
        .map(|name| strip_invisible_marks(name).into_owned())
        .filter(|name| !name.is_empty())
        .collect();
    (!names.is_empty()).then_some(names)
}

#[cfg(target_os = "macos")]
pub(crate) fn is_own_app_name(label: &str, own_names: &[String]) -> bool {
    own_names.iter().any(|name| {
        label
            .get(..name.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(name))
            && !label[name.len()..].starts_with(char::is_alphanumeric)
    })
}

/// Whether an executable, or an `.app` itself, lies inside a second `.app`.
#[cfg(target_os = "macos")]
fn is_inside_another_app(exe: &std::path::Path) -> bool {
    let bundles = exe.iter().filter(|part| {
        std::path::Path::new(part)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    });
    bundles.count() > 1
}

/// What the hide sweep acts on. Allow mode hides everything outside its list;
/// `hidden` names apps to hide on their own.
#[derive(Clone, Copy)]
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
struct HideRule<'a> {
    allow_on: bool,
    allowed: &'a [String],
    hidden: &'a [String],
}

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
impl<'a> HideRule<'a> {
    fn new(allowlist_on: bool, allowed: &'a [String], hidden: &'a [String]) -> Self {
        Self {
            allow_on: allowlist_on && !allowed.is_empty(),
            allowed,
            hidden,
        }
    }

    fn active(&self) -> bool {
        self.allow_on || !self.hidden.is_empty()
    }

    /// True when the app is hidden because it is named, not because allow
    /// mode leaves it out.
    fn names(&self, proc_name: &str, proc_exe: Option<&std::path::Path>) -> bool {
        find_blocked(self.hidden, proc_name, proc_exe).is_some()
    }

    /// Like `names`, for an app without a Dock icon, which is asked to quit
    /// rather than hidden. A helper inside a blocked app's bundle matches that
    /// app by its path, but it is part of the app and goes out of sight with
    /// it. Quitting it would break an app that is only meant to be hidden, so
    /// it counts only when the block names the helper itself.
    #[cfg(target_os = "macos")]
    fn names_menu_bar_app(&self, proc_name: &str, proc_exe: Option<&std::path::Path>) -> bool {
        self.names(
            proc_name,
            proc_exe.filter(|exe| !is_inside_another_app(exe)),
        )
    }

    /// A named app is hidden even where allow mode would let it through.
    fn hides(&self, proc_name: &str, proc_exe: Option<&std::path::Path>) -> bool {
        self.names(proc_name, proc_exe)
            || (self.allow_on
                && !process_is_allowed(self.allowed, proc_name, proc_exe)
                && !is_allow_mode_exempt(proc_name, proc_exe))
    }
}

// ---- Public handle --------------------------------------------------------

/// Names that should get the AwaitingUserAck warning on their NEXT
/// first-sighting. Populated by `set_apps` with the (new − old) diff —
/// i.e. apps that just got added to the blocked set because a block
/// started. Drained by the next sweep so the warning eligibility is
/// strictly one-shot: mid-block app launches (apps that were already
/// in the blocked set when the user opened them) skip the warning and
/// go straight to silent Cmd-Q + grace + SIGKILL.
type PendingWarningApps = Arc<Mutex<HashSet<String>>>;
type AllowedApps = Arc<RwLock<HashSet<String>>>;

/// Public handle returned from `start`. Use `set_policy` to update the
/// effective blocked/allowed sets; drop-or-call-`stop` to tear down.
pub struct Handle {
    apps: BlockedApps,
    allowed_apps: AllowedApps,
    allowlist_active: Arc<AtomicBool>,
    pending_warning_apps: PendingWarningApps,
    stop: Arc<AtomicBool>,
    wake: Arc<WakePair>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Handle {
    /// Update blocklist-mode blocked apps and allowlist-mode allowed apps.
    pub fn set_policy(
        &self,
        blocked: Vec<String>,
        newly_added_blocked: Vec<String>,
        allowed: Vec<String>,
        allowlist_active: bool,
    ) {
        // Track whether anything actually changed. The disk-sync loop
        // calls this every 2 s with an unchanged policy in steady state;
        // only real transitions may wake the sweep thread (and produce a
        // log line), otherwise the evented safety-net cadence would
        // degrade right back into 2 s polling.
        let mut changed = false;

        let new_blocked: HashSet<String> =
            blocked.into_iter().filter(|n| !is_protected(n)).collect();
        let new_allowed: HashSet<String> =
            allowed.into_iter().filter(|n| !is_protected(n)).collect();

        if let Ok(mut w) = self.apps.write() {
            if *w != new_blocked {
                changed = true;
                *w = new_blocked;
            }
        }
        if let Ok(mut w) = self.allowed_apps.write() {
            if *w != new_allowed {
                changed = true;
                *w = new_allowed;
            }
        }
        let was_active = self
            .allowlist_active
            .swap(allowlist_active, Ordering::SeqCst);
        if was_active != allowlist_active {
            changed = true;
        }
        // Only Windows can force an app to close, so only there does a block
        // that starts warn first.
        if cfg!(target_os = "windows") && !newly_added_blocked.is_empty() {
            if let Ok(mut p) = self.pending_warning_apps.lock() {
                for n in newly_added_blocked {
                    if !is_protected(&n) {
                        changed = true;
                        p.insert(n);
                    }
                }
            }
        }

        if changed {
            log::info!(
                "app_watcher::set_policy: policy changed (allowlist_active={allowlist_active}); waking sweep"
            );
            notify_wake(&self.wake);
        }
    }

    /// Backward-compatible wrapper for blocklist-only updates.
    pub fn set_apps(&self, names: Vec<String>, newly_added: Vec<String>) {
        self.set_policy(names, newly_added, vec![], false);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the sweep thread so the join doesn't block for a full
        // safety-net interval.
        notify_wake(&self.wake);
        if let Ok(mut slot) = self.join.lock() {
            if let Some(j) = slot.take() {
                let _ = j.join();
            }
        }
    }

    /// Snapshot of the currently effective blocked-app set, sorted
    /// alphabetically. Used by the diagnostics surface so the user
    /// can sanity-check what the watcher is actually enforcing right
    /// now.
    pub fn current_apps(&self) -> Vec<String> {
        match self.apps.read() {
            Ok(h) => {
                let mut v: Vec<String> = h.iter().cloned().collect();
                v.sort();
                v
            }
            Err(_) => Vec::new(),
        }
    }

    /// Snapshot of the currently effective allowlist-mode allowed-app set,
    /// sorted alphabetically. Used by diagnostics.
    pub fn current_allowed_apps(&self) -> Vec<String> {
        match self.allowed_apps.read() {
            Ok(h) => {
                let mut v: Vec<String> = h.iter().cloned().collect();
                v.sort();
                v
            }
            Err(_) => Vec::new(),
        }
    }

    /// Whether allowlist-mode app enforcement is active (non-empty allowed set).
    pub fn is_allowlist_active(&self) -> bool {
        self.allowlist_active.load(Ordering::SeqCst)
    }
}

/// Start the watcher. One polling thread per Handle.
///
/// `app` is `Option` so the standalone `examples/test_watcher`
/// exerciser — which has no Tauri context — can still spin up the
/// watcher. In production the `set_blocked_apps` command always
/// passes `Some(app_handle)`, which the worker uses to emit warning
/// events to the frontend. With `app == None`, the watcher still
/// runs the full state machine but events are dropped on the floor
/// (no frontend to render them anyway).
pub fn start(app: Option<AppHandle>) -> Handle {
    let apps: BlockedApps = Arc::new(RwLock::new(HashSet::new()));
    let allowed_apps: AllowedApps = Arc::new(RwLock::new(HashSet::new()));
    let allowlist_active = Arc::new(AtomicBool::new(false));
    let pending_warning_apps: PendingWarningApps = Arc::new(Mutex::new(HashSet::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let wake: Arc<WakePair> = Arc::new((Mutex::new(false), Condvar::new()));
    // App launches / activations / screen wakes trip the same condvar
    // the sweep loop sleeps on, so the evented safety-net cadence stays
    // as responsive as the old 1-2 s polling.
    #[cfg(target_os = "macos")]
    crate::workspace_events::add_waker(wake.clone());
    // Foreground changes and restores do the same on Windows.
    #[cfg(target_os = "windows")]
    crate::window_events::add_waker(&wake);
    let apps_for_thread = apps.clone();
    let allowed_for_thread = allowed_apps.clone();
    let allowlist_active_for_thread = allowlist_active.clone();
    let pending_for_thread = pending_warning_apps.clone();
    let stop_for_thread = stop.clone();
    let wake_for_thread = wake.clone();
    let join = std::thread::spawn(move || {
        run(
            app,
            apps_for_thread,
            allowed_for_thread,
            allowlist_active_for_thread,
            pending_for_thread,
            stop_for_thread,
            wake_for_thread,
        )
    });
    Handle {
        apps,
        allowed_apps,
        allowlist_active,
        pending_warning_apps,
        stop,
        wake,
        join: Mutex::new(Some(join)),
    }
}

// ---- Event payloads -------------------------------------------------------

/// Which mode raised a warning. The card speaks for the spaces of that mode:
/// without it the frontend had to guess from app names, and an allow-mode
/// space — which lists what it keeps, not what it closes — matched every
/// warning it did not list, including other spaces' blocklist warnings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WarningOrigin {
    Blocklist,
    Allowlist,
}

/// Emitted once when a PID transitions into the warning phase.
/// Also returned by [`pending_warning_acks`] for frontend replay.
#[derive(Clone, Debug, Serialize)]
pub struct PendingBlockingWarning {
    pub pid: u32,
    pub name: String,
    /// Executable behind the warning, for the frontend's installed-app
    /// lookup. `name` is the platform's own label, and on Windows that is the
    /// window title — which names the open document or mail folder rather
    /// than the app, and changes as the user moves around inside it.
    pub process: String,
    pub origin: WarningOrigin,
}

/// Emitted once when a PID transitions into the warning phase.
#[cfg(target_os = "windows")]
#[derive(Clone, Debug, Serialize)]
struct WarningShow {
    pid: u32,
    name: String,
    process: String,
    origin: WarningOrigin,
}

/// Emitted when a PID leaves the warning phase, regardless of cause.
/// `reason` lets the UI distinguish "the user saved + quit" (stop
/// showing the warning silently) from "we force-killed" (show a
/// post-mortem toast so they know their work is gone).
#[derive(Clone, Debug, Serialize)]
struct WarningHide {
    pid: u32,
    name: String,
    reason: HideReason,
}

#[derive(Clone, Debug, Serialize, Copy)]
#[serde(rename_all = "snake_case")]
enum HideReason {
    /// App exited cleanly (user saved or discarded, OR user clicked
    /// the explicit "Force-quit" button) before the countdown
    /// elapsed. Watcher discovered the PID is gone.
    Resolved,
}

/// How many blocked apps are currently in the warning phase —
/// drives `set_blocking_warning_attention` ref-counting.
static BLOCKING_WARNING_LAYERS: AtomicU32 = AtomicU32::new(0);

pub(crate) fn blocking_warning_begin(app: Option<&AppHandle>) {
    let prev = BLOCKING_WARNING_LAYERS.fetch_add(1, Ordering::SeqCst);
    if prev == 0 {
        #[cfg(target_os = "macos")]
        {
            // Dock + app menu appear when the countdown is visible, but we avoid
            // `NSApplication activateIgnoringOtherApps` so the blocked app can
            // remain the key app while the warning floats on top.
            crate::set_macos_activation_policy(true);
        }
        if let Some(a) = app {
            crate::commands::set_blocking_warning_attention(a, true);
            crate::commands::enter_blocking_warning_compact_window(a);
        }
    }
}

// Keep the saturating update compatible with the declared Rust MSRV without
// relying on the deprecated fetch_update name or its newer replacement.
fn decrement_warning_layers(layers: &AtomicU32) -> u32 {
    let mut previous = layers.load(Ordering::SeqCst);
    loop {
        match layers.compare_exchange_weak(
            previous,
            previous.saturating_sub(1),
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(value) => return value,
            Err(current) => previous = current,
        }
    }
}

pub(crate) fn blocking_warning_end(app: Option<&AppHandle>) {
    // Saturating decrement so a force-dismiss (which zeroes the refcount,
    // see `force_dismiss_warning_overlay`) doesn't underflow when the
    // still-tracked PIDs eventually exit and hit this path.
    let prev = decrement_warning_layers(&BLOCKING_WARNING_LAYERS);
    if prev == 1 {
        if let Some(a) = app {
            crate::commands::leave_blocking_warning_compact_window(a);
            crate::commands::set_blocking_warning_attention(a, false);
        }
    }
}

/// Force the panel-mode window back to its normal size + level *now*,
/// regardless of how many PIDs are still in flight. Called when the
/// user clicks "Let's go!" — the warning UI is dismissed even though
/// the watcher continues running its 30s + 10s timers in the background.
/// The refcount is reset to 0 so a NEW first-sighting (e.g. a fresh
/// blocked app launched during the wrap-up window) properly re-enters
/// panel mode from a clean slate.
pub(crate) fn force_dismiss_warning_overlay(app: Option<&AppHandle>) {
    BLOCKING_WARNING_LAYERS.store(0, Ordering::SeqCst);
    if let Some(a) = app {
        crate::commands::leave_blocking_warning_compact_window(a);
        crate::commands::set_blocking_warning_attention(a, false);
    }
}

/// True while the native watcher considers a blocking warning shell active.
pub fn blocking_warning_shell_active() -> bool {
    BLOCKING_WARNING_LAYERS.load(Ordering::SeqCst) > 0
}

#[cfg(target_os = "windows")]
fn emit_warning_show(
    app: Option<&AppHandle>,
    pid: u32,
    name: &str,
    process: &str,
    origin: WarningOrigin,
    _total_secs: u64,
) {
    remember_pending_warning_ack(pid, name, process, origin);
    blocking_warning_begin(app);
    if let Some(a) = app {
        crate::commands::show_blocking_warning_shell_without_stealing_focus(a);
    }
    if let Some(app) = app {
        let _ = app.emit(
            "app-blocking://warning-show",
            WarningShow {
                pid,
                name: name.to_string(),
                process: process.to_string(),
                origin,
            },
        );
    }
}

fn emit_warning_hide(app: Option<&AppHandle>, pid: u32, name: &str, reason: HideReason) {
    forget_pending_warning_ack(pid);
    if let Some(app) = app {
        let _ = app.emit(
            "app-blocking://warning-hide",
            WarningHide {
                pid,
                name: name.to_string(),
                reason,
            },
        );
    }
    blocking_warning_end(app);
}

// ---- Per-PID state machine ------------------------------------------------

#[cfg_attr(target_os = "macos", allow(dead_code))]
#[derive(Debug)]
enum PidPhase {
    /// First sighting. Warning overlay is up; we're waiting for the
    /// user to click "Let's go!". Nothing done to the app yet.
    AwaitingUserAck,
    /// User acknowledged. Start enforcement at `quit_at`.
    PreQuit { quit_at: Instant },
    #[cfg(target_os = "windows")]
    Windows(windows_block::Enforcement),
}

impl PidPhase {
    /// Tracked, but with no usable window and no deadline: only a window
    /// appearing can move it on. macOS has no such phase.
    fn is_waiting_for_window(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            matches!(self, Self::Windows(enforcement) if enforcement.is_idle())
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryOrigin {
    Blocklist,
    Allowlist,
}

/// Re-evaluate tracked apps against the effective policy, rather than the
/// focus space that originally enrolled them. Explicit blocks win over
/// allowed apps; otherwise ending allow mode or allowing the app cancels
/// its pending quit. This also preserves enforcement from overlapping spaces.
#[cfg(any(target_os = "windows", test))]
fn current_entry_origin(
    blocked: &[String],
    allowed: &[String],
    allowlist_on: bool,
    proc_name: &str,
    proc_exe: Option<&std::path::Path>,
) -> Option<EntryOrigin> {
    if find_blocked(blocked, proc_name, proc_exe).is_some() {
        Some(EntryOrigin::Blocklist)
    } else if allowlist_on
        && !allowed.is_empty()
        && !process_is_allowed(allowed, proc_name, proc_exe)
        && !is_allow_mode_exempt(proc_name, proc_exe)
    {
        Some(EntryOrigin::Allowlist)
    } else {
        None
    }
}

#[cfg(any(target_os = "windows", test))]
impl From<EntryOrigin> for WarningOrigin {
    fn from(origin: EntryOrigin) -> Self {
        match origin {
            EntryOrigin::Blocklist => WarningOrigin::Blocklist,
            EntryOrigin::Allowlist => WarningOrigin::Allowlist,
        }
    }
}

/// Whether a tracked PID keeps its start warning or countdown under the
/// current policy. Only explicit blocks have one: if a blocklist ends while
/// allow mode stays active, the countdown is cancelled and allow mode hides
/// the app at once.
#[cfg(any(target_os = "windows", test))]
fn should_keep_countdown(
    blocked: &[String],
    allowed: &[String],
    allowlist_on: bool,
    proc_name: &str,
    proc_exe: Option<&std::path::Path>,
) -> bool {
    current_entry_origin(blocked, allowed, allowlist_on, proc_name, proc_exe)
        == Some(EntryOrigin::Blocklist)
}

/// One tick of the per-PID countdown, decided purely from the
/// current phase and the clock.
///
/// The side effects (minimizing, warning teardown) stay with `sweep`,
/// keeping the timings assertable without a live
/// process.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PidStep {
    /// Stay in the current phase; nothing to do this tick.
    Hold,
    /// PreQuit elapsed — minimize.
    Enforce,
}

#[cfg(any(target_os = "windows", test))]
fn next_pid_step(phase: &PidPhase, now: Instant) -> PidStep {
    match phase {
        // Sit tight until the user clicks Let's go. (Or until the PID
        // disappears — handled by the dropped-pids cleanup in `sweep`.)
        PidPhase::AwaitingUserAck => PidStep::Hold,
        #[cfg(target_os = "windows")]
        PidPhase::Windows(_) => PidStep::Hold, // windows_block owns the remaining deadlines
        PidPhase::PreQuit { quit_at } => {
            if now < *quit_at {
                // Still inside the user's wrap-up window.
                PidStep::Hold
            } else {
                PidStep::Enforce
            }
        }
    }
}

#[derive(Debug)]
struct PidEntry {
    /// The user-list name we matched against this process — emitted
    /// to the UI so the warning shows "Microsoft Word" instead of
    /// the kernel binary name. Stays stable across the entry's
    /// lifetime; the effective policy is checked before advancing it.
    matched_name: String,
    phase: PidPhase,
    /// `true` iff this PID's lifecycle started with a `warning-show`
    /// (block-start path). Mid-block sightings go straight to PostQuit
    /// without raising a warning, and they must NOT emit
    /// `warning-hide` later — the refcount inside `blocking_warning_*`
    /// would underflow / falsely tear down panel mode while a
    /// concurrent block-start warning is still up.
    warning_raised: bool,
}

// ---- Run loop -------------------------------------------------------------

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[allow(clippy::too_many_arguments)] // one sweep call site; splitting the
                                     // signature would only move the argument list somewhere else
fn run(
    app: Option<AppHandle>,
    apps: BlockedApps,
    allowed_apps: AllowedApps,
    allowlist_active: Arc<AtomicBool>,
    pending_warning_apps: PendingWarningApps,
    stop: Arc<AtomicBool>,
    wake: Arc<WakePair>,
) {
    let mut entries: HashMap<sysinfo::Pid, PidEntry> = HashMap::new();
    let mut sys = sysinfo::System::new();
    let mut allowlist_burst_remaining: u8 = 0;
    while !stop.load(Ordering::SeqCst) {
        sweep(
            app.as_ref(),
            &apps,
            &allowed_apps,
            &allowlist_active,
            &pending_warning_apps,
            &mut entries,
            &mut sys,
        );
        // Poll fast while a countdown is in flight, while an allowlist
        // block-start sweep is pending, or briefly after a workspace event wake
        // while allow mode is active (so apps whose window maps slightly after
        // launch are hidden right away instead of sitting open for 15 s).
        //
        // Idle cadence: with OS events active, app activations and policy
        // changes wake the condvar directly, so once the short burst finishes
        // the timed sweep drops back to the platform's safety net. Without
        // events (install failure) allow mode polls fast enough to bounce
        // Alt-Tab promptly.
        let hide_on = || {
            allowlist_active.load(Ordering::SeqCst)
                || (cfg!(target_os = "macos") && apps.read().is_ok_and(|names| !names.is_empty()))
        };
        let hiding = hide_on();
        // Also wake on restores of explicitly blocked windows.
        #[cfg(target_os = "windows")]
        crate::window_events::set_listening(hiding || !entries.is_empty());
        // Likewise a Space change only matters to the full-screen cover.
        #[cfg(target_os = "macos")]
        crate::workspace_events::set_space_wakes(hiding);
        let evented = evented_safety_net();
        // A cover follows app and Space changes through events; checking every
        // second besides covers the rest, such as an app leaving full screen.
        #[cfg(target_os = "macos")]
        let covering = crate::allow_shield::is_shield_active();
        #[cfg(not(target_os = "macos"))]
        let covering = false;
        let interval = next_poll_interval(
            covering || has_active_entries(&entries, evented.is_some()),
            hiding,
            allowlist_burst_remaining,
            evented,
        );
        if hiding && allowlist_burst_remaining > 0 {
            allowlist_burst_remaining -= 1;
        }
        #[cfg(target_os = "windows")]
        let interval = entries
            .values()
            .filter_map(|entry| match &entry.phase {
                PidPhase::Windows(enforcement) => enforcement.deadline(),
                PidPhase::PreQuit { quit_at } => Some(*quit_at),
                _ => None,
            })
            .min()
            .map_or(interval, |at| {
                interval.min(at.saturating_duration_since(Instant::now()))
            });
        let woken = wait_for_wake(&wake, interval);
        if woken && hide_on() {
            allowlist_burst_remaining = ALLOWLIST_BURST_TICKS;
        } else if !hide_on() {
            allowlist_burst_remaining = 0;
        }
    }
    // On stop: clear any in-flight warnings and the cover so the UI doesn't
    // keep showing a stale modal after the watcher's gone. Mid-block PIDs
    // (warning_raised=false) never emitted a show, so they don't
    // emit a hide either — keeps the panel-mode refcount balanced.
    #[cfg(target_os = "macos")]
    crate::allow_shield::clear(app.as_ref());
    #[cfg(target_os = "macos")]
    crate::workspace_events::set_space_wakes(false);
    restore::restore_all();
    for (pid, entry) in entries.drain() {
        if entry.warning_raised {
            emit_warning_hide(
                app.as_ref(),
                pid.as_u32(),
                &entry.matched_name,
                HideReason::Resolved,
            );
        }
    }
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn run(
    _app: Option<AppHandle>,
    _apps: BlockedApps,
    _allowed_apps: AllowedApps,
    _allowlist_active: Arc<AtomicBool>,
    _pending_warning_apps: PendingWarningApps,
    _stop: Arc<AtomicBool>,
    _wake: Arc<WakePair>,
) {
    // Linux has no in-process watcher; blocking apps would need a
    // distro-specific approach (e.g. cgroup freezer) — out of scope.
}

/// macOS puts every blocked app out of sight, block mode's and allow mode's
/// alike. Menu-bar apps can receive a normal quit request, never a signal.
#[cfg(target_os = "macos")]
fn sweep(
    app: Option<&AppHandle>,
    apps: &BlockedApps,
    allowed_apps: &AllowedApps,
    allowlist_active: &AtomicBool,
    _pending_warning_apps: &PendingWarningApps,
    _entries: &mut HashMap<sysinfo::Pid, PidEntry>,
    sys: &mut sysinfo::System,
) {
    let names = |list: &RwLock<HashSet<String>>| -> Option<Vec<String>> {
        Some(list.read().ok()?.iter().cloned().collect())
    };
    let (Some(blocked), Some(allowed)) = (names(apps), names(allowed_apps)) else {
        return;
    };
    let rule = HideRule::new(allowlist_active.load(Ordering::SeqCst), &allowed, &blocked);
    if rule.active() {
        let window_pids = current_user_facing_window_pids();
        sweep_allowlist(app, rule, &HashSet::new(), sys, Some(&window_pids));
        // Bring back what one space hid and no remaining space does.
        restore::restore_released(rule);
    } else {
        // Nothing is hiding apps any more (ended, paused or stopped): bring
        // back what was put out of sight.
        crate::allow_shield::clear(app);
        restore::restore_all();
    }
}

#[cfg(target_os = "windows")]
fn sweep(
    app: Option<&AppHandle>,
    apps: &BlockedApps,
    allowed_apps: &AllowedApps,
    allowlist_active: &AtomicBool,
    pending_warning_apps: &PendingWarningApps,
    entries: &mut HashMap<sysinfo::Pid, PidEntry>,
    sys: &mut sysinfo::System,
) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, UpdateKind};

    let blocked: Vec<String> = match apps.read() {
        Ok(g) => g.iter().cloned().collect(),
        Err(_) => return,
    };
    let allowed: Vec<String> = match allowed_apps.read() {
        Ok(g) => g.iter().cloned().collect(),
        Err(_) => return,
    };
    let allowlist_on = allowlist_active.load(Ordering::SeqCst);

    // One-shot snapshot — the names in here are eligible for the
    // AwaitingUserAck warning on this sweep's first-sighting. Drained
    // so subsequent sweeps see an empty set and route mid-block app
    // launches straight to the silent Cmd-Q path.
    let pending_warn: HashSet<String> = match pending_warning_apps.lock() {
        Ok(mut p) => p.drain().collect(),
        Err(_) => HashSet::new(),
    };
    if blocked.is_empty() && !allowlist_on {
        restore::restore_all();
        if !entries.is_empty() {
            for (pid, entry) in entries.drain() {
                if entry.warning_raised {
                    emit_warning_hide(app, pid.as_u32(), &entry.matched_name, HideReason::Resolved);
                }
            }
        }
        return;
    }

    // Refresh only what we match on: the process name (always present)
    // plus the executable path. `OnlyIfNotSet` fetches the exe once per
    // PID and caches it on the persistent `System`, so steady-state
    // sweeps skip the per-process exe syscall entirely. We deliberately
    // skip CPU/memory/disk/user/cmd/env refresh — the default
    // `refresh_processes` pulls all of that for every process each tick.
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );

    // Cancel obsolete warnings/timers BEFORE acknowledging or advancing any
    // phase. Only explicit blocklist entries use the quit countdown; if a
    // blocklist stops while an allowlist stays active, drop its quit timer so
    // allow mode handles the app non-destructively via hiding instead.
    // A missing process is resolved too; there is nothing left to close.
    entries.retain(|pid, entry| {
        let keep = sys.process(*pid).is_some_and(|proc_| {
            should_keep_countdown(
                &blocked,
                &allowed,
                allowlist_on,
                &proc_.name().to_string_lossy(),
                proc_.exe(),
            )
        });
        if keep {
            true
        } else {
            if entry.warning_raised {
                emit_warning_hide(app, pid.as_u32(), &entry.matched_name, HideReason::Resolved);
            }
            false
        }
    });

    let now = Instant::now();
    let mut still_alive: HashSet<sysinfo::Pid> = HashSet::new();
    // Blocked apps have their own steps in `windows_block`, so only allow mode
    // uses the hide sweep.
    let rule = HideRule::new(allowlist_on, &allowed, &[]);
    let allowlist_window_pids = if rule.active() {
        Some(current_user_facing_window_pids())
    } else {
        None
    };

    // If the user clicked "Let's go!" since the last sweep, transition
    // every PID currently in `AwaitingUserAck` into `PreQuit`. Atomic
    // swap so we consume the signal exactly once.
    let user_acked = USER_ACK_PENDING.swap(false, Ordering::SeqCst);
    if user_acked {
        for entry in entries.values_mut() {
            if !matches!(entry.phase, PidPhase::AwaitingUserAck) {
                continue;
            }
            log::info!(
                "app_watcher: user ack received for '{}'; entering PreQuit",
                entry.matched_name
            );
            entry.phase = PidPhase::PreQuit {
                quit_at: now + PREQUIT_DURATION,
            };
        }
    }

    let block_windows = std::cell::OnceCell::new();
    // Blocked apps, which the hide sweep must not touch.
    let mut left_alone: HashSet<sysinfo::Pid> = HashSet::new();

    for (pid, proc_) in sys.processes() {
        let name = proc_.name().to_string_lossy().to_string();
        if name.is_empty() || is_protected_process(&name, proc_.exe(), *pid) {
            continue;
        }
        let proc_exe = proc_.exe();
        let matched_name = match find_blocked(&blocked, &name, proc_exe) {
            Some(n) => n.clone(),
            None => continue,
        };
        still_alive.insert(*pid);

        left_alone.insert(*pid);

        if let Entry::Vacant(slot) = entries.entry(*pid) {
            if pending_warn.contains(&matched_name) {
                // Block-just-starting path: raise the user-ack
                // warning and wait for the "Let's go!" click. Nothing
                // is hidden yet — the user gets a clean
                // 30-second wrap-up window once they acknowledge.
                log::info!(
                    "app_watcher: block-start sighting pid={pid} name='{name}'; raising user-ack warning"
                );
                emit_warning_show(
                    app,
                    pid.as_u32(),
                    &matched_name,
                    &matched_name,
                    EntryOrigin::Blocklist.into(),
                    PREQUIT_DURATION.as_secs(),
                );
                slot.insert(PidEntry {
                    matched_name,
                    phase: PidPhase::AwaitingUserAck,
                    warning_raised: true,
                });
            } else {
                slot.insert(PidEntry {
                    matched_name,
                    phase: PidPhase::Windows(Default::default()),
                    warning_raised: false,
                });
            }
        }
        if let Some(entry) = entries.get_mut(pid) {
            if next_pid_step(&entry.phase, now) == PidStep::Enforce {
                entry.phase = PidPhase::Windows(Default::default());
            }
            if let PidPhase::Windows(enforcement) = &mut entry.phase {
                enforcement.advance(
                    proc_,
                    block_windows.get_or_init(|| windows_block::block_windows(sys, &blocked)),
                    entry.warning_raised,
                );
                if enforcement.is_idle() && entry.warning_raised {
                    emit_warning_hide(app, pid.as_u32(), &entry.matched_name, HideReason::Resolved);
                    entry.warning_raised = false;
                }
            }
        }
    }

    if rule.active() {
        sweep_allowlist(app, rule, &left_alone, sys, allowlist_window_pids.as_ref());
    } else {
        // Allow mode is off (ended, paused or stopped): bring back what it
        // put out of sight.
        restore::restore_all();
    }

    // PIDs we were tracking that are no longer alive — they exited
    // (cleanly via the user saving + quitting, or via SIGKILL when the
    // PostQuit grace elapsed). Hide any in-flight warning UI for them.
    // Mid-block PIDs (warning_raised=false) get cleaned up silently —
    // they never had a show event, so a hide would unbalance the
    // panel-mode refcount.
    let dropped: Vec<_> = entries
        .keys()
        .filter(|pid| !still_alive.contains(pid))
        .copied()
        .collect();
    for pid in dropped {
        if let Some(entry) = entries.remove(&pid) {
            log::info!(
                "app_watcher: pid={pid} name='{}' is gone",
                entry.matched_name
            );
            if entry.warning_raised {
                emit_warning_hide(app, pid.as_u32(), &entry.matched_name, HideReason::Resolved);
            }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn refresh_pid(sys: &mut sysinfo::System, pid: sysinfo::Pid) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, UpdateKind};
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
}

/// Allowlist enforcement: non-destructively hide (macOS) or minimize (Windows)
/// every visible non-allowed regular app.
///
/// Unlike blocklist mode (an explicit short list that quits apps), allow mode
/// covers "everything else in the universe", so quitting carries a high
/// false-positive blast radius and destroys open workspace state. Hiding every
/// visible non-allowed app keeps unsaved work safe, requires no 30-second
/// countdown, and also catches non-allowed windows opened behind an allowed
/// app. Apps explicitly matched by an active blocklist are skipped here so the
/// blocklist warning/quit path still owns them (blocklist wins on overlap).
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[allow(clippy::too_many_arguments)] // one sweep call site; splitting the
                                     // signature would only move the argument list somewhere else
fn sweep_allowlist(
    app: Option<&AppHandle>,
    rule: HideRule,
    left_alone: &HashSet<sysinfo::Pid>,
    sys: &mut sysinfo::System,
    allowlist_window_pids: Option<&HashSet<u32>>,
) {
    #[cfg(target_os = "macos")]
    crate::allow_shield::prewarm(app);
    // Only the full-screen cover needs the app.
    #[cfg(not(target_os = "macos"))]
    let _ = app;
    #[cfg(target_os = "macos")]
    let in_view = crate::window_inventory::windows_in_view();

    let frontmost = frontmost_app_unless_protected();
    let frontmost_pid = frontmost.first().map(|(pid, _, _, _)| *pid);

    let mut targets: Vec<(
        sysinfo::Pid,
        String,
        String,
        Option<std::path::PathBuf>,
        bool,
    )> = Vec::new();
    let mut seen_pids: HashSet<sysinfo::Pid> = HashSet::new();
    for (pid, proc_name, display_name, app_exe) in frontmost {
        if seen_pids.insert(pid) {
            targets.push((pid, proc_name, display_name, app_exe, true));
        }
    }
    for (pid, proc_name, display_name, app_exe) in visible_apps_to_hide(rule) {
        if seen_pids.insert(pid) {
            let is_front = frontmost_pid == Some(pid);
            targets.push((pid, proc_name, display_name, app_exe, is_front));
        }
    }

    let mut hid_frontmost = false;
    // Listed once per sweep, and only if something needs minimising.
    #[cfg(target_os = "windows")]
    let mut sweep_windows: Option<Vec<UserFacingWindow>> = None;

    for (pid, proc_name, _, app_exe, is_frontmost) in targets {
        if left_alone.contains(&pid) || is_protected_process(&proc_name, app_exe.as_deref(), pid) {
            continue;
        }
        // On macOS, hide a frontmost regular app immediately even before its
        // first layer-0 window finishes mapping in CGWindowList (fixes apps
        // like Safari staying open on launch until refocused). Non-frontmost
        // apps still require a mapped user-facing window.
        #[cfg(target_os = "macos")]
        let eligible = if pid_has_regular_activation_policy(pid) {
            is_frontmost || allowlist_window_pids.is_some_and(|pids| pids.contains(&pid.as_u32()))
        } else {
            // An app that lives in the menu bar: only when it is named, and
            // then it is asked to quit (below).
            rule.names_menu_bar_app(&proc_name, app_exe.as_deref())
        };
        #[cfg(target_os = "windows")]
        let eligible = allowlist_entry_still_user_facing(pid, allowlist_window_pids);
        if !eligible {
            continue;
        }

        refresh_pid(sys, pid);
        let proc_exe = sys
            .process(pid)
            .and_then(|p| p.exe().map(|p| p.to_path_buf()));
        // Either path clearing the app spares it.
        if !rule.hides(&proc_name, proc_exe.as_deref())
            || app_exe
                .as_deref()
                .is_some_and(|exe| !rule.hides(&proc_name, Some(exe)))
        {
            continue;
        }

        // macOS does not hide an app that lives in the menu bar. Asking it to
        // quit is what is left, else blocking it would do nothing.
        #[cfg(target_os = "macos")]
        if !pid_has_regular_activation_policy(pid) {
            ask_menu_bar_app_to_quit(pid, &proc_name, sys);
            continue;
        }

        // An app in a full-screen Space cannot be hidden, and is covered below.
        // It is asked to hide only for windows it also has on a desktop.
        #[cfg(target_os = "macos")]
        if in_view.fullscreen.iter().any(|w| w.pid == pid.as_u32())
            && !in_view.on_desktops.contains(&pid.as_u32())
        {
            continue;
        }

        #[cfg(target_os = "macos")]
        let hid = hide_allowlist_app(pid, &proc_name);
        #[cfg(target_os = "windows")]
        let hid = hide_allowlist_app(
            pid,
            &proc_name,
            sweep_windows.get_or_insert_with(collect_user_facing_windows),
        );
        if is_frontmost {
            hid_frontmost |= hid;
        }
    }

    #[cfg(target_os = "macos")]
    // Allow mode hands focus to an allowed app, since whatever macOS picks next
    // is probably hidden too. With only named apps hidden, its own pick is fine.
    if hid_frontmost && rule.allow_on {
        handoff_focus_after_hide_macos(rule, left_alone, sys);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = hid_frontmost;

    #[cfg(target_os = "macos")]
    cover_fullscreen_apps(app, rule, &in_view);
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn hide_allowlist_app(pid: sysinfo::Pid, name: &str) -> bool {
    use cocoa::base::{id, BOOL, YES};
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    let raw_pid: i32 = pid.as_u32() as i32;
    unsafe {
        let Some(class) = Class::get("NSRunningApplication") else {
            return false;
        };
        let app: id = msg_send![class, runningApplicationWithProcessIdentifier: raw_pid];
        if app.is_null() {
            return false;
        }
        let hidden_before: BOOL = msg_send![app, isHidden];
        let ok: BOOL = msg_send![app, hide];
        // Remembered so it can be brought back when allow mode ends. Not
        // gated on `ok`: `hide` often answers NO for an app it does go on
        // to hide. Remembering one that stayed visible costs nothing, since
        // only apps found hidden are brought back.
        restore::note(pid.as_u32(), hidden_before == YES, true);
        if ok == YES {
            log::info!("app_watcher: allowlist hid pid={pid} name='{name}'");
            true
        } else {
            log::debug!(
                "app_watcher: allowlist -[NSRunningApplication hide] returned NO for pid={pid} name='{name}'"
            );
            false
        }
    }
}

/// Cover the blocked apps that are in view in a full-screen Space.
#[cfg(target_os = "macos")]
fn cover_fullscreen_apps(
    app: Option<&AppHandle>,
    rule: HideRule,
    in_view: &crate::window_inventory::InView,
) {
    let blocked = |pid: u32| {
        let (name, path) = running_app_name_and_path(pid)?;
        let pid = sysinfo::Pid::from_u32(pid);
        // Ordinary apps only: the Dock fills the display for Mission Control.
        let blocked = pid_has_regular_activation_policy(pid)
            && !is_protected_process(&name, Some(&path), pid)
            && rule.hides(&name, Some(&path));
        blocked.then(|| {
            let named = rule.names(&name, Some(&path));
            (name, path, named)
        })
    };
    crate::allow_shield::update(app, in_view, blocked);
}

/// A normal quit, which lets the app ask about unsaved work. Once per block:
/// asking on every sweep would pile up those questions. Failure direction: an
/// app that declines stays usable.
#[cfg(target_os = "macos")]
fn ask_menu_bar_app_to_quit(pid: sysinfo::Pid, name: &str, sys: &sysinfo::System) {
    if sys.process(pid).is_some() && restore::note(pid.as_u32(), false, true) {
        log::info!("app_watcher: asking menu-bar app pid={pid} name='{name}' to quit");
        request_graceful_quit(pid, name);
    }
}

/// After hiding the frontmost non-allowed app on macOS, hand focus to an
/// already-running allowed app (preferring one that is currently visible),
/// falling back to Finder so focus cleanly leaves the hidden app instead of
/// stranding its menu bar or staying in its full-screen Space.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn handoff_focus_after_hide_macos(
    rule: HideRule,
    left_alone: &HashSet<sysinfo::Pid>,
    sys: &sysinfo::System,
) {
    use cocoa::base::{id, BOOL, YES};
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    // NSApplicationActivateIgnoringOtherApps (1 << 1) for macOS 11+ support.
    const ACTIVATE_IGNORING_OTHER_APPS: usize = 1 << 1;

    unsafe {
        let Some(ws_class) = Class::get("NSWorkspace") else {
            return;
        };
        let ws: id = msg_send![ws_class, sharedWorkspace];
        let apps: id = msg_send![ws, runningApplications];
        if apps.is_null() {
            return;
        }
        let count: usize = msg_send![apps, count];
        let mut visible_allowed: Option<id> = None;
        let mut any_allowed: Option<id> = None;
        let mut finder: Option<id> = None;

        for i in 0..count {
            let app: id = msg_send![apps, objectAtIndex: i];
            if app.is_null() {
                continue;
            }
            let terminated: BOOL = msg_send![app, isTerminated];
            if terminated == YES {
                continue;
            }
            let policy: i64 = msg_send![app, activationPolicy];
            if policy != 0 {
                continue;
            }
            let raw_pid: i32 = msg_send![app, processIdentifier];
            if raw_pid <= 0 {
                continue;
            }
            let pid = sysinfo::Pid::from_u32(raw_pid as u32);
            if is_self_pid(pid) || left_alone.contains(&pid) {
                continue;
            }
            let bundle_id: id = msg_send![app, bundleIdentifier];
            if !bundle_id.is_null() {
                let cstr: *const i8 = msg_send![bundle_id, UTF8String];
                if !cstr.is_null()
                    && std::ffi::CStr::from_ptr(cstr)
                        .to_string_lossy()
                        .eq_ignore_ascii_case("com.apple.finder")
                {
                    finder = Some(app);
                    continue;
                }
            }
            let name: id = msg_send![app, localizedName];
            if name.is_null() {
                continue;
            }
            let cstr: *const i8 = msg_send![name, UTF8String];
            if cstr.is_null() {
                continue;
            }
            let name_str = std::ffi::CStr::from_ptr(cstr)
                .to_string_lossy()
                .into_owned();
            if is_protected(&name_str) {
                continue;
            }
            let app_path = ns_running_app_path(app);
            let proc_exe = sys.process(pid).and_then(|p| p.exe());
            let is_allowed = process_is_allowed(rule.allowed, &name_str, proc_exe)
                || app_path
                    .as_deref()
                    .is_some_and(|exe| process_is_allowed(rule.allowed, &name_str, Some(exe)));
            // Allowed by one space but blocked by another: hidden, so no focus.
            if is_allowed && !rule.names(&name_str, app_path.as_deref()) {
                let hidden: BOOL = msg_send![app, isHidden];
                if hidden != YES && visible_allowed.is_none() {
                    visible_allowed = Some(app);
                }
                if any_allowed.is_none() {
                    any_allowed = Some(app);
                }
            }
        }

        if let Some(target) = visible_allowed.or(any_allowed).or(finder) {
            let _: BOOL = msg_send![target, activateWithOptions: ACTIVATE_IGNORING_OTHER_APPS];
        }
    }
}

/// Minimize every visible non-iconic user-facing top-level window owned by
/// `pid`. Uses `ShowWindowAsync(..., SW_MINIMIZE)` rather than `SW_HIDE` so a
/// crash or uninstall can never leave windows permanently invisible, and never
/// blocks the watcher thread on a hung target message loop.
#[cfg(target_os = "windows")]
fn hide_allowlist_app(pid: sysinfo::Pid, name: &str, windows: &[UserFacingWindow]) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowThreadProcessId, ShowWindowAsync, SW_MINIMIZE,
    };

    let target_pid = pid.as_u32();
    let mut minimized = false;
    for window in windows {
        if window.pid != target_pid || window.iconic {
            continue;
        }
        // The list is from earlier in the sweep: a closed window's handle
        // can be reused by another process, so check who owns it now.
        let mut owner = 0u32;
        let _ = unsafe { GetWindowThreadProcessId(window.hwnd, Some(&mut owner)) };
        if owner == target_pid {
            let _ = unsafe { ShowWindowAsync(window.hwnd, SW_MINIMIZE) };
            // Remembered so it can be brought back when allow mode ends.
            restore::note((target_pid, window.hwnd.0 as isize), false, true);
            minimized = true;
        }
    }
    if minimized {
        log::info!("app_watcher: allowlist minimized pid={pid} name='{name}'");
    }
    minimized
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn frontmost_app_unless_protected(
) -> Vec<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)> {
    let Some((pid, proc_name, display_name, app_exe)) = frontmost_app_pid_and_name() else {
        return Vec::new();
    };
    if proc_name.is_empty() || is_protected_process(&proc_name, app_exe.as_deref(), pid) {
        return Vec::new();
    }
    vec![(pid, proc_name, display_name, app_exe)]
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn visible_apps_to_hide(
    rule: HideRule,
) -> Vec<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)> {
    let mut out = Vec::new();
    for (pid, proc_name, display_name, app_exe) in visible_running_apps() {
        if is_protected_process(&proc_name, app_exe.as_deref(), pid) {
            continue;
        }
        if !rule.hides(&proc_name, app_exe.as_deref()) {
            continue;
        }
        out.push((pid, proc_name, display_name, app_exe));
    }
    out
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
unsafe fn ns_url_path(url: cocoa::base::id) -> Option<std::path::PathBuf> {
    use cocoa::base::id;
    use objc::{msg_send, sel, sel_impl};

    if url.is_null() {
        return None;
    }
    let path: id = msg_send![url, path];
    if path.is_null() {
        return None;
    }
    let p: *const i8 = msg_send![path, UTF8String];
    if p.is_null() {
        return None;
    }
    Some(std::path::PathBuf::from(
        std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned(),
    ))
}

/// Executable path reported by LaunchServices, falling back to the `.app`
/// bundle path so both `/App Name.app/` and the `CFBundleExecutable` basename
/// remain available even when `sysinfo` cannot read `proc_pidpath`.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
unsafe fn ns_running_app_path(app: cocoa::base::id) -> Option<std::path::PathBuf> {
    use cocoa::base::id;
    use objc::{msg_send, sel, sel_impl};

    let exec_url: id = msg_send![app, executableURL];
    if let Some(path) = ns_url_path(exec_url) {
        return Some(path);
    }
    let bundle_url: id = msg_send![app, bundleURL];
    ns_url_path(bundle_url)
}

/// User-facing apps/windows that count as closable allowlist targets.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn visible_running_apps() -> Vec<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)> {
    use cocoa::base::{id, YES};
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    unsafe {
        let ws_class = match Class::get("NSWorkspace") {
            Some(c) => c,
            None => return Vec::new(),
        };
        let ws: id = msg_send![ws_class, sharedWorkspace];
        let apps: id = msg_send![ws, runningApplications];
        if apps.is_null() {
            return Vec::new();
        }
        let count: usize = msg_send![apps, count];
        let mut out = Vec::new();
        for i in 0..count {
            let app: id = msg_send![apps, objectAtIndex: i];
            if app.is_null() {
                continue;
            }
            // Regular (0) and menu-bar (1) apps, not background-only ones (2).
            let policy: i64 = msg_send![app, activationPolicy];
            if !(0..=1).contains(&policy) {
                continue;
            }
            let hidden: cocoa::base::BOOL = msg_send![app, isHidden];
            if hidden == YES {
                continue;
            }
            let raw_pid: i32 = msg_send![app, processIdentifier];
            if raw_pid <= 0 {
                continue;
            }
            let name: id = msg_send![app, localizedName];
            if name.is_null() {
                continue;
            }
            let cstr: *const i8 = msg_send![name, UTF8String];
            if cstr.is_null() {
                continue;
            }
            let name_str = std::ffi::CStr::from_ptr(cstr)
                .to_string_lossy()
                .into_owned();
            let app_path = ns_running_app_path(app);
            out.push((
                sysinfo::Pid::from_u32(raw_pid as u32),
                name_str.clone(),
                name_str,
                app_path,
            ));
        }
        out
    }
}

#[cfg(target_os = "windows")]
#[derive(Clone)]
struct UserFacingWindow {
    hwnd: windows::Win32::Foundation::HWND,
    pid: u32,
    iconic: bool,
    title: String,
    class_name: String,
}

#[cfg(any(target_os = "windows", test))]
const MIN_USER_WINDOW_EDGE_PX: i32 = 80;

/// What an explicit Windows block needs to know about a visible, uncloaked
/// top-level window.
#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy)]
struct BlockWindowTraits {
    width: i32,
    height: i32,
    iconic: bool,
    /// Its owner is itself an open block target, so minimizing that hides it.
    covered_by_owner: bool,
    /// WS_EX_TOOLWINDOW or WS_EX_NOACTIVATE.
    tool_or_noactivate: bool,
    /// WS_CAPTION or WS_EX_APPWINDOW.
    caption_or_taskbar: bool,
}

/// Whether an explicitly blocked app is usable through this window. Allow mode
/// has its own, narrower filter: it acts on everything the user did not list,
/// so it skips whatever it cannot name. Here the user named the app, so a
/// window we cannot classify counts. An untitled window (many games) or one
/// owned by a hidden or zero-sized window (Delphi, VB6) must not escape.
/// The one failure we pick the other way is a borderless tool or no-activate
/// window: those are toasts and overlays, and escalating over one would close
/// an app that is already minimized.
#[cfg(any(target_os = "windows", test))]
fn is_block_window(w: BlockWindowTraits) -> bool {
    let big_enough =
        w.iconic || (w.width >= MIN_USER_WINDOW_EDGE_PX && w.height >= MIN_USER_WINDOW_EDGE_PX);
    big_enough && !w.covered_by_owner && (!w.tool_or_noactivate || w.caption_or_taskbar)
}

/// The process an explicit block should hold responsible for a window. Every
/// Store-style app's window belongs to ApplicationFrameHost.exe, with the real
/// app's CoreWindow as a child while it is open. Windows detaches that child
/// on minimize, so a minimized frame names no app, which is safe: there is
/// nothing left to enforce until it is restored.
#[cfg(any(target_os = "windows", test))]
fn block_window_app_pid(window_pid: u32, class_name: &str, core_pid: Option<u32>) -> Option<u32> {
    if class_name == "ApplicationFrameWindow" {
        core_pid
    } else {
        Some(window_pid)
    }
}

/// What `responsible_pid` needs to know about one process.
#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy)]
struct ProcessLink<'a> {
    parent: Option<u32>,
    /// Start time in seconds. Windows reuses PIDs, so a "parent" that started
    /// after its child is some other process.
    started: u64,
    exe: Option<&'a Path>,
    blocked: bool,
}

/// The blocked process that answers for a window of `pid`: itself, or the
/// blocked app that started it as a helper. Steam's windows, for one, belong
/// to steamwebhelper.exe, so a block on steam.exe would find nothing to do.
///
/// Require a known app/helper pair within the same installation. Independent
/// apps such as Outlook and Word can share a folder and launch each other.
/// Leave unknown helpers alone to avoid minimizing an unrelated app or
/// closing its parent because that window resisted minimization.
#[cfg(any(target_os = "windows", test))]
fn responsible_pid<'a>(pid: u32, lookup: impl Fn(u32) -> Option<ProcessLink<'a>>) -> u32 {
    let Some(window_process) = lookup(pid) else {
        return pid;
    };
    let mut current = window_process;
    // The limit only guards against a loop made of reused PIDs.
    for _ in 0..8 {
        if current.blocked {
            break;
        }
        let Some((parent_pid, parent)) = current.parent.and_then(|p| Some((p, lookup(p)?))) else {
            break;
        };
        if parent.started > current.started {
            break;
        }
        if parent.blocked {
            return match (parent.exe, window_process.exe) {
                (Some(app), Some(helper)) if is_bundled_helper(app, helper) => parent_pid,
                _ => pid,
            };
        }
        current = parent;
    }
    pid
}

/// Steam hosts its UI in steamwebhelper.exe. Games are independent apps.
#[cfg(any(target_os = "windows", test))]
fn is_bundled_helper(app: &Path, helper: &Path) -> bool {
    let parts = |path: &Path| -> Vec<String> {
        path.to_string_lossy()
            .trim_start_matches(r"\\?\")
            .split(['\\', '/'])
            .map(str::to_ascii_lowercase)
            .collect()
    };
    let (app, helper) = (parts(app), parts(helper));
    if app.last().map(String::as_str) != Some("steam.exe")
        || helper.last().map(String::as_str) != Some("steamwebhelper.exe")
    {
        return false;
    }
    let folder = &app[..app.len() - 1];
    // Folders that unrelated programs share: a drive's root, and Windows.
    if folder.len() < 2 || folder[1] == "windows" {
        return false;
    }
    helper
        .strip_prefix(folder)
        // Steam installs games below its own folder. They are apps of their
        // own, and blocking Steam does not block them.
        .and_then(|rest| rest.first())
        .is_some_and(|below| below != "steamapps")
}

#[cfg(target_os = "windows")]
fn humanize_windows_process_name(proc_name: &str) -> String {
    let raw = proc_name
        .trim()
        .strip_suffix(".exe")
        .unwrap_or(proc_name.trim());
    let spaced = raw
        .replace(['_', '-'], " ")
        .chars()
        .enumerate()
        .flat_map(|(idx, ch)| {
            if idx > 0 && ch.is_ascii_uppercase() {
                vec![' ', ch]
            } else {
                vec![ch]
            }
        })
        .collect::<String>();
    let normalized = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        proc_name.to_string()
    } else {
        normalized
    }
}

#[cfg(target_os = "windows")]
fn display_name_from_window_title(title: &str, proc_name: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return humanize_windows_process_name(proc_name);
    }

    for sep in [" - ", " — ", " – ", " | "] {
        if let Some((_, tail)) = trimmed.rsplit_once(sep) {
            let tail = tail.trim();
            if !tail.is_empty() && tail.len() <= 64 {
                return tail.to_string();
            }
        }
    }

    // Windows prefixes an elevated window's title, so the card read
    // "Administrator: Windows PowerShell". Only this exact prefix goes: ": " is
    // ordinary punctuation in titles ("Zoom: Meeting"), so splitting on it in
    // general would cut real names in half.
    if let Some(rest) = trimmed.strip_prefix("Administrator: ") {
        let rest = rest.trim();
        if !rest.is_empty() {
            return rest.to_string();
        }
    }

    trimmed.to_string()
}

#[cfg(target_os = "windows")]
fn is_windows_shell_input_surface(class_name: &str, proc_path: Option<&std::path::Path>) -> bool {
    let Some(path) = proc_path.and_then(|p| p.to_str()) else {
        return false;
    };
    let path_lower = path.to_ascii_lowercase();
    path_lower.contains("\\windows\\systemapps\\")
        && class_name.eq_ignore_ascii_case("Windows.UI.Core.CoreWindow")
}

/// DWM-cloaked windows report `IsWindowVisible` but are hidden from the
/// user (background UWP hosts like Realtek Audio Console, shell surfaces).
#[cfg(target_os = "windows")]
fn is_windows_cloaked_window(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};

    let mut cloaked = 0u32;
    unsafe {
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_err()
        {
            return false;
        }
    }
    cloaked != 0
}

#[cfg(target_os = "windows")]
fn collect_user_facing_windows() -> Vec<UserFacingWindow> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
        GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_OWNER,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    struct CollectCtx {
        windows: Vec<UserFacingWindow>,
    }

    unsafe extern "system" fn collect_top_level(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut CollectCtx);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        if is_windows_cloaked_window(hwnd) {
            return BOOL(1);
        }
        let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
        if owner != HWND::default() {
            return BOOL(1);
        }

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 || (ex_style & WS_EX_NOACTIVATE.0) != 0 {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return BOOL(1);
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let iconic = IsIconic(hwnd).as_bool();
        if !iconic && (width < MIN_USER_WINDOW_EDGE_PX || height < MIN_USER_WINDOW_EDGE_PX) {
            return BOOL(1);
        }

        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return BOOL(1);
        }
        let mut title_buf = vec![0u16; title_len as usize + 1];
        let copied = GetWindowTextW(hwnd, &mut title_buf);
        if copied <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&title_buf[..copied as usize])
            .trim()
            .to_string();
        if title.is_empty() {
            return BOOL(1);
        }
        let mut class_buf = [0u16; 256];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        let class_name = if class_len > 0 {
            String::from_utf16_lossy(&class_buf[..class_len as usize])
        } else {
            String::new()
        };

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return BOOL(1);
        }

        ctx.windows.push(UserFacingWindow {
            hwnd,
            pid,
            iconic,
            title,
            class_name,
        });
        BOOL(1)
    }

    let mut ctx = CollectCtx {
        windows: Vec::new(),
    };
    unsafe {
        let ptr = (&mut ctx) as *mut CollectCtx as isize;
        let _ = EnumWindows(Some(collect_top_level), LPARAM(ptr));
    }
    ctx.windows
}

#[cfg(target_os = "windows")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn visible_running_apps() -> Vec<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let windows = collect_user_facing_windows();
    if windows.is_empty() {
        return Vec::new();
    }

    let mut window_meta_by_pid: HashMap<u32, (String, String)> = HashMap::new();
    let mut pids: Vec<sysinfo::Pid> = Vec::new();
    for window in &windows {
        if window.iconic {
            continue;
        }
        window_meta_by_pid
            .entry(window.pid)
            .or_insert_with(|| (window.title.clone(), window.class_name.clone()));
    }
    for pid in window_meta_by_pid.keys().copied() {
        pids.push(sysinfo::Pid::from_u32(pid));
    }
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );

    let mut out = Vec::new();
    for pid in pids {
        let Some(proc_) = sys.process(pid) else {
            continue;
        };
        let proc_name = proc_.name().to_string_lossy().to_string();
        if proc_name.is_empty() || is_protected_process(&proc_name, proc_.exe(), pid) {
            continue;
        }
        let proc_path = proc_.exe().map(|p| p.to_path_buf());
        let (title, class_name) = match window_meta_by_pid.get(&pid.as_u32()) {
            Some(meta) => meta,
            None => continue,
        };
        if is_windows_shell_input_surface(class_name, proc_path.as_deref()) {
            continue;
        }
        let display_name = display_name_from_window_title(title, &proc_name);
        out.push((pid, proc_name, display_name, proc_path));
    }
    out
}

/// The frontmost app's pid, for the cover's key-focus decision.
#[cfg(target_os = "macos")]
pub(crate) fn frontmost_pid() -> Option<u32> {
    frontmost_app_pid_and_name().map(|(pid, ..)| pid.as_u32())
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn frontmost_app_pid_and_name() -> Option<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)>
{
    use cocoa::base::id;
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    unsafe {
        let ws_class = Class::get("NSWorkspace")?;
        let ws: id = msg_send![ws_class, sharedWorkspace];
        let front: id = msg_send![ws, frontmostApplication];
        if front.is_null() {
            return None;
        }
        let raw_pid: i32 = msg_send![front, processIdentifier];
        if raw_pid <= 0 {
            return None;
        }
        let name: id = msg_send![front, localizedName];
        if name.is_null() {
            return None;
        }
        let cstr: *const i8 = msg_send![name, UTF8String];
        if cstr.is_null() {
            return None;
        }
        let name_str = std::ffi::CStr::from_ptr(cstr)
            .to_string_lossy()
            .into_owned();
        let app_path = ns_running_app_path(front);
        Some((
            sysinfo::Pid::from_u32(raw_pid as u32),
            name_str.clone(),
            name_str,
            app_path,
        ))
    }
}

#[cfg(target_os = "windows")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn frontmost_app_pid_and_name() -> Option<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)>
{
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    };

    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd == HWND::default() {
        return None;
    }

    let allowed_pids = current_user_facing_window_pids();

    let mut raw_pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut raw_pid));
    }
    if raw_pid == 0 || !allowed_pids.contains(&raw_pid) {
        return None;
    }

    let title_len = unsafe { GetWindowTextLengthW(hwnd) };
    let mut title = String::new();
    if title_len > 0 {
        let mut title_buf = vec![0u16; title_len as usize + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
        if copied > 0 {
            title = String::from_utf16_lossy(&title_buf[..copied as usize])
                .trim()
                .to_string();
        }
    }

    let pid = sysinfo::Pid::from_u32(raw_pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    let proc_ = sys.process(pid)?;
    let proc_name = proc_.name().to_string_lossy().to_string();
    if proc_name.is_empty() || is_protected_process(&proc_name, proc_.exe(), pid) {
        return None;
    }
    let proc_path = proc_.exe().map(|p| p.to_path_buf());
    let class_name = {
        let mut buf = [0u16; 512];
        let copied =
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, &mut buf) };
        if copied > 0 {
            String::from_utf16_lossy(&buf[..copied as usize])
        } else {
            String::new()
        }
    };
    if is_windows_shell_input_surface(&class_name, proc_path.as_deref()) {
        return None;
    }
    let display_name = display_name_from_window_title(&title, &proc_name);
    Some((pid, proc_name, display_name, proc_path))
}

#[cfg(target_os = "macos")]
fn current_user_facing_window_pids() -> HashSet<u32> {
    user_facing_window_pids()
}

#[cfg(target_os = "windows")]
fn current_user_facing_window_pids() -> HashSet<u32> {
    collect_user_facing_windows()
        .into_iter()
        .map(|window| window.pid)
        .collect()
}

#[cfg(target_os = "windows")]
fn allowlist_entry_still_user_facing(
    pid: sysinfo::Pid,
    allowlist_window_pids: Option<&HashSet<u32>>,
) -> bool {
    let Some(window_pids) = allowlist_window_pids else {
        return false;
    };
    window_pids.contains(&pid.as_u32())
}

/// The name and path the hide sweep knows a running app by.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn running_app_name_and_path(pid: u32) -> Option<(String, std::path::PathBuf)> {
    use cocoa::base::id;
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    unsafe {
        let class = Class::get("NSRunningApplication")?;
        let app: id = msg_send![class, runningApplicationWithProcessIdentifier: pid as i32];
        if app.is_null() {
            return None;
        }
        let name: id = msg_send![app, localizedName];
        if name.is_null() {
            return None;
        }
        let cstr: *const i8 = msg_send![name, UTF8String];
        if cstr.is_null() {
            return None;
        }
        let name = std::ffi::CStr::from_ptr(cstr)
            .to_string_lossy()
            .into_owned();
        Some((name, ns_running_app_path(app)?))
    }
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn pid_has_regular_activation_policy(pid: sysinfo::Pid) -> bool {
    use cocoa::base::id;
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    let raw_pid: i32 = pid.as_u32() as i32;
    unsafe {
        let Some(class) = Class::get("NSRunningApplication") else {
            return false;
        };
        let app: id = msg_send![class, runningApplicationWithProcessIdentifier: raw_pid];
        if app.is_null() {
            return false;
        }
        let policy: i64 = msg_send![app, activationPolicy];
        policy == 0
    }
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn sweep(
    _app: Option<&AppHandle>,
    _apps: &BlockedApps,
    _allowed_apps: &AllowedApps,
    _allowlist_active: &AtomicBool,
    _pending_warning_apps: &PendingWarningApps,
    _entries: &mut HashMap<sysinfo::Pid, PidEntry>,
    _sys: &mut sysinfo::System,
) {
}

// ---- Graceful quit primitive ----------------------------------------------

/// Send the platform's "Cmd-Q equivalent" — the polite quit primitive
/// that runs the target app's own terminate path, including any
/// unsaved-work prompts. Crucially NOT the same as a POSIX signal:
/// SIGTERM bypasses Cocoa's `applicationShouldTerminate:` and would
/// silently destroy unsaved documents.
/// If AppKit cannot deliver the request, leave the app running.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn request_graceful_quit(pid: sysinfo::Pid, name: &str) {
    crate::commands::activate_external_process_by_pid(pid.as_u32());
    use cocoa::base::{id, BOOL, YES};
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    let raw_pid: i32 = pid.as_u32() as i32;
    unsafe {
        let Some(class) = Class::get("NSRunningApplication") else {
            log::warn!("app_watcher: AppKit unavailable, leaving pid={pid} '{name}' running");
            return;
        };
        let app: id = msg_send![class, runningApplicationWithProcessIdentifier: raw_pid];
        if app.is_null() {
            log::warn!("app_watcher: cannot find pid={pid} '{name}' in AppKit");
            return;
        }
        let ok: BOOL = msg_send![app, terminate];
        if ok != YES {
            log::warn!("app_watcher: quit request failed, leaving pid={pid} '{name}' running");
        }
    }
}

#[cfg(target_os = "windows")]
fn request_graceful_quit(pid: sysinfo::Pid, name: &str) {
    crate::commands::activate_external_process_by_pid(pid.as_u32());
    // `taskkill /PID <pid>` (without `/F`) posts WM_CLOSE to the
    // process's top-level windows — the closest Win32 primitive to
    // Cmd-Q. Apps that ask "save changes?" on a normal close get
    // to run that prompt instead of being TerminateProcess-ed
    // mid-write. This is the same primitive `enforcer::quit_browser`
    // uses to politely close non-compliant browsers.
    use crate::windows_process::hidden_command;

    let raw_pid = pid.as_u32().to_string();
    log::info!("app_watcher: taskkill /PID {raw_pid} (graceful close of '{name}')");
    match hidden_command("taskkill").args(["/PID", &raw_pid]).output() {
        Ok(out) => log::debug!(
            "app_watcher: taskkill /PID {raw_pid} -> exit {:?}",
            out.status.code()
        ),
        Err(e) => log::warn!("app_watcher: taskkill /PID {raw_pid} spawn failed: {e}"),
    }
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
#[allow(dead_code)]
fn request_graceful_quit(_pid: sysinfo::Pid, _name: &str) {}

// ---- Imperative actions for the warning modal ---------------------------
//
// The UI sends warned PIDs from the overlay. We optionally foreground
// each in sequence (short pauses between) so stacks of blocked apps are
// visibly cycled, then re-issue one graceful quit per PID.

#[cfg(any(target_os = "macos", target_os = "windows"))]
const ACTIVATION_STAGGER_MS: u64 = 200;

fn dedupe_nonempty_pids(pids: &[u32]) -> Vec<u32> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for &p in pids {
        if p != 0 && seen.insert(p) {
            out.push(p);
        }
    }
    out
}

/// Foreground pass (staggered) then one graceful quit signal per PID.
pub fn user_request_activate_then_polite_quit_round(pids: &[u32]) {
    let uniq = dedupe_nonempty_pids(pids);
    if uniq.is_empty() {
        return;
    }
    log::info!(
        "app_watcher: batch focus then polite quit for {} processes {:?}",
        uniq.len(),
        uniq
    );

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        for (i, pid) in uniq.iter().enumerate() {
            crate::commands::activate_external_process_by_pid(*pid);
            if i + 1 < uniq.len() {
                std::thread::sleep(Duration::from_millis(ACTIVATION_STAGGER_MS));
            }
        }
    }

    polite_quit_for_pid_list(&uniq);
}

fn polite_quit_for_pid_list(pids: &[u32]) {
    use sysinfo::{ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    for &pid_u in pids {
        let pid_typed = sysinfo::Pid::from_u32(pid_u);
        match sys.process(pid_typed) {
            Some(proc_) => {
                let name = proc_.name().to_string_lossy().to_string();
                log::info!("app_watcher: polite quit pid={pid_u} name='{name}' (batch)");
                request_graceful_quit(pid_typed, &name);
            }
            None => log::debug!("app_watcher: polite quit skipped — pid={pid_u} not running"),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod restore;

#[cfg(test)]
mod tests;

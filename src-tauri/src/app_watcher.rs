// In-process app watcher.
//
// Replaces the helper-daemon's privileged watcher. Runs as the user
// and works without elevation, AppleScript, or Accessibility/Automation
// TCC. Polling sysinfo is dumber than NSWorkspace notifications but
// reliable — the previous AppleScript-based observer was unable to
// deliver activate-notifications because AppleScript's `delay` doesn't
// pump the Cocoa run loop.
//
// Behaviour (per blocked-app PID):
//
//   1. **AwaitingUserAck.** First sighting raises the always-on-top
//      "Let's go!" warning overlay (`app-blocking://warning-show`) and
//      sits idle. *No* polite quit is sent yet — the warning is the
//      user's chance to save unsaved work, and the user clicks
//      "Let's go!" to acknowledge once they're ready.
//
//   2. **PreQuit.** When the user clicks Let's go (frontend invokes
//      `lets_go_acknowledge`), every PID in AwaitingUserAck moves to
//      PreQuit with a 30-second timer. The warning stays up. The user
//      uses these 30 seconds to save + manually quit; the watcher
//      stays out of the way.
//
//   3. **PostQuit.** When the 30 seconds elapse, we send the platform's
//      polite quit — `[NSRunningApplication terminate]` on macOS,
//      `taskkill /PID <pid>` (no `/F`) on Windows. Both run the app's
//      normal terminate path, including any "save changes?" sheet for
//      dirty documents. We never use POSIX SIGTERM here: it bypasses
//      Cocoa's `applicationShouldTerminate:` and would silently
//      destroy unsaved work — exactly what this design exists to
//      avoid. The PID transitions to PostQuit with a 10-second timer.
//
//   4. **SIGKILL.** If the PID is still alive after the 10-second
//      PostQuit grace, we SIGKILL it. This is the *only* path that
//      can destroy unsaved work from the watcher.
//
// PIDs that disappear at any phase (the user saved + quit themselves)
// just dissolve out of the state machine; the warning hides cleanly.
//
// `is_protected` keeps us from ever quitting ReDD Blocker, the OS
// loginwindow, Finder, etc.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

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
/// PostQuit) so the warning overlay and grace timers stay responsive.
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

/// Choose the next sleep interval for the watcher loop.
/// Pure function so cadence transitions can be asserted without sleeping.
fn next_poll_interval(
    has_entries: bool,
    allowlist_warn_pending: bool,
    allowlist_active: bool,
    allowlist_burst_remaining: u8,
    evented_safety_net: Option<Duration>,
) -> Duration {
    if has_entries {
        POLL_INTERVAL_ACTIVE
    } else if allowlist_warn_pending {
        Duration::from_millis(500)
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

/// After the user clicks "Let's go!", how long they get to save +
/// manually quit before the watcher sends the polite Cmd-Q.
const PREQUIT_DURATION: Duration = Duration::from_secs(30);
/// After the watcher sends the polite Cmd-Q, how long it waits before
/// SIGKILLing if the PID is still alive. Long enough to clear a
/// "save?" sheet, short enough that the user can't stall forever.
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
        .any(|label| process_matches_app_label(label, proc_name, proc_exe))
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
    if update_assistant || is_blocker_windows_setup_filename(&filename) {
        return true;
    }

    let parent = executable.and_then(Path::parent);
    match stem {
        "narrator" | "magnify" | "osk" => {
            // When the path cannot be queried, favour keeping the in-box
            // assistive tool running. A known path must be in System32.
            executable.is_none()
                || windows_system_root()
                    .is_some_and(|root| windows_parent_is(parent, &root.join("System32")))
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

fn is_protected_process(name: &str, pid: sysinfo::Pid) -> bool {
    is_self_pid(pid) || is_protected(name)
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
fn process_matches_app_label(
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

fn process_is_allowed(
    allowed: &[String],
    proc_name: &str,
    proc_exe: Option<&std::path::Path>,
) -> bool {
    allowed
        .iter()
        .any(|label| process_matches_app_label(label, proc_name, proc_exe))
}

/// What the hide sweep acts on. Allow mode hides everything outside its list.
/// `hidden` names apps to hide on their own: that is how a classroom blocks
/// apps. A teacher chose that list, not the student, so its apps are tucked
/// away instead of quit and nobody loses unsaved work to someone else's list.
/// A hidden app keeps running; it comes back when the classroom ends.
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
    /// mode leaves it out. The cover uses this to say why.
    fn names(&self, proc_name: &str, proc_exe: Option<&std::path::Path>) -> bool {
        self.hidden
            .iter()
            .any(|label| process_matches_blocked(label, proc_name, proc_exe))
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
type HiddenApps = Arc<RwLock<HashSet<String>>>;

/// Public handle returned from `start`. Use `set_policy` to update the
/// effective blocked/allowed sets; drop-or-call-`stop` to tear down.
pub struct Handle {
    apps: BlockedApps,
    allowed_apps: AllowedApps,
    /// Apps hidden rather than quit while named; see `HideRule`. Only the
    /// Classroom edition names any, so only it keeps the writing end.
    #[cfg(feature = "classroom")]
    hidden_apps: HiddenApps,
    allowlist_active: Arc<AtomicBool>,
    /// False until the first `set_policy`, so that call is a baseline
    /// rather than a block-start transition (see `allowlist_block_started`).
    policy_seen: AtomicBool,
    #[cfg(feature = "classroom")]
    classroom_allow_room: bool,
    allowlist_warn_pending: Arc<AtomicBool>,
    pending_warning_apps: PendingWarningApps,
    stop: Arc<AtomicBool>,
    wake: Arc<WakePair>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Handle {
    /// Say whether allow mode currently comes from a classroom room. While it
    /// does, the block-start card is not shown: the student has just joined
    /// on purpose and the join panel already lists the room's rules, and the
    /// card speaks of apps "you've allowed yourself". Hiding starts all the
    /// same; the card never gated it.
    #[cfg(feature = "classroom")]
    pub(crate) fn set_classroom_allow_room(&mut self, in_allow_room: bool) {
        self.classroom_allow_room = in_allow_room;
    }

    /// Replace the apps that are hidden rather than quit (a classroom's block
    /// list). An empty list turns this off.
    #[cfg(feature = "classroom")]
    pub(crate) fn set_hidden_apps(&self, hidden: Vec<String>) {
        let new: HashSet<String> = hidden.into_iter().filter(|n| !is_protected(n)).collect();
        let changed = match self.hidden_apps.write() {
            Ok(mut current) if *current != new => {
                *current = new;
                true
            }
            _ => false,
        };
        if changed {
            log::info!("app_watcher::set_hidden_apps: hidden apps changed; waking sweep");
            notify_wake(&self.wake);
        }
    }

    /// Update blocklist-mode blocked apps and allowlist-mode allowed apps.
    pub fn set_policy(
        &self,
        blocked: Vec<String>,
        newly_added_blocked: Vec<String>,
        allowed: Vec<String>,
        allowlist_active: bool,
        allowlist_newly_started: bool,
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
        let first_policy = !self.policy_seen.swap(true, Ordering::SeqCst);
        let was_active = self
            .allowlist_active
            .swap(allowlist_active, Ordering::SeqCst);
        if was_active != allowlist_active {
            changed = true;
        }
        #[cfg(feature = "classroom")]
        let room_allow_list = self.classroom_allow_room;
        #[cfg(not(feature = "classroom"))]
        let room_allow_list = false;
        if start_card_due(
            room_allow_list,
            allowlist_block_started(
                first_policy,
                was_active,
                allowlist_active,
                allowlist_newly_started,
            ),
        ) {
            self.allowlist_warn_pending.store(true, Ordering::SeqCst);
            changed = true;
        }
        if !newly_added_blocked.is_empty() {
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
            reset_kill_failures();
            notify_wake(&self.wake);
        }
    }

    /// Backward-compatible wrapper for blocklist-only updates.
    pub fn set_apps(&self, names: Vec<String>, newly_added: Vec<String>) {
        self.set_policy(names, newly_added, vec![], false, false);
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
    let hidden_apps: HiddenApps = Arc::new(RwLock::new(HashSet::new()));
    let allowlist_active = Arc::new(AtomicBool::new(false));
    let allowlist_warn_pending = Arc::new(AtomicBool::new(false));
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
    let hidden_for_thread = hidden_apps.clone();
    let allowlist_active_for_thread = allowlist_active.clone();
    let allowlist_warn_for_thread = allowlist_warn_pending.clone();
    let pending_for_thread = pending_warning_apps.clone();
    let stop_for_thread = stop.clone();
    let wake_for_thread = wake.clone();
    let join = std::thread::spawn(move || {
        run(
            app,
            apps_for_thread,
            allowed_for_thread,
            hidden_for_thread,
            allowlist_active_for_thread,
            allowlist_warn_for_thread,
            pending_for_thread,
            stop_for_thread,
            wake_for_thread,
        )
    });
    Handle {
        apps,
        allowed_apps,
        #[cfg(feature = "classroom")]
        hidden_apps,
        allowlist_active,
        policy_seen: AtomicBool::new(false),
        #[cfg(feature = "classroom")]
        classroom_allow_room: false,
        allowlist_warn_pending,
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
    /// Countdown elapsed with user active; we SIGKILLed.
    ForceKilled,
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

/// Kills that keep failing (an app running as administrator cannot be closed
/// by a normal one) stop after a few tries instead of retrying every tick for
/// the whole block. Cleared whenever the policy changes, so a new or changed
/// block tries again.
static KILL_FAILURES: Mutex<BTreeMap<u32, u8>> = Mutex::new(BTreeMap::new());
const MAX_KILL_FAILURES: u8 = 3;

fn kill_allowed(pid: sysinfo::Pid) -> bool {
    KILL_FAILURES.lock().map_or(true, |m| {
        m.get(&pid.as_u32()).copied().unwrap_or(0) < MAX_KILL_FAILURES
    })
}

fn note_kill_failure(pid: sysinfo::Pid, name: &str) {
    let Ok(mut m) = KILL_FAILURES.lock() else {
        return;
    };
    let failures = m.entry(pid.as_u32()).or_default();
    *failures += 1;
    if *failures < MAX_KILL_FAILURES {
        log::warn!("app_watcher: SIGKILL failed for pid={pid} name='{name}' — will retry");
    } else {
        log::warn!(
            "app_watcher: giving up on pid={pid} name='{name}' after {MAX_KILL_FAILURES} failed kills (it may run as administrator); retrying when the blocks change"
        );
    }
}

fn reset_kill_failures() {
    if let Ok(mut m) = KILL_FAILURES.lock() {
        m.clear();
    }
}

#[derive(Debug)]
enum PidPhase {
    /// First sighting. Warning overlay is up; we're waiting for the
    /// user to click "Let's go!". No quit signal sent yet.
    AwaitingUserAck,
    /// User acknowledged. Polite Cmd-Q will be sent at `quit_at`.
    PreQuit { quit_at: Instant },
    /// Polite Cmd-Q has been sent. SIGKILL at `kill_at` if still alive.
    PostQuit { kill_at: Instant },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryOrigin {
    Blocklist,
    Allowlist,
}

/// Re-evaluate tracked apps against the effective policy, rather than the
/// focus space that originally enrolled them. Explicit blocks win over
/// allowed apps; otherwise ending allow mode or allowing the app cancels
/// its pending quit. This also preserves enforcement from overlapping spaces.
fn current_entry_origin(
    blocked: &[String],
    allowed: &[String],
    allowlist_on: bool,
    proc_name: &str,
    proc_exe: Option<&std::path::Path>,
) -> Option<EntryOrigin> {
    if blocked
        .iter()
        .any(|label| process_matches_blocked(label, proc_name, proc_exe))
    {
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

impl From<EntryOrigin> for WarningOrigin {
    fn from(origin: EntryOrigin) -> Self {
        match origin {
            EntryOrigin::Blocklist => WarningOrigin::Blocklist,
            EntryOrigin::Allowlist => WarningOrigin::Allowlist,
        }
    }
}

/// How the watcher enforces a matched app depending on which mode claimed it.
///
/// Blocklist mode is an explicit short list the user named, so closing/quitting
/// those apps is predictable and low-risk. Allowlist mode inverts the set to
/// "everything else in the universe", where killing risks destroying unsaved
/// work or misclassified utilities — so allow mode hides (macOS) or minimizes
/// (Windows) non-allowed apps non-destructively instead of quitting them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnforcementAction {
    Quit,
    Hide,
}

fn enforcement_action_for(origin: EntryOrigin) -> EnforcementAction {
    match origin {
        EntryOrigin::Blocklist => EnforcementAction::Quit,
        EntryOrigin::Allowlist => EnforcementAction::Hide,
    }
}

/// Whether a tracked PID in the quit state machine should stay enrolled under
/// the current effective policy. Only explicit blocklist entries use the quit
/// countdown; if a blocklist ends while an allowlist remains active, any
/// pending quit timer is cancelled and allow mode takes over via non-destructive
/// hiding.
fn should_keep_quit_entry(
    blocked: &[String],
    allowed: &[String],
    allowlist_on: bool,
    proc_name: &str,
    proc_exe: Option<&std::path::Path>,
) -> bool {
    current_entry_origin(blocked, allowed, allowlist_on, proc_name, proc_exe)
        .is_some_and(|origin| enforcement_action_for(origin) == EnforcementAction::Quit)
}

/// Whether a policy push starts an allow-mode block, arming the one-shot
/// block-start intention overlay in `sweep_allowlist`. The watcher derives it
/// from its own previous state — inactive→active — because nothing on the wire
/// ever sets `explicit`: the frontend and the disk sync both pass `false`.
/// `explicit` is still honoured so the command contract does not change.
///
/// Two deliberate choices. The first policy after `start()` is a baseline,
/// not a transition: if the app launches into an already-running allow block,
/// what is open was open before we got here (the frontend's first-sync rule,
/// see `appBlockingPreviousAppsSet` in `src/blocking-platform.js`). And
/// active→active never counts, whatever the allowed set did: the disk sync
/// pushes the same policy every 2 s, and re-arming on it would raise the
/// overlay on every sync for as long as the block runs.
/// Whether an allow-mode start raises the block-start card. A classroom room's
/// allow list never does; see `Handle::set_classroom_allow_room`.
fn start_card_due(room_allow_list: bool, allow_mode_started: bool) -> bool {
    allow_mode_started && !room_allow_list
}

fn allowlist_block_started(
    first_policy: bool,
    was_active: bool,
    now_active: bool,
    explicit: bool,
) -> bool {
    explicit || (!first_policy && !was_active && now_active)
}

/// One tick of the per-PID quit state machine, decided purely from the
/// current phase and the clock.
///
/// The side effects (polite quit, SIGKILL, warning teardown) stay with `sweep`
/// for blocklist-matched PIDs, keeping the timings assertable without a live
/// process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PidStep {
    /// Stay in the current phase; nothing to do this tick.
    Hold,
    /// PreQuit elapsed — send the polite quit, then enter PostQuit.
    RequestQuit,
    /// PostQuit grace elapsed — SIGKILL.
    ForceKill,
}

fn next_pid_step(phase: &PidPhase, now: Instant) -> PidStep {
    match phase {
        // Sit tight until the user clicks Let's go. (Or until the PID
        // disappears — handled by the dropped-pids cleanup in `sweep`.)
        PidPhase::AwaitingUserAck => PidStep::Hold,
        PidPhase::PreQuit { quit_at } => {
            if now < *quit_at {
                // Still inside the user's wrap-up window.
                PidStep::Hold
            } else {
                PidStep::RequestQuit
            }
        }
        PidPhase::PostQuit { kill_at } => {
            if now < *kill_at {
                // Polite quit dispatched; let the save sheet (if any) play out.
                PidStep::Hold
            } else {
                PidStep::ForceKill
            }
        }
    }
}

/// Sentinel PID for the allowlist block-start overlay when no non-allowed
/// apps need closing — the frontend renders intention-only copy.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const ALLOWLIST_INTENTION_PID_RAW: u32 = 0;
#[cfg(any(target_os = "macos", target_os = "windows"))]
const ALLOWLIST_INTENTION_NAME: &str = "__allowlist_intention__";

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn allowlist_intention_pid() -> sysinfo::Pid {
    sysinfo::Pid::from_u32(ALLOWLIST_INTENTION_PID_RAW)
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
    /// Allowlist block-start reminder (no apps to close). Dismissed
    /// immediately when the user clicks "Let's go!" — no PreQuit countdown.
    intention_only: bool,
}

// ---- Run loop -------------------------------------------------------------

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[allow(clippy::too_many_arguments)] // one sweep call site; splitting the
                                     // signature would only move the argument list somewhere else
fn run(
    app: Option<AppHandle>,
    apps: BlockedApps,
    allowed_apps: AllowedApps,
    hidden_apps: HiddenApps,
    allowlist_active: Arc<AtomicBool>,
    allowlist_warn_pending: Arc<AtomicBool>,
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
            &hidden_apps,
            &allowlist_active,
            &allowlist_warn_pending,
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
        let evented = evented_safety_net();
        // Named hidden apps need the same quick cadence as allow mode: without
        // it an app the classroom hides could stay up until the next slow tick.
        let hide_on = || {
            allowlist_active.load(Ordering::SeqCst)
                || hidden_apps.read().is_ok_and(|hidden| !hidden.is_empty())
        };
        let allow_on = hide_on();
        // Window events are for hiding apps. Without it a foreground change
        // has nothing to hide, and waking for each one would only re-read the
        // process list more often than the timed sweep does.
        #[cfg(target_os = "windows")]
        crate::window_events::set_listening(allow_on);
        // Likewise a Space change only matters to the full-screen cover.
        #[cfg(target_os = "macos")]
        crate::workspace_events::set_space_wakes(allow_on);
        // While the full-screen cover is up, stay on the fast cadence so it is
        // re-checked and comes down promptly.
        #[cfg(target_os = "macos")]
        let burst = if crate::allow_shield::is_shield_active() {
            allowlist_burst_remaining.max(1)
        } else {
            allowlist_burst_remaining
        };
        #[cfg(not(target_os = "macos"))]
        let burst = allowlist_burst_remaining;
        let interval = next_poll_interval(
            !entries.is_empty(),
            allowlist_warn_pending.load(Ordering::SeqCst),
            allow_on,
            burst,
            evented,
        );
        if allow_on && allowlist_burst_remaining > 0 {
            allowlist_burst_remaining -= 1;
        }
        let woken = wait_for_wake(&wake, interval);
        #[cfg(target_os = "macos")]
        let woken = woken || FOLLOW_UP_WANTED.swap(false, Ordering::SeqCst);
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
    crate::allow_shield::clear_immediately(app.as_ref());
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
    _hidden_apps: HiddenApps,
    _allowlist_active: Arc<AtomicBool>,
    _allowlist_warn_pending: Arc<AtomicBool>,
    _pending_warning_apps: PendingWarningApps,
    _stop: Arc<AtomicBool>,
    _wake: Arc<WakePair>,
) {
    // Linux has no in-process watcher; blocking apps would need a
    // distro-specific approach (e.g. cgroup freezer) — out of scope.
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[allow(clippy::too_many_arguments)] // one sweep call site; splitting the
                                     // signature would only move the argument list somewhere else
fn sweep(
    app: Option<&AppHandle>,
    apps: &BlockedApps,
    allowed_apps: &AllowedApps,
    hidden_apps: &HiddenApps,
    allowlist_active: &AtomicBool,
    allowlist_warn_pending: &AtomicBool,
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
    let hidden: Vec<String> = match hidden_apps.read() {
        Ok(g) => g.iter().cloned().collect(),
        Err(_) => return,
    };
    let allowlist_on = allowlist_active.load(Ordering::SeqCst);
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "windows")),
        allow(unused_variables)
    )]
    let hide_rule = HideRule::new(allowlist_on, &allowed, &hidden);

    // One-shot snapshot — the names in here are eligible for the
    // AwaitingUserAck warning on this sweep's first-sighting. Drained
    // so subsequent sweeps see an empty set and route mid-block app
    // launches straight to the silent Cmd-Q path.
    let pending_warn: HashSet<String> = match pending_warning_apps.lock() {
        Ok(mut p) => p.drain().collect(),
        Err(_) => HashSet::new(),
    };
    if blocked.is_empty() && !allowlist_on && hidden.is_empty() {
        #[cfg(target_os = "macos")]
        crate::allow_shield::clear_immediately(app);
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
        let keep = if entry.intention_only {
            allowlist_on && !allowed.is_empty()
        } else {
            sys.process(*pid).is_some_and(|proc_| {
                should_keep_quit_entry(
                    &blocked,
                    &allowed,
                    allowlist_on,
                    &proc_.name().to_string_lossy(),
                    proc_.exe(),
                )
            })
        };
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
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let allowlist_window_pids = if hide_rule.active() {
        Some(current_user_facing_window_pids())
    } else {
        None
    };

    // If the user clicked "Let's go!" since the last sweep, transition
    // every PID currently in `AwaitingUserAck` into `PreQuit`. Atomic
    // swap so we consume the signal exactly once.
    let user_acked = USER_ACK_PENDING.swap(false, Ordering::SeqCst);
    if user_acked {
        let mut intention_dismissed: Vec<sysinfo::Pid> = Vec::new();
        for (pid, entry) in entries.iter_mut() {
            if !matches!(entry.phase, PidPhase::AwaitingUserAck) {
                continue;
            }
            if entry.intention_only {
                intention_dismissed.push(*pid);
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
        for pid in intention_dismissed {
            if let Some(entry) = entries.remove(&pid) {
                log::info!(
                    "app_watcher: allowlist intention ack for pid={pid} name='{}'",
                    entry.matched_name
                );
                if entry.warning_raised {
                    emit_warning_hide(app, pid.as_u32(), &entry.matched_name, HideReason::Resolved);
                }
            }
        }
    }

    let mut blocklist_matched: HashSet<sysinfo::Pid> = HashSet::new();

    for (pid, proc_) in sys.processes() {
        let name = proc_.name().to_string_lossy().to_string();
        if name.is_empty() || is_protected_process(&name, *pid) {
            continue;
        }
        let proc_exe = proc_.exe();
        let matched_name = match blocked
            .iter()
            .find(|b| process_matches_blocked(b, &name, proc_exe))
        {
            Some(n) => n.clone(),
            None => continue,
        };
        still_alive.insert(*pid);
        blocklist_matched.insert(*pid);

        match entries.entry(*pid) {
            Entry::Vacant(slot) => {
                if pending_warn.contains(&matched_name) {
                    // Block-just-starting path: raise the user-ack
                    // warning and wait for the "Let's go!" click. No
                    // quit signal sent yet — the user gets a clean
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
                        intention_only: false,
                    });
                } else {
                    // Mid-block app launch — the user opened a
                    // blocked app while a block was already running,
                    // so they already saw the warning at block start
                    // (or chose to launch it knowing the consequences).
                    // Fast SIGTERM (no activation flash, no Apple
                    // Event roundtrip) + 10s grace + SIGKILL. No
                    // overlay, no banner.
                    log::info!(
                        "app_watcher: mid-block sighting pid={pid} name='{name}'; SIGTERM (no warning)"
                    );
                    request_silent_quit(*pid, &name, proc_);
                    slot.insert(PidEntry {
                        matched_name,
                        phase: PidPhase::PostQuit {
                            kill_at: now + POSTQUIT_GRACE,
                        },
                        warning_raised: false,
                        intention_only: false,
                    });
                }
            }
            Entry::Occupied(mut slot) => match next_pid_step(&slot.get().phase, now) {
                PidStep::Hold => {}
                PidStep::RequestQuit => {
                    log::info!(
                        "app_watcher: PreQuit elapsed for pid={pid} name='{name}'; sending polite quit"
                    );
                    request_graceful_quit(*pid, &name, proc_);
                    slot.get_mut().phase = PidPhase::PostQuit {
                        kill_at: now + POSTQUIT_GRACE,
                    };
                }
                PidStep::ForceKill if !kill_allowed(*pid) => {}
                PidStep::ForceKill => {
                    let matched_name = slot.get().matched_name.clone();
                    let warning_raised = slot.get().warning_raised;
                    log::info!(
                        "app_watcher: PostQuit grace elapsed for pid={pid} name='{matched_name}'; SIGKILL"
                    );
                    if proc_.kill() {
                        // Mid-block PIDs (warning_raised=false) never showed a
                        // warning; suppress the hide event for them so the
                        // panel-mode refcount stays balanced with the shows.
                        if warning_raised {
                            emit_warning_hide(
                                app,
                                pid.as_u32(),
                                &matched_name,
                                HideReason::ForceKilled,
                            );
                        }
                        slot.remove();
                        continue;
                    }
                    note_kill_failure(*pid, &name);
                    // Phase unchanged: retry on the next tick, up to MAX_KILL_FAILURES.
                }
            },
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if hide_rule.active() {
        sweep_allowlist(
            app,
            hide_rule,
            &blocklist_matched,
            allowlist_warn_pending,
            entries,
            sys,
            &mut still_alive,
            allowlist_window_pids.as_ref(),
        );
    } else {
        #[cfg(target_os = "macos")]
        crate::allow_shield::clear_immediately(app);
    }

    // Allowlist block-start uses a sentinel PID for its optional intention card,
    // not a real process — keep it off the "process is gone" cleanup path until ack.
    for (pid, entry) in entries.iter() {
        if entry.intention_only && matches!(entry.phase, PidPhase::AwaitingUserAck) {
            still_alive.insert(*pid);
        }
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
    blocklist_matched: &HashSet<sysinfo::Pid>,
    allowlist_warn_pending: &AtomicBool,
    entries: &mut HashMap<sysinfo::Pid, PidEntry>,
    sys: &mut sysinfo::System,
    still_alive: &mut HashSet<sysinfo::Pid>,
    allowlist_window_pids: Option<&HashSet<u32>>,
) {
    // The block-start card belongs to allow mode; named hidden apps have none.
    let block_start = allowlist_warn_pending.swap(false, Ordering::SeqCst);
    if block_start && rule.allow_on {
        raise_allowlist_intention_warning(app, entries);
        still_alive.insert(allowlist_intention_pid());
    }
    #[cfg(target_os = "macos")]
    crate::allow_shield::prewarm(app);
    #[cfg(target_os = "macos")]
    let fullscreen_pids = crate::window_inventory::fullscreen_window_pids();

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
    for (pid, proc_name, display_name, app_exe) in visible_regular_apps_to_hide(rule) {
        if seen_pids.insert(pid) {
            let is_front = frontmost_pid == Some(pid);
            targets.push((pid, proc_name, display_name, app_exe, is_front));
        }
    }

    let mut hid_frontmost = false;
    #[cfg(target_os = "macos")]
    let mut fullscreen_frontmost: Option<(u32, String, bool)> = None;
    let mut asked_frontmost_to_hide = false;

    for (pid, proc_name, display_name, app_exe, is_frontmost) in targets {
        if blocklist_matched.contains(&pid) || is_protected_process(&proc_name, pid) {
            continue;
        }
        // On macOS, hide a frontmost regular app immediately even before its
        // first layer-0 window finishes mapping in CGWindowList (fixes apps
        // like Safari staying open on launch until refocused). Non-frontmost
        // apps still require a mapped user-facing window.
        #[cfg(target_os = "macos")]
        let eligible = if is_frontmost {
            pid_has_regular_activation_policy(pid)
        } else {
            allowlist_entry_still_user_facing(pid, allowlist_window_pids)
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
        // Either path clearing the app spares it: allowed, exempt, or simply
        // not named. An app we cannot place is left alone rather than hidden.
        if !rule.hides(&proc_name, proc_exe.as_deref())
            || app_exe
                .as_deref()
                .is_some_and(|exe| !rule.hides(&proc_name, Some(exe)))
        {
            continue;
        }

        // Trial: with the Accessibility permission, take the app out of full
        // screen and hide it on a following sweep. Without the permission
        // this does nothing and the cover below takes over as before.
        #[cfg(target_os = "macos")]
        if leave_full_screen(pid, &proc_name, is_frontmost) {
            continue;
        }

        // A frontmost app in a native full-screen Space cannot be hidden by
        // AppKit: cover it instead. Anything else is asked to hide.
        #[cfg(target_os = "macos")]
        if is_frontmost {
            let full_screen = fullscreen_pids.contains(&pid.as_u32());
            if keep_or_start_cover(full_screen, crate::allow_shield::is_covering(pid.as_u32())) {
                let named = rule.names(&proc_name, proc_exe.as_deref())
                    || rule.names(&proc_name, app_exe.as_deref());
                fullscreen_frontmost = Some((pid.as_u32(), display_name.clone(), named));
            }
            if full_screen {
                continue;
            }
        }

        let hid = hide_allowlist_app(pid, &proc_name);
        if is_frontmost {
            asked_frontmost_to_hide = true;
            // AppKit reports NO when hiding the active app even though the hide
            // goes through, so the notice cannot wait on `hid`.
            if first_hide_notice_for(&LAST_HIDE_NOTICE_PID, pid.as_u32()) {
                if let Some(a) = app {
                    crate::allow_indicator::notify_app_hidden(a, &display_name);
                }
            }
            hid_frontmost |= hid;
        }
    }
    if !asked_frontmost_to_hide {
        LAST_HIDE_NOTICE_PID.store(0, Ordering::SeqCst);
    }

    #[cfg(target_os = "macos")]
    // Allow mode hands focus to an allowed app, since whatever macOS picks next
    // is probably hidden too. With only named apps hidden, its own pick is fine.
    if hid_frontmost && rule.allow_on {
        handoff_focus_after_hide_macos(rule.allowed, blocklist_matched, sys);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = hid_frontmost;

    #[cfg(target_os = "macos")]
    match fullscreen_frontmost {
        Some((pid, name, named)) => {
            crate::allow_shield::note_fullscreen_non_allowed(app, pid, &name, named)
        }
        None => crate::allow_shield::clear(app),
    }
}

/// The app the "hidden" notice was last shown for, 0 for none.
static LAST_HIDE_NOTICE_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// True the first time `pid` is asked to hide while it stays frontmost. An
/// app that will not hide (an elevated one on Windows, say) is asked again on
/// every sweep; saying "hidden" each time would be both noisy and untrue.
fn first_hide_notice_for(last: &std::sync::atomic::AtomicU32, pid: u32) -> bool {
    last.swap(pid, Ordering::SeqCst) != pid
}

/// Whether the frontmost non-allowed app gets the cover on this sweep.
///
/// An app that looks full screen does. So does one the cover is already up
/// for, whatever it looks like now: revealing its menu bar changes the window
/// geometry the full-screen check reads, and dropping the cover then left the
/// app usable until the next slow sweep. Such an app is still asked to hide,
/// so if it has really left full screen it goes away and the cover with it.
#[cfg(any(target_os = "macos", test))]
fn keep_or_start_cover(looks_full_screen: bool, already_covered: bool) -> bool {
    looks_full_screen || already_covered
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
        let ok: BOOL = msg_send![app, hide];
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

/// Set when a sweep asked an app to leave full screen, so the loop keeps its
/// fast cadence until the hide that follows has had a chance to land. Leaving
/// full screen raises no event that would wake the watcher by itself.
#[cfg(target_os = "macos")]
static FOLLOW_UP_WANTED: AtomicBool = AtomicBool::new(false);

/// Ask a non-allowed app that is in view to leave full screen. Returns true when
/// it was asked, in which case hiding it has to wait for a later sweep.
///
/// Failure direction: this needs the Accessibility permission. Without it
/// the app is left in full screen, where hiding does nothing, so it stays
/// usable. That is logged, and it is the reason the permission is asked for.
#[cfg(target_os = "macos")]
fn leave_full_screen(pid: sysinfo::Pid, name: &str, is_frontmost: bool) -> bool {
    use crate::accessibility::ExitFullScreen;

    static WARNED: AtomicBool = AtomicBool::new(false);
    let outcome = crate::accessibility::exit_full_screen(pid.as_u32() as i32);
    match outcome {
        ExitFullScreen::Asked(windows) => {
            log::info!(
                "app_watcher: allowlist took pid={pid} name='{name}' out of full screen ({windows} window(s))"
            );
            FOLLOW_UP_WANTED.store(true, Ordering::SeqCst);
        }
        ExitFullScreen::NotTrusted => {
            if !WARNED.swap(true, Ordering::SeqCst) {
                log::warn!(
                    "app_watcher: no Accessibility permission; a non-allowed app in full screen cannot be taken out of it and stays usable"
                );
            }
        }
        ExitFullScreen::NoneFullScreen => {
            // A hidden app reports no windows at all, so a full-screen one
            // looks like it has none. An app that is both frontmost and
            // hidden is exactly that case: hiding does not take an app off
            // its full-screen Space. Unhide it once and ask on the next
            // sweep. Once only per app, so an app that then still reports
            // nothing is hidden as usual instead of being flipped forever.
            // The app is remembered only when it really was unhidden: an
            // app seen windowed right after leaving full screen must not
            // count, or its next full-screen window would be skipped.
            if is_frontmost
                && LAST_UNHIDDEN.load(Ordering::SeqCst) != pid.as_u32()
                && unhide_if_hidden(pid)
            {
                LAST_UNHIDDEN.store(pid.as_u32(), Ordering::SeqCst);
                log::info!(
                    "app_watcher: allowlist unhid pid={pid} name='{name}' to look for a full-screen window"
                );
                FOLLOW_UP_WANTED.store(true, Ordering::SeqCst);
                return true;
            }
        }
    }
    if outcome.wait_before_hiding() {
        LAST_UNHIDDEN.store(0, Ordering::SeqCst);
    }
    outcome.wait_before_hiding()
}

/// The app most recently unhidden to look for a full-screen window.
#[cfg(target_os = "macos")]
static LAST_UNHIDDEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Unhide `pid` if AppKit says it is hidden. Returns whether it was.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn unhide_if_hidden(pid: sysinfo::Pid) -> bool {
    use cocoa::base::{id, BOOL, YES};
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    unsafe {
        let Some(class) = Class::get("NSRunningApplication") else {
            return false;
        };
        let app: id =
            msg_send![class, runningApplicationWithProcessIdentifier: pid.as_u32() as i32];
        if app.is_null() {
            return false;
        }
        let hidden: BOOL = msg_send![app, isHidden];
        if hidden != YES {
            return false;
        }
        let _: BOOL = msg_send![app, unhide];
        true
    }
}

/// After hiding the frontmost non-allowed app on macOS, hand focus to an
/// already-running allowed app (preferring one that is currently visible),
/// falling back to Finder so focus cleanly leaves the hidden app instead of
/// stranding its menu bar or staying in its full-screen Space.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn handoff_focus_after_hide_macos(
    allowed: &[String],
    blocklist_matched: &HashSet<sysinfo::Pid>,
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
            if is_self_pid(pid) || blocklist_matched.contains(&pid) {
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
            let is_allowed = process_is_allowed(allowed, &name_str, proc_exe)
                || app_path
                    .as_deref()
                    .is_some_and(|exe| process_is_allowed(allowed, &name_str, Some(exe)));
            if is_allowed {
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
fn hide_allowlist_app(pid: sysinfo::Pid, name: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_MINIMIZE};

    let target_pid = pid.as_u32();
    let mut minimized = false;
    for window in collect_user_facing_windows() {
        if window.pid == target_pid && !window.iconic {
            let _ = unsafe { ShowWindowAsync(window.hwnd, SW_MINIMIZE) };
            minimized = true;
        }
    }
    if minimized {
        log::info!("app_watcher: allowlist minimized pid={pid} name='{name}'");
    }
    minimized
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn raise_allowlist_intention_warning(
    app: Option<&AppHandle>,
    entries: &mut HashMap<sysinfo::Pid, PidEntry>,
) {
    if entries.contains_key(&allowlist_intention_pid()) {
        return;
    }
    log::info!("app_watcher: allowlist block-start; raising intention warning");
    emit_warning_show(
        app,
        ALLOWLIST_INTENTION_PID_RAW,
        ALLOWLIST_INTENTION_NAME,
        ALLOWLIST_INTENTION_NAME,
        EntryOrigin::Allowlist.into(),
        PREQUIT_DURATION.as_secs(),
    );
    entries.insert(
        allowlist_intention_pid(),
        PidEntry {
            matched_name: ALLOWLIST_INTENTION_NAME.to_string(),
            phase: PidPhase::AwaitingUserAck,
            warning_raised: true,
            intention_only: true,
        },
    );
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn frontmost_app_unless_protected(
) -> Vec<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)> {
    let Some((pid, proc_name, display_name, app_exe)) = frontmost_app_pid_and_name() else {
        return Vec::new();
    };
    if proc_name.is_empty() || is_protected_process(&proc_name, pid) {
        return Vec::new();
    }
    vec![(pid, proc_name, display_name, app_exe)]
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn visible_regular_apps_to_hide(
    rule: HideRule,
) -> Vec<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)> {
    let mut out = Vec::new();
    for (pid, proc_name, display_name, app_exe) in visible_regular_running_apps() {
        if is_protected_process(&proc_name, pid) {
            continue;
        }
        let exe_ref = app_exe.as_deref();
        if !rule.hides(&proc_name, exe_ref) {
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
fn visible_regular_running_apps() -> Vec<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)>
{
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
            // NSApplicationActivationPolicyRegular == 0
            let policy: i64 = msg_send![app, activationPolicy];
            if policy != 0 {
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

#[cfg(target_os = "windows")]
const MIN_USER_WINDOW_EDGE_PX: i32 = 80;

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
fn visible_regular_running_apps() -> Vec<(sysinfo::Pid, String, String, Option<std::path::PathBuf>)>
{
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
        if proc_name.is_empty() || is_protected_process(&proc_name, pid) {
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
    if proc_name.is_empty() || is_protected_process(&proc_name, pid) {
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

#[cfg(target_os = "macos")]
fn allowlist_entry_still_user_facing(
    pid: sysinfo::Pid,
    allowlist_window_pids: Option<&HashSet<u32>>,
) -> bool {
    let Some(window_pids) = allowlist_window_pids else {
        return false;
    };
    window_pids.contains(&pid.as_u32()) && pid_has_regular_activation_policy(pid)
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
    _hidden_apps: &HiddenApps,
    _allowlist_active: &AtomicBool,
    _allowlist_warn_pending: &AtomicBool,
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
/// Polite per-PID quit used by the enforcer as well as this watcher.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn request_graceful_quit(pid: sysinfo::Pid, name: &str, proc_: &sysinfo::Process) {
    request_graceful_quit_impl(pid, name, proc_);
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn request_graceful_quit_impl(pid: sysinfo::Pid, name: &str, proc_: &sysinfo::Process) {
    crate::commands::activate_external_process_by_pid(pid.as_u32());
    // -[NSRunningApplication terminate] sends the AppKit quit Apple
    // Event (`'aevt' 'quit'`) — the same event Cmd-Q dispatches.
    // Available without Automation TCC because we're calling the
    // OS-provided API by PID, not asking another app to run a
    // script. If the lookup fails for some reason (process gone,
    // class missing) we fall back to SIGTERM — still better than
    // SIGKILL, even if it bypasses the save sheet for the few apps
    // that do trap SIGTERM.
    use cocoa::base::{id, BOOL, YES};
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    let raw_pid: i32 = pid.as_u32() as i32;
    unsafe {
        let class = match Class::get("NSRunningApplication") {
            Some(c) => c,
            None => {
                log::warn!(
                    "app_watcher: NSRunningApplication class missing; falling back to SIGTERM for pid={pid} '{name}'"
                );
                let _ = proc_.kill_with(sysinfo::Signal::Term);
                return;
            }
        };
        let app: id = msg_send![class, runningApplicationWithProcessIdentifier: raw_pid];
        if app.is_null() {
            log::warn!(
                "app_watcher: NSRunningApplication lookup returned nil for pid={pid} '{name}'; falling back to SIGTERM"
            );
            let _ = proc_.kill_with(sysinfo::Signal::Term);
            return;
        }
        let ok: BOOL = msg_send![app, terminate];
        if ok != YES {
            log::warn!(
                "app_watcher: -[NSRunningApplication terminate] returned NO for pid={pid} '{name}'; falling back to SIGTERM"
            );
            let _ = proc_.kill_with(sysinfo::Signal::Term);
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(deprecated)] // cocoa crate; objc2 migration is separate work
fn request_graceful_quit_impl(pid: sysinfo::Pid, name: &str, _proc: &sysinfo::Process) {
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
fn request_graceful_quit(_pid: sysinfo::Pid, _name: &str, _proc: &sysinfo::Process) {}

/// Mid-block-launch fast path. The user already saw the warning when
/// the block started — opening a blocked app while the block is
/// already running is a deliberate act, so we skip the activation
/// flash + Apple-Event roundtrip that `request_graceful_quit` does and
/// just send SIGTERM directly. Modern Cocoa apps treat SIGTERM as a
/// normal exit (cleanup runs, no UI prompt). Apps that trap SIGTERM
/// still get caught by the 10-second SIGKILL grace.
///
/// On Windows there's no SIGTERM equivalent that's faster than the
/// graceful-close path; we just `proc_.kill()` directly (TerminateProcess)
/// since the user has already opted in by launching the blocked app.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn request_silent_quit(pid: sysinfo::Pid, name: &str, proc_: &sysinfo::Process) {
    log::info!("app_watcher: silent quit pid={pid} name='{name}'");
    match proc_.kill_with(sysinfo::Signal::Term) {
        Some(true) => {}
        Some(false) | None => {
            // SIGTERM dispatch failed (or unsupported, i.e. Windows).
            // Fall straight to TerminateProcess — instant kill.
            let _ = proc_.kill();
        }
    }
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
#[allow(dead_code)]
fn request_silent_quit(_pid: sysinfo::Pid, _name: &str, _proc: &sysinfo::Process) {}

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
                request_graceful_quit(pid_typed, &name, proc_);
            }
            None => log::debug!("app_watcher: polite quit skipped — pid={pid_u} not running"),
        }
    }
}

#[cfg(test)]
mod tests;

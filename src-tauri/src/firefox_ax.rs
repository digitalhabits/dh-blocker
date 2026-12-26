//! Firefox website blocking on macOS over the Accessibility API.
//!
//! The Automation watcher (`crate::web_automation`) cannot serve Firefox:
//! Firefox ships no `tab` class, so the read script does not compile. This
//! watcher is the opt-in alternative to Firefox's extension, and it differs
//! from the Automation one in ways that follow from the API rather than from
//! taste:
//!
//! - **The active tab only.** Accessibility exposes the laid-out document,
//!   not every tab, so a blocked page in a background tab is caught when the
//!   user switches to it rather than beforehand. For a blocker that is the
//!   moment that matters.
//! - **No per-browser permission.** There is one system-wide Accessibility
//!   grant instead of Automation's per-browser TCC pairs, so there is no
//!   per-browser permission state to track, and no `-1743` to recover from —
//!   only "trusted" or not.
//! - **Redirects are user-shaped.** There is no `set URL`; the address bar is
//!   driven the way a person would drive it, which is why a redirect defers
//!   while the user is typing there.
//!
//! Decisions reuse `web_automation`'s helpers verbatim — `url_is_blocked`,
//! `build_blocked_url`, `is_block_page_url`, `original_url_from_block_page` —
//! so Firefox cannot drift into blocking a different set of URLs than the
//! other browsers. Only the transport differs.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tauri::AppHandle;

use crate::block_page::{
    build_blocked_url, is_block_page_url, original_url_from_block_page, url_is_blocked,
    web_enforcement_active,
};
#[cfg(feature = "classroom")]
use crate::classroom_focus::{page_url, still_waiting, ClassFocus, FocusState};
use crate::native_host::{self, BlockInfo};

/// Same cadence as the Automation watcher: the user notices a redirect that
/// takes longer than about a second.
const TICK: Duration = Duration::from_millis(1000);

/// How often to re-nudge a Firefox whose accessibility engine has not come
/// up. The engine is instantiated lazily and the handshake is unsupported
/// (see `crate::accessibility::nudge_accessibility`), so the only recourse is
/// to ask again rather than to ask harder.
const NUDGE_INTERVAL: Duration = Duration::from_secs(5);

/// Unanswered reads before the idle restore pass backs off.
/// With nothing blocked, a tab that never answers (a new-tab page has no
/// content URL) would otherwise keep the watcher reading every tick for as
/// long as Firefox is open. An unreadable active tab says nothing about
/// parked background tabs, so keep retrying slowly until a read succeeds.
const IDLE_RESTORE_ATTEMPTS: u32 = 15;
const IDLE_RESTORE_RETRY: Duration = Duration::from_secs(15);

/// Maximum consecutive ticks (~2 s) a live block will defer while browser
/// chrome (address bar / Find bar) has focus. Long enough to avoid colliding
/// with a URL being typed right as a block fires, short enough that parking
/// the cursor in the address bar cannot keep a blocked page open. Idle
/// restores always defer.
const MAX_ADDRESS_BAR_DEFERRALS: u32 = 2;

#[derive(Default)]
struct Shared {
    enabled: bool,
    /// Last read outcome, for the diagnostics UI: the grant can be revoked
    /// mid-session and the user deserves to be told enforcement has stopped.
    status: Status,
    /// False while Firefox is on the extension (the default): the loop then
    /// waits on `wake` instead of ticking every second for nothing.
    accessibility_wanted: bool,
}

/// What the watcher can report about itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// Not selected as Firefox's blocking method.
    #[default]
    Inactive,
    /// Selected, but the Accessibility grant is missing.
    NotTrusted,
    /// Selected and granted, but Firefox is not running.
    BrowserNotRunning,
    /// Selected and granted, but the accessibility engine has not answered
    /// yet. Firefox is unenforced while this lasts.
    WaitingForEngine,
    /// Reading the active tab.
    Watching,
}

pub struct FirefoxAxHandle {
    shared: Arc<Mutex<Shared>>,
    wake: Arc<Condvar>,
}

/// Whether Firefox is on the Accessibility method. Without a data path the
/// resolver answers its own default, which is not Accessibility: Firefox then
/// stays on the extension, the same as an install that never opted in.
fn accessibility_wanted(app: &AppHandle) -> bool {
    crate::blocking_method::uses_accessibility(app, "firefox")
}

impl FirefoxAxHandle {
    /// Re-read Firefox's method and wake the loop if it is now Accessibility.
    /// `set_blocking_method` is the only writer of the methods.
    pub fn refresh_accessibility_wanted(&self, app: &AppHandle) {
        let wanted = accessibility_wanted(app);
        if let Ok(mut s) = self.shared.lock() {
            s.accessibility_wanted = wanted;
        }
        self.wake.notify_all();
    }

    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut s) = self.shared.lock() {
            s.enabled = enabled;
        }
    }

    pub fn status(&self) -> Status {
        self.shared
            .lock()
            .map(|s| s.status)
            .unwrap_or(Status::Inactive)
    }
}

/// Everything the tick touches outside itself, so the decisions can be
/// tested without a browser, a grant, or a data file — the same shape
/// `web_automation` uses.
trait FirefoxIo {
    fn active_blocks(&mut self) -> Option<Vec<BlockInfo>>;
    fn uses_accessibility(&mut self) -> bool;
    fn trusted(&mut self) -> bool;
    /// `None` when the frontmost app is unknown (workspace events missing).
    fn firefox_frontmost(&mut self) -> Option<bool>;
    fn firefox_pid(&mut self) -> Option<i32>;
    fn nudge(&mut self, pid: i32);
    fn active_tab_url(&mut self, pid: i32) -> Option<String>;
    /// `Ok(false)` means the redirect was deliberately deferred while the
    /// address bar had focus (only possible when `defer_if_address_bar` is true).
    fn redirect(&mut self, pid: i32, url: &str, defer_if_address_bar: bool)
        -> Result<bool, String>;
    /// What the class hides, and whether Focus does so in Firefox.
    #[cfg(feature = "classroom")]
    fn class_focus(&mut self) -> Option<ClassFocus> {
        None
    }
    /// Extensions do not run in private windows unless the user turns that on.
    #[cfg(feature = "classroom")]
    fn private_window(&mut self, _pid: i32) -> bool {
        false
    }
}

struct ProductionIo<'a> {
    app: &'a AppHandle,
}

impl FirefoxIo for ProductionIo<'_> {
    fn active_blocks(&mut self) -> Option<Vec<BlockInfo>> {
        let path = crate::commands::canonical_data_path(self.app)?;
        let (_domains, blocks) = native_host::derive_payload(&path);
        Some(blocks)
    }

    #[cfg(feature = "classroom")]
    fn class_focus(&mut self) -> Option<ClassFocus> {
        use crate::native_host_install::{open_class_host, BrowserTarget};
        let path = crate::commands::canonical_data_path(self.app)?;
        let class = crate::classroom_focus::class_focus(&path, "firefox")?;
        if class.state == FocusState::Missing {
            open_class_host(BrowserTarget::Firefox);
        }
        Some(class)
    }

    #[cfg(feature = "classroom")]
    fn private_window(&mut self, pid: i32) -> bool {
        crate::accessibility::window_title(pid).is_some_and(|title| is_private_title(&title))
    }

    fn uses_accessibility(&mut self) -> bool {
        crate::blocking_method::uses_accessibility(self.app, "firefox")
    }

    fn trusted(&mut self) -> bool {
        crate::accessibility::is_trusted()
    }

    fn firefox_frontmost(&mut self) -> Option<bool> {
        if !crate::workspace_events::events_active() {
            return None;
        }
        crate::workspace_events::frontmost_bundle_id()
            .map(|bid| crate::running_apps::FIREFOX.contains(&bid.as_str()))
    }

    fn firefox_pid(&mut self) -> Option<i32> {
        firefox_pid()
    }

    fn nudge(&mut self, pid: i32) {
        crate::accessibility::nudge_accessibility(pid);
    }

    fn active_tab_url(&mut self, pid: i32) -> Option<String> {
        crate::accessibility::active_tab_url(pid)
    }

    fn redirect(
        &mut self,
        pid: i32,
        url: &str,
        defer_if_address_bar: bool,
    ) -> Result<bool, String> {
        crate::accessibility::redirect_active_tab(pid, url, defer_if_address_bar)
    }
}

/// Asks Launch Services rather than walking the process table: a full
/// `sysinfo` refresh every tick was most of this watcher's idle CPU.
pub fn firefox_pid() -> Option<i32> {
    crate::running_apps::first_pid(crate::running_apps::FIREFOX)
}

/// Per-tick state that outlives one call.
struct TickState {
    /// Set while enforcement is on, so a later pause/stop/expiry still
    /// restores a tab parked on the block page. Starts true to clear
    /// leftovers from a previous session, exactly as the Automation
    /// watcher does.
    needs_restore: bool,
    last_nudge: Option<Instant>,
    /// Unanswered reads in the current idle restore pass; see
    /// `IDLE_RESTORE_ATTEMPTS`.
    idle_misses: u32,
    next_idle_read: Option<Instant>,
    /// Consecutive ticks a live block redirect was deferred for address-bar
    /// focus; capped by `MAX_ADDRESS_BAR_DEFERRALS`.
    blocked_deferrals: u32,
    /// When Focus was first found missing during a class that needs it.
    #[cfg(feature = "classroom")]
    focus_missing: Option<Instant>,
}

impl Default for TickState {
    fn default() -> Self {
        Self {
            needs_restore: true,
            last_nudge: None,
            idle_misses: 0,
            next_idle_read: None,
            blocked_deferrals: 0,
            #[cfg(feature = "classroom")]
            focus_missing: None,
        }
    }
}

/// Spawn the Firefox watcher. `block_page_url` is the `file://` base URL of
/// the bundled blocked.html, resolved by the caller just as for the
/// Automation watcher.
pub fn start(app: AppHandle, block_page_url: String) -> FirefoxAxHandle {
    let shared = Arc::new(Mutex::new(Shared {
        accessibility_wanted: accessibility_wanted(&app),
        ..Shared::default()
    }));
    let wake = Arc::new(Condvar::new());
    let shared_thread = shared.clone();
    let wake_thread = wake.clone();
    std::thread::spawn(move || {
        let mut state = TickState::default();
        loop {
            // Firefox on the extension: block until its method changes. What
            // the tick would do here is report Inactive and drop the restore
            // latch, so do both before sleeping.
            if let Ok(mut guard) = shared_thread.lock() {
                if !guard.accessibility_wanted {
                    guard.status = Status::Inactive;
                    state.needs_restore = false;
                    drop(wake_thread.wait_while(guard, |s| !s.accessibility_wanted));
                }
            }
            std::thread::sleep(TICK);
            let enabled = shared_thread.lock().map(|s| s.enabled).unwrap_or(false);
            if !enabled {
                continue;
            }
            // Displays off: nobody can see a blocked tab, and synthesising
            // keystrokes into a sleeping machine is worse than waiting.
            if crate::workspace_events::screen_asleep() {
                continue;
            }
            let mut io = ProductionIo { app: &app };
            let status = tick_with_io(&mut io, &block_page_url, &mut state, Instant::now());
            if let Ok(mut s) = shared_thread.lock() {
                s.status = status;
            }
        }
    });
    FirefoxAxHandle { shared, wake }
}

/// Firefox on a Mac ends a private window's title with " — Private Browsing",
/// "Privat browsing" in Danish. In a language that says it another way the
/// window counts as ordinary (see `classroom_focus` for what that means).
#[cfg(feature = "classroom")]
fn is_private_title(title: &str) -> bool {
    title
        .rsplit_once(" — ")
        .is_some_and(|(_, end)| end.to_lowercase().starts_with("privat"))
}

fn tick_with_io<I: FirefoxIo>(
    io: &mut I,
    block_page_url: &str,
    state: &mut TickState,
    now: Instant,
) -> Status {
    if !io.uses_accessibility() {
        // Switching Firefox back to the extension leaves the latch armed, so
        // the next pass still restores anything parked on the block page —
        // but that pass can only run while this watcher is selected. The
        // extension path does its own restoring, so dropping the latch here
        // would not strand a tab.
        state.needs_restore = false;
        return Status::Inactive;
    }
    if !io.trusted() {
        return Status::NotTrusted;
    }
    let Some(blocks) = io.active_blocks() else {
        return Status::Watching;
    };
    let blocking_active = web_enforcement_active(&blocks);
    if blocking_active {
        state.needs_restore = true;
        state.idle_misses = 0;
        state.next_idle_read = None;
    } else if !state.needs_restore {
        return Status::Watching;
    } else if io.firefox_frontmost() == Some(false) {
        // Idle restore only: a parked tab is put back the moment Firefox
        // comes to the front, which is the first time anyone can see it.
        // Until then there is nothing worth a process lookup and a tree walk.
        return Status::Watching;
    }

    // Before the back-off check: the lookup is a Launch Services query, and
    // a Firefox that quit during the back-off must report as not running
    // rather than as still waiting.
    let Some(pid) = io.firefox_pid() else {
        // A relaunched Firefox starts a fresh restore pass instead of
        // inheriting the old instance's back-off.
        state.idle_misses = 0;
        state.next_idle_read = None;
        return Status::BrowserNotRunning;
    };

    if !blocking_active && state.next_idle_read.is_some_and(|next| now < next) {
        return Status::WaitingForEngine;
    }

    let Some(url) = io.active_tab_url(pid) else {
        // No answer: either the engine is still asleep or the tab is not
        // readable. Nudge at most every NUDGE_INTERVAL and make no decision
        // — guessing here would redirect a page we never identified.
        if state
            .last_nudge
            .map(|t| now.saturating_duration_since(t) >= NUDGE_INTERVAL)
            .unwrap_or(true)
        {
            io.nudge(pid);
            state.last_nudge = Some(now);
        }
        if !blocking_active {
            state.idle_misses = state.idle_misses.saturating_add(1);
            if state.idle_misses >= IDLE_RESTORE_ATTEMPTS {
                // Fail open on this unreadable tab, but retain restoration
                // for a parked tab the user may select later.
                state.next_idle_read = Some(now + IDLE_RESTORE_RETRY);
            }
        }
        return Status::WaitingForEngine;
    };

    state.idle_misses = 0;
    state.next_idle_read = None;

    // Why this page, or the one a parked tab waits for, needs Focus first.
    #[cfg(feature = "classroom")]
    let class = io.class_focus().filter(|_| blocking_active);
    #[cfg(feature = "classroom")]
    let class_reason = class.as_ref().and_then(|class| {
        let wanted = original_url_from_block_page(&url)
            .filter(|_| is_block_page_url(&url, block_page_url))
            .unwrap_or_else(|| url.clone());
        // One more question to the browser, so only when it matters.
        let private = class.hides_on(&wanted) && io.private_window(pid);
        class.reason(&wanted, private)
    });
    #[cfg(feature = "classroom")]
    if class
        .as_ref()
        .is_some_and(|c| c.state == FocusState::Missing)
    {
        state.focus_missing.get_or_insert(now);
    } else {
        state.focus_missing = None;
    }

    // Already parked on our block page: restore when the block that put it
    // there no longer applies.
    if is_block_page_url(&url, block_page_url) {
        state.blocked_deferrals = 0;
        if let Some(original) = original_url_from_block_page(&url) {
            let restorable = !blocking_active || !url_is_blocked(&original, &blocks);
            #[cfg(feature = "classroom")]
            let restorable = restorable && class_reason.is_none();
            if restorable {
                match io.redirect(pid, &original, true) {
                    Ok(true) => state.needs_restore = false,
                    // Deferred, or failed: keep the latch armed and retry.
                    Ok(false) => {}
                    Err(e) => log::warn!("firefox_ax: restore failed: {e}"),
                }
            }
        }
        return Status::Watching;
    }

    let blocked_url = (blocking_active && url_is_blocked(&url, &blocks))
        .then(|| build_blocked_url(block_page_url, &url, &blocks));
    #[cfg(feature = "classroom")]
    let blocked_url = blocked_url.or_else(|| {
        let why = class_reason
            .filter(|why| *why != "missing" || !still_waiting(state.focus_missing, now))?;
        Some(page_url(block_page_url, &url, class.as_ref()?, why))
    });
    if let Some(blocked_url) = blocked_url {
        let defer = io.firefox_frontmost() != Some(false)
            && state.blocked_deferrals < MAX_ADDRESS_BAR_DEFERRALS;
        match io.redirect(pid, &blocked_url, defer) {
            Ok(true) => {
                state.blocked_deferrals = 0;
                log::info!("firefox_ax: redirected the active tab to the block page");
            }
            Ok(false) => {
                state.blocked_deferrals = state.blocked_deferrals.saturating_add(1);
                log::debug!(
                    "firefox_ax: redirect deferred, the address bar has focus ({}/{})",
                    state.blocked_deferrals,
                    MAX_ADDRESS_BAR_DEFERRALS
                );
            }
            Err(e) => log::warn!("firefox_ax: redirect failed: {e}"),
        }
    } else {
        state.blocked_deferrals = 0;
        if !blocking_active {
            // A full pass with nothing left to restore.
            state.needs_restore = false;
        }
    }
    Status::Watching
}

#[cfg(test)]
mod tests;

# Digital Habits: Blocker Architecture Reference (macOS, Windows, iOS)

Technical source-of-truth for how Digital Habits: Blocker works today and how earlier
versions worked. Implementation-aligned, with file references to actual
code paths.

## How this document is organized

| Section | What it covers |
|---|---|
| **[Part I — v3 (current)](#part-i--current-architecture-v3)** | Desktop runtime as shipped in v3.0+: macOS Automation blocking for Safari and Chromium browsers, extension blocking on Windows and macOS Firefox, in-process app blocking, compliance enforcer, iOS Screen Time. **Start here.** |
| **[Part II — v2 (historical)](#part-ii--v2-architecture-historical)** | v2.0–v2.4.x desktop design: every browser blocked via the Digital Habits: Focus extension (including Safari App Group bridge). Superseded on macOS by v3 Automation; Windows is still on this model. |
| **[Part III — v1 (historical)](#part-iii--v1-architecture-historical)** | v1.x privileged helper daemon, `/etc/hosts` writes, helper-owned enforcement state. Removed in v2; migration code still cleans residue on upgrade. |

### v3 desktop runtime in three lines

- **Website blocking (macOS):** Safari, Chrome, Brave, and Edge are driven by
  **Automation** (Apple Events) in `src-tauri/src/web_automation.rs` — blocked
  tabs redirect to a bundled block page (`src-tauri/blocked/`). Automation is
  the default; each of the four can be switched to the extension path instead
  (`settings.blockingMethods`, `src-tauri/src/blocking_method.rs`). **Firefox on
  macOS** still uses the **Digital Habits: Focus extension** + native-messaging host
  (`src-tauri/src/native_host.rs`). **Windows:** fresh installs use foreground address-bar UI Automation for Chrome,
  Edge, Brave and Firefox. Existing installs default to the extension + native
  host and can opt into Automation; confirmed
  native-messaging policy blocks also default Chromium browsers to Automation.
  Explicit saved choices win (see section 5.3).
- **Compliance enforcer** (`src-tauri/src/enforcer.rs`) — 5 s scan tick,
  user-configurable grace (5–300 s, default 60 s), force-quits non-compliant
  *running* browsers during active website blocks when the user has opted in.
  On macOS, Safari/Chromium compliance = Automation TCC; Firefox/Windows =
  extension profile scan (`src-tauri/src/profile_scan.rs`).
- **App blocking** runs in-process via `src-tauri/src/app_watcher.rs` (sysinfo
  poll-and-kill on both desktop OSes). **No privileged helper daemon. No
  hosts-file writes.** v1.x cleanup runs once via
  `src-tauri/src/commands/migration.rs`.

Deeper v2 migration notes lived in `browser-ext-migration/`, deleted in
5248fed; read them from git history.

---

# Part I — Current architecture (v3)

## 1) Scope and goals

This section explains the **current** runtime:

- core architecture on desktop and iOS,
- state ownership and synchronization,
- website and app enforcement pipelines,
- lifecycle flows (start, schedule, override, uninstall, v1 migration),
- override difficulty and blocklist duplication,
- diagnostics surfaces,
- cross-platform differences.

### Primary code surfaces (v3)

| Area | Files |
|---|---|
| Frontend orchestration | `src/app.js` (entry: init sequence + event wiring), `src/index.html`, `src/styles.css` |
| Frontend shared state | `src/state.js` (mutable cross-module state object), `src/tauri-api.js` (Tauri command and plugin wrappers) |
| Frontend hubs | `src/persistence.js` (load/save and platform blocking sync), `src/render.js` (render cycle + tick loop), `src/schedule-engine.js` (occurrence calculations and iOS schedule sync) |
| Frontend features | `src/blocklists.js`, `src/confirm-modals.js`, `src/schedule-editor.js`, `src/enforcement.js`, `src/onboarding.js`, `src/blocking-platform.js`, `src/settings.js`, `src/update-banner.js`, `src/theme.js`, `src/override-challenge.js`, `src/challenge-controller.js`, `src/time-inputs.js`, `src/website-input.js`, `src/apps-picker.js`, `src/modal-manager.js`, `src/focus-space-editor.js`, `src/focus-space-switch.js`, `src/when-to-block.js`, `src/allowlist-ios.js` (iOS allow-mode start gate + effective-policy resolvers), `src/custom-select.js`, `src/changelog.js` |
| Frontend leaf utilities | `src/utils.js`, `src/i18n.js`, `src/blocklist-utils.js`, `src/list-mode.js`, `src/list-presentation.js`, `src/unlock-duration.js`, `src/calendar-layout.js`, `src/ios-gesture.js`, `src/dev-internals.js` (test surface: `window.__REDDBLOCK_INTERNALS__`) |
| App data persistence | `src-tauri/src/commands/data.rs` |
| macOS Automation blocking | `src-tauri/src/web_automation.rs`, `src-tauri/src/commands/web_automation.rs` |
| macOS per-browser method (Automation default, opt-in extension) | `src-tauri/src/blocking_method.rs`, `src-tauri/src/commands/blocking_method_cmd.rs`, `src-tauri/src/app_group.rs` (Safari extension mode), `src-tauri/src/commands/safari_bridge.rs`, `src-tauri/src/safari_services.rs` |
| Windows + macOS Firefox extension host | `src-tauri/src/native_host.rs`, `src-tauri/src/native_host_install.rs` |
| Extension install hints | `src-tauri/src/extension_install.rs` |
| Browser profile / extension scan | `src-tauri/src/profile_scan.rs` |
| Compliance enforcer | `src-tauri/src/enforcer.rs`, `src-tauri/src/commands/enforcement_toggle.rs` |
| App blocking watcher | `src-tauri/src/app_watcher.rs`, `src-tauri/src/commands/app_blocking.rs` |
| v1.x migration / hosts cleanup | `src-tauri/src/commands/migration.rs` |
| Uninstall | `src-tauri/src/commands/uninstall.rs` |
| App registration / tray / startup | `src-tauri/src/lib.rs` |
| Legacy Windows watchdog diagnostics / uninstall | `src-tauri/src/watchdog.rs` |
| iOS Screen Time plugin | `tauri-plugin-screentime/` |

Frontend module conventions: mutable state shared across modules lives on the
`state` object in `src/state.js` (ES import bindings are read-only, so plain
`let`s cannot be reassigned across modules); module top level contains
declarations only — never calls into other app modules — which makes the
import cycles between hubs and features safe (all cross-module calls are
hoisted function declarations invoked at runtime). The order-sensitive
startup sequence lives in the `DOMContentLoaded` handler in `src/app.js`.
The `window.__REDDBLOCK_INTERNALS__` keys in `src/dev-internals.js` are a
contract with the in-app test scripts — never rename them.

The legacy helper and hosts-file commands are migration entry points.
Desktop blocking uses the saved app data and the in-process app watcher.

---

## 2) Runtime architecture at a glance

Three enforcement families:

- **Desktop macOS (websites):** in-process Automation watcher + optional
  Firefox extension path.
- **Desktop Windows (websites):** extension + native-messaging host by default;
  foreground UI Automation when selected or used as a confirmed policy fallback.
- **Desktop (apps):** in-process app watcher (both OSes).
- **iOS:** Screen Time plugin — no helper, no extension.

```mermaid
flowchart TD
    ui[UserInput_src_app_js] --> tauri[TauriBackend_Commands]
    tauri --> platform{Platform}
    platform -->|macOS_websites| auto[web_automation_rs]
    platform -->|macOS_Firefox| nmMac[native_host_rs]
    platform -->|Windows_websites| nmWin[native_host_rs]
    platform -->|Desktop_apps| watcher[app_watcher_rs]
    platform -->|iOS| st[ScreenTimePlugin]
    auto --> blockPage[bundled_blocked_html]
    nmMac --> extFF[Firefox_extension]
    nmWin --> extAll[Browser_extensions]
    tauri --> enforcer[enforcer_rs]
    enforcer -->|grace_force_quit| browsers[Running_browsers]
```

**Single source of truth for desktop website rules:**
`redd-block-data.json` → `native_host::derive_payload()` computes both the
legacy flat blocklist domain set and the richer per-block website metadata from
`activeBlocks`, `schedules`, and `blocklists`. Website composition matches
desktop app enforcement: blocklist domains always block, and when allowlist
website blocks are active the union of allowlisted domains is allowed while
everything else is blocked. Both the Automation watcher and the native-messaging
host re-read this file; the frontend writes it via `save_data` before starting
or editing blocks.

---

## 3) State ownership and authority model

### 3.1 App-owned state (authoritative everywhere)

Persisted via `src-tauri/src/commands/data.rs`:

- `blocklists`
- `activeBlocks`
- `schedules`
- `settings`

Important `settings` sub-state:

- `eulaAcceptedRevision`, `eulaAcceptedAt` — EULA gate
- `enforcementEnabled` — opt-in for force-closing non-compliant browsers
- `extensionGraceSeconds` — enforcer grace (5–300 s)
- `migrationRanAtVersion` — v1.x cleanup stamp

The frontend (`src/app.js`) owns UX state: rendering, challenges, pause/resume,
onboarding (EULA → "What Blocker can do" → browser setup → iOS Screen Time auth), and command dispatch.

**There is no separate helper-owned enforcement state in v3.** Schedule
evaluation for website blocking happens when backends read
`redd-block-data.json` (native host polls every 30 s for time transitions;
Automation watcher reads every 1 s tick). App blocking state lives in the
in-process watcher, driven by frontend commands.

### 3.2 Desktop app-data paths

Canonical paths — **per user, one branch, no machine-wide alternative**:

- macOS: `~/Library/Application Support/com.reddblock/redd-block-data.json`
- Windows: `%APPDATA%\com.reddblock\redd-block-data.json`

Resolved by `data.rs` (`canonical_data_path_static`, and `get_data_path` for
handle-holding callers). `native_host.rs::resolve_data_path` routes through the
same function rather than reimplementing it, so a browser-spawned host and the
app cannot disagree about which file is canonical.

Legacy per-user paths, still read as a migration fallback:

- macOS: `~/Library/Application Support/com.redd.block/redd-block-data.json`
- Windows: `%APPDATA%\com.redd.block\redd-block-data.json`

Machine-wide paths written by pre-3.x builds are now **import sources only**:

- macOS: `/var/lib/redd-block/redd-block-data.json` (v1/v2 helper era)
- Windows: `%PROGRAMDATA%\Digital Habits Blocker\redd-block-data.json` (legacy: `%PROGRAMDATA%\Fristed\...`, `%PROGRAMDATA%\ReDD Block\...`)

`import_shared_data_into_per_user` copies the first one that exists into the
account's own store, once per process, and never deletes the source — the other
accounts on the machine still need to import it too. The destination wins only
when it is *newer*: the pre-v3 per-user → shared migration copied without
deleting, so an upgrading account can hold a per-user file frozen at migration
time beside the shared file it has been editing ever since, and preferring the
local copy would silently revert the blocklist.

Why per-user: one shared file meant every account on a PC got the same
blocklist — a parent could not block a site for a child without blocking it for
themselves — and only the account that created the file could save to it:
`C:\ProgramData` lets any account add files to a subfolder but not replace or
delete another account's, and a save is an atomic rename over the existing
file. The rest read it and had their edits fail. Nothing needs cross-user
access: every reader, the browser-spawned native host included, runs inside the
signed-in user's own session.

Earlier desktop versions copied start-screen images and recordings into
`overlay-assets/<id>/` beside the data file. Settings → Manage offers to
delete these copies after confirmation. The cleanup only checks this account's
media directory. It ignores paths in saved JSON, links and shared imports.

The Microsoft Store build lists `%APPDATA%\com.reddblock` as an excluded
directory in `scripts/build-msix.ps1`, next to the native-host staging folder.
Windows can redirect a packaged app's writes under `%APPDATA%` into the
package's private folder, which the native host — unpackaged, a child of the
browser — cannot see; the exclusion guarantees the data file lands on the real
disk regardless. Verified on a sideloaded Store package with two accounts
(checklist §9b).

Legacy v1 helper state may still exist at
`/var/lib/redd-block/helper-state.json` (macOS) or
`%PROGRAMDATA%\Fristed\helper-state.json` (Windows legacy; plus `%PROGRAMDATA%\ReDD Block\helper-state.json`) until migration removes
it — it is **not** read by v3 enforcement.

### 3.3 iOS enforcement state

iOS delegates to Screen Time APIs via `tauri-plugin-screentime`. No helper,
no extension, no shared desktop data file. Schedule payloads and activity-picker
selection live in the iOS App Group used by the plugin stack.

### 3.4 EULA gate

Revision-based model in `src/onboarding.js`:

- `CURRENT_EULA_REVISION` defines the required revision
- compliant when `eulaAcceptedRevision === CURRENT_EULA_REVISION`
- local dev can force-show EULA without clearing persisted acceptance
- legacy `eulaAccepted: true` migrates to `eulaAcceptedRevision = 1`

macOS Automation (`web_automation_start`) and other post-acceptance startup
hooks run only after EULA acceptance.

---

## 4) macOS website blocking (Automation)

Implemented in `src-tauri/src/web_automation.rs`.

### 4.1 Supported browsers

| Browser | Mechanism | Extension required? |
|---|---|---|
| Safari | Apple Events (`tell application "Safari"`) | No |
| Chrome | Apple Events (`tell application "Google Chrome"`) | No |
| Brave | Apple Events (`tell application "Brave Browser"`) | No |
| Edge | Apple Events (`tell application "Microsoft Edge"`) | No |
| Firefox | Digital Habits: Focus extension + `--native-host`, or Accessibility | Yes (manual install), or an Accessibility grant |

Firefox has no usable AppleScript dictionary for tab URL control — its
auto-generated Standard Suite has no `tab` class, so a tab-URL script fails to
*compile* — and it therefore defaults to the v2 extension path. Its opt-in
alternative is Accessibility (§6.1), not Automation. Safari, Chrome, Brave and
Edge can each be opted into the extension path per browser
(`blocking_method.rs`); Automation is the default, and Accessibility is not
offered to them because Apple Events are faster, cover every tab rather than
the active one, and need no system-wide input-synthesis grant. Safari's extension mode mirrors the data file into the App Group
(`app_group.rs`), and the enforcer and profile scan follow the chosen method.

### 4.2 How blocking works

1. After EULA acceptance, `commands/web_automation.rs` starts the watcher
   (idempotent). It resolves the bundled block page:
   `<resources>/blocked/blocked.html` → `file://` URL.
2. Every **1 s** tick, for each **running** supported browser (main process
   detected via sysinfo; when NSWorkspace events are installed only the
   frontmost browser is scripted every tick, the rest every 5 s):
   - read active blocks (mode-aware `blocks[]`) from
     `native_host::derive_payload()`,
   - if no web enforcement is active, restore any tabs still parked on the
     block page,
   - otherwise, AppleScript-reads open tab URLs; a tab is redirected when its
     host matches a blocklist-mode domain, **or** when any allowlist block is
     active and the host is not in the allowed union (blocklist wins on
     overlap; `url_is_blocked` in `web_automation.rs`). Redirect sets
     `location` to the block page with the same query params the extension
     uses (`url`, `blocklist`, `mode`, etc.).
     Chromium reports the destination URL while a Leave site dialog is open.
     The watcher sends the block page with `#pending`. The page replaces this
     with `#loaded` when it runs, preserving browser history. After observing
     the loaded page, the watcher treats Back as a fresh visit on the next
     eligible scan. A return from a pending redirect retains the five-second
     Cancel delay.
   - A tab is restored through its own history, in all three watchers: it gets
     the block page once more with `back=1`, and that page goes back two steps.
     The browser often still has the page that was open, with what was written
     there. If there is nothing to go back to, the page opens the site's address.
3. All Apple Events serialize through a global mutex — concurrent osascript
   from the watcher, enforcer, and Tauri commands can deadlock macOS's
   AppleEvent manager.

### 4.3 Automation permission (TCC)

Requires entitlement `com.apple.security.automation.apple-events`
(`src-tauri/entitlements.macos.plist`). First Apple Event to each browser
surfaces the system consent dialog.

- Denied → osascript returns `-1743`; UI gets
  `web-automation://permission-needed`.
- While denied, re-probes are rate-limited (30 s idle, 5 s during an active
  block) instead of hammering every tick.
- **Launch probes** (to detect grant when the browser is closed — TCC returns
  `-600` if the target app is not running) run only on **explicit user
  actions** (`launchProbe` from Grant access / Open Automation settings),
  not on background UI polls — avoids relaunching a force-closed browser.

Commands: `web_automation_permission_status`, `request_automation_permission`,
`open_automation_settings` in `commands/web_automation.rs`.

### 4.4 Block page

Same UX as the extension block page, bundled under `src-tauri/blocked/` and
staged into the app resources at build time (`tauri.conf.json` →
`bundle.resources`). No App Group, no Safari Web Extension, no Full Disk Access
for website blocking on macOS.

```mermaid
flowchart TD
    tick[Every_1s_tick] --> running{Browser_running}
    running -->|No| skip[Skip_browser]
    running -->|Yes| blocks[derive_payload_blocks]
    blocks --> active{Web_enforcement_active}
    active -->|No| restore[Restore_tabs_on_block_page]
    active -->|Yes| script[AppleScript_read_tabs]
    script --> match{Blocklist_match_or_allowlist_active_and_host_not_allowed}
    match -->|Yes| redirect[Set_tab_to_file_block_page]
    match -->|No| done[Leave_tab]
```

---

## 5) Windows website blocking (extension + native host)

Unchanged from v2. All supported browsers (Chrome, Brave, Edge, Firefox) use
the **Digital Habits: Focus** extension.

### 5.1 Native-messaging host

The main binary doubles as the host: `redd-block --native-host` (see
`src-tauri/src/main.rs`). `native_host_install.rs` writes per-browser
manifests pointing at the installed binary.

Protocol (`native_host.rs`):

- 4-byte little-endian length + UTF-8 JSON per message
- on connect: read `redd-block-data.json`, derive website rules, push
  `{ "blocklist": [...], "blocks": [...] }`
- `blocklist` remains the legacy blocklist-only domain array; `blocks` is an
  additive contract used for richer metadata and allowlist-aware website rules
- re-push on file change (2 s mtime poll) and every 30 s (schedule time transitions)
- empty list when nothing active → extension clears blocking

### 5.2 Extension install

`extension_install.rs` can auto-install or hint on Windows where supported.
The extension performs the actual page redirect to `blocked.html` (shipped
with the extension assets, not the Automation bundle path). Both copies share
the same `blocked.js` contract: redirect URLs carry block metadata query params
(including `mode=allowlist` vs `blocklist`) so subtitle, pill, site, reason,
and countdown rows render identically on Automation and extension paths.

### 5.3 Windows UI Automation and extension selection

On a fresh install, first launch saves Automation for Chrome, Edge, Brave and
Firefox. Existing installs default to Extension. Settings exposes
Automation / Extension per installed browser in `settings.blockingMethods`,
using the same persisted selection as macOS. Missing or invalid Windows
values mean Extension unless native-messaging policy is confirmed to block
Chrome, Edge or Brave: those browsers default to Automation without the policy
popup. An explicit saved selection wins over that default; an installed
extension is not removed.
Policy read failures retain Extension; Firefox has no supported policy fallback.

- The 1 s watcher acts on the foreground window's active tab. Background
  tabs/windows are handled when brought forward; redirects happen after load.
- Without active blocks, address-bar queries only run for windows with pending
  restores. Counts (not URLs) are saved in `uia-pending-restores.json` beside
  the per-user data file, keyed by HWND and PID. A restore is confirmed on a
  later tick; closing a window prunes its entry. Manually closing individual
  parked tabs can leave conservative counts until their window closes. A
  corrupt/missing ledger cannot recover old parked tabs while no block is active.
- A hidden window receives display-power and session notifications. Screen-off,
  lock and disconnect independently suspend the worker on a condition variable;
  all must clear before its 1 s tick resumes. Dimmed screens remain active.
  Registration failure logs a warning and retains normal enforcement polling.
- Chrome/Edge use class `OmniboxViewViews`; Brave uses
  `BraveOmniboxViewViews`. Firefox requires a direct-child `nav-bar` toolbar
  with a `urlbar-input` combo box, never a matching input in page content.
- Redirect/restore decisions use `block_page`; navigation uses UIA SetValue
  then SendInput, guarded by foreground and address-bar focus checks. Shift and
  Ctrl are released before Enter, which they would turn into a new window.
- Failures allow that tick: missing controls or unparseable text cause no
  input. No broad input-box fallback exists.
- While the address bar has focus its text is never judged. A block waits two
  ticks, then acts on the last address the window showed or was sent to;
  restores wait until focus leaves.
- Text typed but never entered is not the open page. Chromium marks it by turning
  `LocationIconView` from a button into an image, and it is treated as typing;
  Firefox is judged by its page document's URL instead. If either cannot be read,
  the bar's text is used.

Automation needs no extension or permission-grant prompt on Windows. Setup
and the opt-in compliance enforcer do not require an extension for automation
browsers. Explicit Extension selection restores extension setup and policy
warnings and ensures its native host is registered. Startup no longer writes
extension-install hints. Existing extensions/host registrations are retained;
an already installed extension may continue providing additional coverage.
The UI explains that extension mode covers background tabs and blocks before
pages load. macOS retains its Apple Events permission model, and Firefox on
macOS still uses the extension. Mobile platforms have no method selector.

The custom MSIX builder runs `scripts/stage-msix-resources.ps1` to copy the
explicit `bundle.resources` mappings into the package root beside the executable.
Windows `resource_dir()` resolves that executable directory. All three block-page
assets must exist and match their source hashes before `makeappx` runs; the
optional `release/resources` copy is not sufficient. Browser access to these
files under `WindowsApps` still needs packaged-install verification.

Standalone probes passed redirect/restore on Chrome, Edge, Brave and Firefox;
these do not prove Rust app integration, schedule activation or MSIX access.

### 5.4 Windows watchdog

New installations do not create a periodic watchdog task. Defender flagged
the script-based task registration command (issue #152), and recovery after
crash/kill is an accepted omission. Existing tasks and wrappers are left alone
until uninstall; `watchdog.rs` retains diagnostics and uninstall cleanup.

Launch-at-login remains enabled. Store/MSIX packages declare a native
`windows.startupTask` in `scripts/build-msix.ps1`, enabled by default after the
first app launch and managed by Windows across package updates. Users can
disable it in Windows Startup settings. The desktop autostart registration
also remains in place. Closing the window still hides it and keeps enforcement
running; terminating the app stops its in-process enforcement until relaunch.

---

### 5.4 Pause before opening a website (macOS and Windows)

`opening_pause.rs` adds the paused sites to the rules of the three browser
watchers (Apple Events, Firefox Accessibility, Windows UI Automation) as one more
block, last in line, so a real block always wins. Nothing else sees them: not
`derive_payload`, and so not the extension, the enforcer, the start warnings or
the allow window.

1. The tab goes to the block page, whose address says `mode=pause`, and
   `blocked/pause.js` shows a countdown there. Leaving the tab starts it over.
2. When it is over, the page adds `#open=<time>` to its own address.
3. The watcher reads that, notes in `opening-pause-open.json` until when the site
   is open, and sends the tab on.
4. When that time is up, the site pauses again, also while it is in use. Its tab
   then goes back to the page as it was left, like after a block. A tab that opened
   the site during the pause gets its address: it may never have loaded.

"Not now" adds `#declined`, and the tab then stays as it is.

Browsers set to the Focus extension are not paused.

**Apps** (`app_pause.rs`) have a watcher of their own, woken by the same events as
`app_watcher`. When a paused app comes to the front, a window with that same page is
laid over its window. The watcher reads its address too. Afterwards that window goes
away. "Not now", or going on to something else, hides the app (minimises it on
Windows). After "Not now" the window says "Well done" for 2 seconds, and people are
back in the app they came from. Apps that a focus space blocks are left to `app_watcher`. In doubt the app
stays open.

Dragging that window moves the app's own window along (`app_pause/drag.rs`). On macOS
that takes the Accessibility grant; without it, neither moves.

## 6) macOS Firefox (extension path)

Firefox on macOS follows the Windows-style extension + native-messaging model:

- manifest in `~/Library/Application Support/Mozilla/NativeMessagingHosts/`
- extension installed **manually** from the Firefox Add-ons store (no auto-install)
- `profile_scan.rs` scans the Firefox profile for extension presence,
  enabled state, and private-browsing allowance
- the host-backed extension path consumes the same website allowlist semantics
  as `src-tauri/src/web_automation.rs` (blocklist wins, then allowlist union);
  only the enforcement location differs
- enforcer treats Firefox like a Windows browser (extension compliance, not
  Automation TCC) — unless Firefox is on the Accessibility method, where the
  compliance signal is the grant instead (§6.1)

### 6.1) macOS Firefox (Accessibility path, opt-in)

`src-tauri/src/accessibility.rs` + `src-tauri/src/firefox_ax.rs`. Selected per
user via `settings.blockingMethods.firefox = "accessibility"`; the extension
stays the default, so existing installs are unaffected.

- **Reads** take `AXWebArea`'s `AXURL` — the document's real URL — rather than
  the address-bar string, which is a display form with the scheme hidden,
  `www.` sometimes trimmed and IDN rendered for humans. Using the document URL avoids parsing those display-only variations.
- **The active tab only.** Accessibility exposes the laid-out document, so a
  blocked page in a background tab is caught when the user switches to it.
- **Redirects** press Firefox's "Open Location" menu item and type the URL,
  because CoreGraphics keycodes are physical positions: keycode 37 is `L` on
  QWERTY and `N` on Dvorak, where a synthesised Cmd+L would open a new window.
  Events post to the browser's pid, so Firefox is never activated. A redirect
  **defers** while the address bar has focus rather than clobbering what the
  user is typing.
- **Decisions reuse `web_automation`'s helpers verbatim** (`url_is_blocked`,
  `build_blocked_url`, `is_block_page_url`, `original_url_from_block_page`),
  so Firefox cannot drift into blocking a different set of URLs than the other
  browsers. Only the transport differs.
- **One global grant, not per-browser TCC.** It cannot be self-granted: the
  system prompt only deep-links to System Settings, so the UI polls for the
  switch being flipped.
- **The engine is instantiated lazily** and the documented handshakes are
  rejected on current builds (`AXEnhancedUserInterface` → -25208,
  `AXManualAccessibility` → -25205) while the engine comes up anyway shortly
  after the attempt. Reads therefore answer nothing for a second or two after
  Firefox launches, and **Firefox is unenforced in that window** — one reason
  the extension remains the default.
- **Failures fall closed, then escalate.** A read that returns nothing means
  "no decision", never "nothing is blocked", so an unidentified tab is left
  alone. A *missing grant* is different: it is treated as non-compliance
  (`ExtensionIssue::Accessibility`) and rides the enforcer's grace/force-quit
  path, exactly as a denied Automation grant does, rather than leaving the user
  believing Firefox is blocked while it is not.

---

## 7) Compliance enforcer

`src-tauri/src/enforcer.rs` — in-process loop, **5 s** tick (1 s while a
grace timer or browser close is in flight).

### 7.1 When it runs

The enforcer is active only when **all** of:

1. `website_blocking_active()` — `derive_payload()` returns at least one block
   with non-empty domains, blocklist **or** allowlist mode (respects pause,
   schedule windows, one-off expiry). Allowlist domains never populate the
   legacy flat domain list, so the gate reads the per-block metadata,
2. `settings.enforcementEnabled === true` — user opt-in (default **off**),
3. at least one enforced browser process is **running**.

If no website block is active, the tick is a no-op and in-flight grace timers
are cleared — a misconfigured extension outside a block is not policed.

### 7.2 Compliance signal by browser

| Platform | Browser | Compliance check |
|---|---|---|
| macOS | Safari, Chrome, Brave, Edge | Automation permission (`web_automation`); extension profile scan if switched to the extension method |
| macOS | Firefox | Extension profile scan |
| Windows | All | Extension profile scan |

On macOS, profile directories for Chromium/Safari on the Automation method are
**not** scanned during enforcement (avoids Sequoia “access data from other apps” prompts for browsers
already on the Automation path).

### 7.3 Grace and force-quit

- Grace period: `settings.extensionGraceSeconds` (default 60 s, clamped 5–300 s)
- Emits `enforcer://grace-update` with countdown; UI shows persistent banner
- On expiry: SIGTERM then SIGKILL after 10 s (`taskkill` on Windows)
- Emits `enforcer://browser-closed` when quit completes
- Issue types include `ExtensionIssue::Automation` for macOS Safari/Chromium

---

## 8) App blocking watcher

`src-tauri/src/app_watcher.rs` — in-process sysinfo poll: **2 s** idle,
**1 s** while a countdown is running. A blocked Windows app that is minimised
or only in the tray does not count, unless the window hooks failed to install.
On macOS, NSWorkspace launch/activation
events wake it instead, with a 15 s safety-net sweep.

On macOS the watcher hides a blocked app at once, in the same sweep as allow
mode (see below), and never quits it. There is no start warning: nothing is lost. Unsaved work survives, sound keeps playing, and the
app comes back once no space blocks it. macOS cannot hide an app that lives
only in the menu bar: when a block names one, it is asked to quit once and is
never forced. Helpers inside a blocked app's bundle are left alone.

On Windows a blocked app can still end up closed, so when a block starts, each
running one waits for “Let’s go!” and gets 30 s to save work. Apps opened
mid-block skip that warning.

There, `app_watcher/windows_block.rs` tracks each explicitly blocked PID.
The general `Microsoft Outlook` label matches both `olk.exe` and `OUTLOOK.EXE`.
Executable-specific rules remain independent.

1. Minimize all regular windows. Check `IsIconic` on fresh window snapshots and
   ask again every 500 ms. `minimize_attempts.rs` tracks each window by itself:
   minimizing has failed once a window is still open 3 s after its own first
   request, or has returned within one second of the latest minimize request
   ten times in a row. A late observation of minimization does not extend that second.
2. Then request a graceful `taskkill /PID` and give the app 10 s to finish
   closing. After a block-start warning, raise the app first, so that its save
   prompt is in view.
3. If that window is still open, request `taskkill /F` and check again after
   500 ms.
4. If needed, verify the process start time and call `TerminateProcess` on the
   same handle. Retry this last step every second while the rule still
   applies and a window remains accessible. Windows can deny all four steps.

Explicit access denial skips that step's wait. A successful minimize, a
tray-only process or no detectable regular window stops escalation to avoid
killing background helpers. Store-app windows belong to
`ApplicationFrameHost.exe`, so they are traced to the app through its child
`CoreWindow`. A blocked `steam.exe` also covers descendant `steamwebhelper.exe`
windows from the same installation outside `steamapps`. Other children stay
independent, including games and apps that share an installation folder
such as Word and Outlook. Untitled windows and windows with a hidden owner count here,
unlike in allow mode; borderless tool and no-activate windows (toasts) do not. Background work can continue. Foreground and
restore events wake the watcher to minimize again. Once the block ends the
user can restore the window. A process exit clears its pending work.

Protected apps (Digital Habits: Blocker itself, Finder, shell processes) are never targeted.
Schedule and manual app lists merge in the frontend, which sends
`app_blocking::set_blocked_apps` the full mode-aware
policy: `apps`, `newly_added`, `allowed_apps`, `allowlist_active`.

**Allow-mode app blocking** inverts the target set: while an allowlist with
apps is active, any visible regular app **not** on the allowed union is hidden
non-destructively (`sweep_allowlist`) rather than quit:

- **Non-destructive hide/minimize:** macOS calls `-[NSRunningApplication hide]`
  (and when the frontmost app is hidden, activates an already-running allowed
  app or Finder so focus leaves it cleanly); Windows calls
  `ShowWindowAsync(hwnd, SW_MINIMIZE)` on every visible non-iconic user-facing
  window (never `SW_HIDE`, so a crash or uninstall cannot orphan invisible
  windows). Allow mode never enrols PIDs into `PreQuit`/`PostQuit`/`SIGKILL`,
  so unsaved work and workspace state survive the session.
- **Brought back afterwards:** `app_watcher/restore.rs` remembers what the
  sweep itself hid or minimised (not what was already out of sight) and, when
  hiding ends, pauses or the watcher stops, unhides those apps on macOS
  (`-[NSRunningApplication unhide]`, which does not activate) and restores
  those windows on Windows (`SW_RESTORE`). Best effort: anything it cannot
  bring back stays hidden or minimised, one click away.
- **Blocklist wins on overlap:** if an app is also matched by an active
  blocklist, it is blocked even if the allow list names it. On Windows
  `sweep_allowlist` leaves such an app to `windows_block`; if that blocklist
  ends while allow mode stays active, a pending countdown is cancelled and
  allow mode minimises it.
- **No start warning**, on either platform: nothing is closed.
- **Every sweep hides all visible non-allowed regular apps** (not only the
  frontmost app), catching apps opened behind an allowed window. On macOS, a
  frontmost regular app is hidden immediately without waiting for
  `CGWindowListCopyWindowInfo` to map its first window, and event wakeups run a
  brief 350 ms burst (~1.4 s) before returning to `EVENTED_SAFETY_NET` (15 s)
  so apps whose window maps slightly after launch are tucked away right away.
- **Windows wakes on WinEvents, not a fast poll:** `window_events.rs` hooks
  `EVENT_SYSTEM_FOREGROUND` and `EVENT_SYSTEM_MINIMIZEEND` (the pair the v1
  helper used) and wakes the sweep, followed by the same 350 ms burst. Between
  events the sweep runs every 2 s (`WINDOW_EVENTS_SAFETY_NET`), not 15 s: the
  hooks do not report a process starting or a window shown behind the
  foreground one, so the net stays at the ordinary idle cadence. Events only
  wake the watcher while allow mode is active; outside it the timed sweep is
  unchanged. If the hooks cannot be installed the watcher polls every 350 ms
  as a fallback.
- **Failure direction and the full-screen cover (`allow_shield.rs`, macOS only):**
  `PROTECTED` apps, `ALLOW_MODE_NEVER_CLOSE` installers / disk / assistive
  utilities, and Windows `ApplicationFrameHost.exe` stay unhidden rather than
  risking system breakage. One case cannot be hidden at all: an app in a
  native macOS full-screen Space (`window_inventory::windows_in_view`). Each
  such app gets a cover (`AllowShieldPanel`), on every display and whichever
  app has focus. It shows the website block page (`blocked/blocked.html`), with
  the app in place of the site and no button.
  A cover requires a full-screen backdrop or the app's full-screen menu-bar
  window on that display. Without either marker the watcher tries to hide
  the app, even if its window fills the display. This keeps allowed windows
  above a borderless game usable.
  The cover lives in the app's own Space, so it slides away and back with it:
  `Managed | FullScreenAuxiliary`. Without `Managed`, macOS takes a floating
  panel of an app with a Dock icon out of the Space on the first slide. When
  the covered app comes to the front, Blocker activates itself once, so
  typing cannot reach the app and Spotlight still works. Nothing optional
  may stop the cover appearing: the page says less when no space can be
  named, and each sweep checks the window is really on
  screen and shows it again if not. It goes when its app quits, leaves full
  screen or is no longer blocked.
  Nothing is escalated to `SIGKILL`. Deliberately left usable: an app that
  ignores a hide request without being full screen (asked again each sweep),
  a full-screen app in the first moment after it enters full screen, and on
  Windows an elevated app, which cannot be minimised and has no cover.

Allow mode works the same on macOS and Windows; only process enumeration and
hide primitives differ. Linux has no app watcher (no-op).

Before advancing any pending warning or quit timer, the watcher rechecks the
effective app policy. Stopping or pausing a space cancels timers for apps it
no longer blocks, even while unrelated spaces remain active; overlapping
spaces that still block an app keep its timer. The warning-hide event also
removes the cancelled app from the frontend countdown banner.

macOS warning overlay uses a custom `MainPanel` NSPanel (`lib.rs`) so the
countdown can float over third-party fullscreen Spaces without stealing focus.

---

## 9) One-off blocks and schedules

### 9.1 Data model

- **One-off blocks:** `activeBlocks` in app data, with `endTime`, pause fields
- **Schedules:** `schedules` array with segments (day set, start/end time),
  linked blocklists, pause fields

### 9.2 How enforcement picks up changes

1. Frontend computes intent and calls `save_data`.
2. The frontend sends the effective app policy to the watcher.
3. Desktop enforcement reads the canonical data:
   - Automation watcher: every tick
   - Native host: on connect, 2 s file-change poll, 30 s poll
   - App watcher: on `set_blocked_apps` and each poll
   - Enforcer: every 5 s via `derive_payload`

### 9.3 Pauses and automatic resumption

The shared pause dialog chooses the duration for that confirmation, independently
of the editor: 5/10/30/60/120/240/480/1440 minutes or Never. A successful timed
pause remembers `settings.lastBreakMinutes` globally; missing/invalid preferences
start at **10 minutes**. Cancellation, failure and Never leave the last timed
choice unchanged. Legacy per-space `unlockMinutes` no longer controls this flow.
Existing pause deadlines, including 15-minute pauses, are preserved.

The existing typing challenge gates confirmation (waived for Flexible schedules
between blocks). Changing duration never resets typing. Active random-word
requirements may increase, but saving cannot lower the saved requirement or
change the method/custom text while enforcement requires friction.

`stopFocusSpaceTarget` receives the chosen duration explicitly:

- unlock > 0: a **timed pause** — `isPaused` + `pauseEndTime` on the block or
  schedule; the render tick clears it at expiry, iOS additionally registers a
  one-off DeviceActivity so expiry re-evaluates enforcement in the background.
- Never: a Manual block is **removed**; a Daily/Weekly schedule is **switched
  off** open-ended (`isPaused` with no `pauseEndTime`), which every enforcement
  layer reads as "off until turned on again".

While paused, domains/apps from that source are excluded from `derive_payload`
and app-watcher effective sets, and a schedule pause suppresses upcoming
segments until it ends. Paused cards show their return time and Resume now.
There is no end-time editor; changing challenge settings never reschedules a
confirmed pause. Turning a space back on never requires a challenge. iOS resume
registration must succeed before a timed pause commits; failure retains blocking.

### 9.3.1 Start warnings

A notification 2 minutes before a space starts or comes back on after a pause.
On macOS and Windows `start_warning.rs` compares what is on now with what is on
2 minutes from now (`derive_payload_at`), in the 2 s app-list loop, so it does
not depend on the WebView. The frontend only supplies the wording. iOS books its
notifications ahead in `StartWarnings.swift`. The Settings switch
(`startWarningsEnabled`) is shared.

### 9.4 Merge semantics

On macOS and Windows, allow-only spaces start manually. Overlapping spaces share
an absolute deadline at most 24 hours after the first start, including
pauses, sleep and restarts. Each stores the deadline so stopping one space
cannot extend another. A break through expiry leaves the space off.
On upgrade, remove allow schedules while retaining their spaces and lists.
Cap existing sessions from their original start and release expired or
invalid intervals. Fail open for allow mode when expiry cannot be established.
Ordinary blocklists keep their existing timing. On iOS, allow-only spaces
retain scheduling and unlimited manual sessions.

Effective website blocking is the union of active one-off and currently active
schedule segments. Shared domains stay blocked while any source is active.
When any **allowlist** source is active, the effective website policy becomes
allow-union-minus-blocked (concurrent allowlists union their allowed sets;
an explicitly blocked domain always wins on overlap) — same rule on both the
Automation and extension channels, and mirrored on iOS (§12.3).
`hasAnyEnforcedBlocks()` in `src/schedule-engine.js` gates override-all, uninstall prompts,
and similar UX.

---

## 10) Override architecture

Frontend challenge UX in `src/confirm-modals.js` and `src/override-challenge.js`. Clearing a block updates app data and
relies on backends to observe the file change — no helper IPC.

### 10.1 Override difficulty

Persisted on each blocklist as `overrideDifficulty`:

- `type`: `random-words` | `custom`
- `count`: a number of **words** on every platform (1–1000 desktop, 1–100 iOS; five-letter words), chosen with the "To stop early" slider; the desktop slider tops out at `settings.maxOverrideWords` (50–1000, default 300)
- `customText`: typed verbatim for `custom`

`appData.settings.overrideCountUnit === 'words'` marks a store that has been
migrated; before v3.9 desktop stored a character target and offered gibberish
and a "max difficulty" flag, all folded into word counts on load by
`migrateOverrideDifficultyToWords` (`src/override-challenge.js`).

### 10.2 Blocklist duplication

`duplicateBlocklist(id)` copies blocklist + schedule with new ids; duplicate is
never active. Naming: “X” → “X copy” → “X copy 2” …

---

## 11) Lifecycle flows

### 11.1 Startup (desktop)

1. Load canonical app data (`data.rs`)
2. Run v1 migration if needed (`migration.rs`) — hosts cleanup + legacy helper
   removal; may prompt once for admin/UAC
3. Register tray, enforcer, app watcher, native host manifests
4. macOS: start Automation watcher after EULA (`web_automation` auto-start)
5. Reconcile launch-at-login (release builds only); Windows leaves legacy watchdog tasks untouched
6. Frontend: EULA gate → browser setup (Automation rows + Firefox extension)

### 11.2 App close vs quit

Closing the window hides to tray; **does not** stop enforcer, Automation watcher,
app watcher, or native-host child processes. There is no Quit: the tray icon
has no menu, and both `RunEvent::ExitRequested` and the macOS
`applicationShouldTerminate:` hook turn every exit request into a hide
(`lib.rs`). The only exit is in-app uninstall's `std::process::exit(0)`.

**macOS Dock / menu bar:** activation policy flips between Regular (window open:
Dock + menu bar) and Accessory (hidden: tray only). Enforcer and watchers keep
running regardless.

### 11.3 Uninstall

- macOS: modern `NSFileManager.trashItemAtURL` path first; legacy script fallback
- Removes native-messaging manifests, legacy helper artifacts if present
- **Keep blocking after uninstall** removed in v2 — uninstall stops blocking
- Firefox extension on macOS may need manual removal (called out in UI)

### 11.4 v1.x migration

`migration.rs` on first launch after upgrade from v1.x:

- detect hosts markers or legacy daemon install
- one elevated script: backup hosts → strip ReDD markers → flush DNS → remove
  launchd/task + helper binary + `/var/lib/redd-block/helper-state.json` →
  stamp `migrationRanAtVersion`. It deletes the daemon-specific files only —
  `/var/lib/redd-block` itself stays, because the per-user data import still
  reads `redd-block-data.json` out of it (§3.2).
- idempotent and retryable; `migration_pending` banner if user cancels elevation

---

## 12) iOS architecture

iOS does not use Automation, extensions, or a helper daemon. Enforcement is
Apple Screen Time (FamilyControls, ManagedSettings, DeviceActivity) via
`tauri-plugin-screentime`.

### 12.1 Runtime model

- Plugin commands from `src/app.js` when `isIOS`
- Two `ManagedSettingsStore` instances: default (manual blocks) and named
  `"schedule"` (DeviceActivityMonitor extension)
- Activity picker selection and schedule payloads in iOS App Group storage
- 50-item cap per store (domains and app tokens); blocklist mode truncates,
  allow mode fails validation instead of truncating (§12.3); authorization
  required before blocking

### 12.2 Flows

- **Manual block:** authorize → plugin applies domains/apps → update activeBlocks
- **Schedules:** `DeviceActivityCenter` + monitor extension applies schedule
  store at window boundaries
- **Override:** app-side challenge only; not a system-level bypass

```mermaid
flowchart TD
    ui[UserAction_src_app_js] --> ios{isIOS}
    ios --> auth{Screen_Time_Authorized}
    auth -->|No| req[request_authorization]
    auth -->|Yes| cmd[Plugin_Command]
    req --> cmd
    cmd --> manual[ManagedSettingsStore_default]
    cmd --> sched[ManagedSettingsStore_schedule_via_monitor]
```

### 12.3 Allow-mode focus spaces (allowlists)

iOS enforces allow-mode focus spaces with Apple-native primitives: websites via
`webContent.blockedByFilter = .all(except: Set<WebDomain>)`, apps via
`shield.applicationCategories = .all(except: Set<ApplicationToken>)`. Both cap
exceptions at 50 per store.

**Effective-policy resolver.** Enforcement is derived state. Per resource type
(websites, app tokens), independently:

- No active allowlist source with items of that type → `specific-block`:
  each channel keeps its own legacy `.specific` sets (blocklist behavior,
  unchanged).
- Any active allowlist source → `all-except(allowedUnion − blockedUnion)`:
  concurrent allowlists union; an item on any active blocklist is removed from
  the exceptions (**blocklist wins on overlap**, matching desktop). An empty
  exception set is legal ("block everything of that type") and never falls back
  to blocklist mode.

The resolver exists twice, deliberately mirrored: JS
(`deriveIOSEffectiveWebsitePolicy` / `deriveIOSEffectiveAppPolicy` in
`src/allowlist-ios.js`, used for the start-time cap check; tested in
`blocking-tests.js` T55–T62)
and Swift (`IOSPolicyResolver` + `IOSWebPolicyApplier` / `IOSAppPolicyApplier`
in the shared `ScheduleData.swift`, used for enforcement).

**Two-store stacking rule.** ManagedSettings stacks restrictively — a store can
never make another store less restrictive, so two different `.all(except:)`
sets enforce their INTERSECTION. Whenever a channel applies an allowlist
policy, its exception set is therefore the **cross-channel union** of allowed
items (manual allowlist record + active allowlist schedule entries) minus
blocked items. Both writers (plugin on the default store, monitor extension on
the `"schedule"` store) call the same shared appliers after every App Group
record change; a channel with no active allowlist of its own keeps its exact
legacy `.specific` sets.

**App Group records.** The manual channel keeps blocked items
(`redd.manualBlockState`, mode nil) and allowed items
(`redd.manualAllowlistState`, mode `"allowlist"`) in separate records so
block-end/resume one-off subtract/merge math never mixes semantics. Schedule
entries carry a per-entry `mode` field.

**Hard limits, never truncation.** Blocklist mode keeps the legacy `prefix(50)`
truncation. Allowlist mode fails loudly instead — truncating an allow list
over-blocks. JS checks both caps when an allow-mode space is turned on — a
Manual start (`startManualBlock`) or a Daily/Weekly save — via
`ensureIOSAllowlistStartable` → `iosAllowlistUnionBreach`
(`src/allowlist-ios.js`), which counts the union of every source running now
plus the new space, since the cap is per store, not per space (Tier 1
T226–T229). Switching a paused space back on is checked the same way
(T235). Resuming on its own — a pause running out or a schedule window
opening — is deliberately not checked: the space resumes and the appliers
trim, rather than refusing a resume nobody is there to see. Swift double-checks the manual payload in
`startBlock` (returns `success: false`) and, as a last-resort guard, the
appliers keep a sorted 50-item prefix (over-blocking is the fail-safe
direction for a blocker).

**Category tokens are excluded from allow mode; the picker expands them
instead.** Apple's `.all(except:)` takes application tokens only; categories
cannot be exceptions. When the picker opens for an allow-mode focus space
(`mode: "allowlist"` on `show_activity_picker`), the selection is created with
`FamilyActivitySelection(includeEntireCategory: true)`, so ticking a category
returns individual tokens for every app currently in it — those are stored and
enforced; the category token itself is dropped by the plugin. This also covers
iOS auto-promoting "all apps in a category" ticks to a category token. Caveat:
the expansion is a snapshot — apps installed into that category later are NOT
allowed until re-selected. Category tokens can therefore only reach an
allow-mode start via legacy selections (or a block→allow mode switch); the
start gate then warns (OK/Cancel) and proceeds with app tokens only. In
`specific-block` mode category shields behave as before, and the block-mode
picker still returns unexpanded category tokens (expanding them would risk
Apple's silent 50-token `shield.applications` cap).

**Shield attribution.** Allowlist-blocked targets are "everything else", so no
per-target snapshot row exists. `ShieldAttributionSection.allowlistFallback`
(one per channel, earliest-started active allowlist source, marked
`isAllowlistSource`) is used when no per-target row matches; the shield then
renders "X isn't one of the apps you've allowed yourself to use." (or "ones"
for websites) under a "Focus space information:" section with the
focus-space pill and timing, mirroring the desktop allowlist block page. Explicit blocklist rows are unchanged and win per-target as before.

**Device-validation findings (2026-07-07, physical iPhone).** `.all(except:)`
exceptions are reliably honored — allowed apps open with no shield, and no
generic "Restricted" shield was observed. Known **under-blocking carve-outs**
(platform ceiling, also unshieldable in blocklist mode):

1. Apps in Settings › Screen Time › **Always Allowed** resist the category
   shield.
2. Several first-party system apps are exempt from `.all`-style shields
   (observed: Settings, Clock, Find My, Health, Wallet, Files, Magnifier,
   Fitness, Phone, Safari). The Safari leak is mitigated: the web filter still
   blocks non-allowed sites inside it.
3. Other FamilyControls-authorized Screen Time apps (observed: AppBlock, Jomo,
   Foqos) are exempt from other apps' category shields — the same mechanism
   that exempts Digital Habits: Blocker itself. Undocumented Apple behavior.

**Out of scope on iOS:** desktop-style process watching/force-quit, the
"Let's go!" warning overlay, and the diagnostics view (its data source is the
desktop `current_blocking` state and shows nothing on iOS).

---

### 12.4 Pause before opening

A countdown before chosen apps open (iOS 26.5+, where a shield's button can open
Blocker). It is not a focus space: it has its own settings, its own
`ManagedSettingsStore` (`"openingPause"`), and nothing in the app data file.

1. The chosen apps are shielded all the time. `ReddBlockShield` draws "Take a
   breath" as the shield's second button, unless a focus space blocks the app
   too: a block always wins.
2. The button goes to `ReddBlockShieldAction`, which saves which app it was and
   asks iOS to open Blocker.
3. Blocker shows the countdown, lifts the shield from that one app, and opens it.
   Leaving Blocker part way cancels it.
4. `ReddBlockMonitor` puts the shield back when the allowed time is over.

`OpeningPauseStore.reconcile` turns the saved state into shields, and any of
these processes can call it. Where it cannot be sure, the app opens: a pause
should never turn into a block. `OpeningPauseStore.swift` exists twice, in
`gen/apple/Shared` and in the plugin, and a unit test keeps the two identical.

## 13) Data paths and persistence (v3)

| Artifact | macOS | Windows | iOS |
|---|---|---|---|
| App data (canonical, per user) | `~/Library/Application Support/com.reddblock/redd-block-data.json` | `%APPDATA%\com.reddblock\redd-block-data.json` | App sandbox |
| App data (legacy per-user) | `~/Library/Application Support/com.redd.block/...` | `%APPDATA%\com.redd.block\...` | — |
| App data (pre-3.x machine-wide; import source only) | `/var/lib/redd-block/redd-block-data.json` | `%PROGRAMDATA%\Digital Habits Blocker\redd-block-data.json` (legacy: `%PROGRAMDATA%\Fristed\...`, `%PROGRAMDATA%\ReDD Block\...`) | — |
| Bundled block page | Inside `.app` Resources | Inside install dir | — |
| Native host manifests | `~/Library/Application Support/<vendor>/NativeMessagingHosts/` | `HKCU\Software\<vendor>\...\NativeMessagingHosts\` | — |
| Legacy helper state (v1 residue) | `/var/lib/redd-block/helper-state.json` | `%PROGRAMDATA%\ReDD Block\helper-state.json` | — |
| Legacy hosts backup (v1 residue) | `/etc/hosts.redd-backup` | `...\etc\hosts.redd-backup` | — |

---

## 14) Diagnostics

`openDiagnosticsModal()` in `src/settings.js` → backend diagnostics commands in
`src-tauri/src/commands/diagnostics.rs`.

Desktop surfaces include:

- app version, build mode, operating system and architecture
- Automation permission status per browser (macOS)
- extension scan summary (Firefox on macOS; all browsers on Windows)
- current enforcement snapshot (`current_blocking`): per-block breakdown with
  mode, plus allowlist state (`allowlist_active`, allowed website/app unions)
- legacy migration residue and completion status
- relevant paths and logs

---

## 15) Safety mechanisms (v3)

- Protected domain filtering in frontend (`PROTECTED_DOMAINS`) and payload derivation
- Protected app filtering in app watcher
- Apple Event serialization mutex (macOS Automation)
- osascript timeout (8 s) so consent dialogs cannot block the watcher indefinitely
- Enforcer gated on active website blocks + explicit user opt-in
- Enforcer scans only **running** browsers
- v1 migration: hosts backup + validation before strip
- Localhost validity checks in migration scripts

---

## 16) Known constraints (v3)

- Automation requires per-browser grant; denied grant blocks redirects until fixed
- TCC cannot report Automation grant for a **closed** browser without launching it
- Browser cache may delay visible redirect after a block starts
- Firefox on macOS is manual-install only
- Schedule boundary effects are tick-bounded (1 s Automation, 30 s native host, 5 s enforcer)
- `tauri dev` does not rewrite launch-at-login (release builds only)
- iOS behavior must not be reasoned about through the desktop Automation/extension model
- Windows native host and Automation watcher share one canonical data file — path must remain stable

---

# Part II — v2 architecture (historical)

> **Status:** Superseded on **macOS** by v3 Automation (v3.0+). **Windows**
> still matches this model. Kept for upgrade context and git archaeology.

v2 (v2.0 – v2.4.x) replaced the v1 helper daemon with an **extension-first**
desktop design: no `/etc/hosts` writes, no privileged helper process, no admin
prompt at install (except one-time v1 cleanup).

## What v2 did

| Concern | v2 approach |
|---|---|
| Website blocking | Digital Habits: Focus extension in **every** supported browser |
| Chromium / Firefox transport | Native messaging — same binary as `--native-host` |
| Safari transport | App Group container (`group.com.reddblock.shared`) + bundled Safari Web Extension + `SafariWebExtensionHandler.swift` |
| Safari compliance | 15 s extension heartbeat into App Group; `profile_scan` + enforcer |
| App blocking | In-process `app_watcher.rs` (same as v3) |
| Enforcer | Extension scan for **all** browsers on both OSes |
| macOS FDA | Required for reliable Safari/extension profile reads in some builds |
| Data model | Same `redd-block-data.json` — upgrades preserve blocklists/schedules |

## v2 module map (removed or narrowed in v3)

```
Digital Habits: Blocker app (Tauri)
 ├─ native_host.rs          ─ stdio host (Chromium/Firefox; Windows all)
 ├─ app_group.rs             ─ Safari App Group bridge [opt-in Safari extension mode only in v3]
 ├─ redd-focus-web/         ─ vendored Safari extension bundle [REMOVED in v3]
 ├─ profile_scan.rs          ─ extension state from disk
 ├─ enforcer.rs              ─ force-quit non-compliant browsers
 ├─ app_watcher.rs           ─ app blocking
 └─ commands/migration.rs    ─ v1 cleanup [still present]
```

## v2 communication transports

| Browser | Transport |
|---|---|
| Chrome, Brave, Edge | Native messaging (stdio) |
| Firefox | Native messaging (stdio) |
| Safari (macOS) | App Group shared volume + Web Extension handler |

## What v3 changed on macOS

| v2 | v3 |
|---|---|
| Safari + Chromium need Digital Habits: Focus extension | Safari + Chromium use Automation by default; extension is a per-browser opt-in |
| Safari App Group + heartbeat | Heartbeat removed; App Group mirror only when Safari is on the extension method |
| Bundled Safari extension build pipeline | Removed; block page bundled in `src-tauri/blocked/` |
| Full Disk Access for profile scans | Not required for Safari/Chromium website blocking |
| Enforcer scans all browser profiles | Enforcer scans Firefox profile only; Safari/Chromium use Automation TCC |
| Firefox auto-install hints on macOS | Manual install only |

Windows and macOS Firefox in v3 still match the v2 extension column.

Further detail: `V2_OVERVIEW.md`, `MIGRATION_PLAN.md` and
`SAFARI_COMPLIANCE.md` under `browser-ext-migration/` in git history (the
directory was deleted in 5248fed).

---

# Part III — v1 architecture (historical)

> **Status:** Removed in v2. No v3 runtime code talks to the helper daemon.
> `commands/migration.rs` and macOS `.pkg` / Windows installer scripts may
> still **delete** leftover v1 artifacts on disk. The `helper-daemon/` source
> tree is no longer in the repository.

v1.x (through v1.1.x) used a **privileged helper daemon** separate from the
Tauri UI. The helper owned enforcement state, wrote the system **hosts file**
for website blocking, and ran platform-specific app watchers.

## v1 runtime at a glance

```mermaid
flowchart TD
    ui[AppFrontend] --> tauri[Tauri_Commands_helper_rs]
    tauri --> ipc[IPC_to_Helper]
    ipc --> daemon[HelperDaemon]
    daemon --> hosts[etc_hosts_writes]
    daemon --> appWatch[AppWatcher_AppleScript_or_WinEventHook]
```

- **Desktop enforcement authority:** helper (`helper-state.json`)
- **App authority:** `redd-block-data.json` (UX + intent)
- **Website blocking:** DNS-level via `/etc/hosts` (macOS) or Windows hosts
- **Install:** required admin/UAC for helper registration

Primary historical code lived in `helper-daemon/src/main.rs` and
`src-tauri/src/commands/helper.rs`.

## v1 helper internals

Core constants in the helper:

- hosts markers:
  - `# === BEGIN REDD BLOCK (reddfocus.org) ===`
  - `# === END REDD BLOCK (reddfocus.org) ===`
- hosts path:
  - macOS: `/etc/hosts`
  - Windows: `C:\Windows\System32\drivers\etc\hosts`
- IPC commands: `start-block`, `clear-block`, `set-schedules`,
  `set-blocked-apps`, `set-keep-blocking-on-uninstall`, `restore-hosts`,
  `uninstall`, `ping`, `get-version`, `get-status`

### Website blocking pipeline (v1)

1. App computed desired blocked domains
2. Tauri sent JSON IPC to helper
3. Helper updated `manual_blocks` / schedule state in `helper-state.json`
4. Helper `sync_hosts_file()` merged manual + schedule domains
5. Helper wrote hosts (with backup/rollback safety) and flushed DNS

```mermaid
flowchart TD
    intent[UI_BlockingIntent] --> ready{Helper_Ready}
    ready -->|Yes| ipc[Tauri_IPC]
    ipc --> merge[ResolveEffectiveDomains]
    merge --> write[write_hosts_file]
    write --> dns[flush_dns_cache]
```

**Hosts safety (v1):** backup at `hosts.redd-backup`, refuse writes missing
`localhost`, protected-domain filter, replace-not-append section semantics.

### App blocking (v1)

Helper-owned watcher:

- **macOS:** AppleScript `NSWorkspace` notifications + periodic foreground check
- **Windows:** `SetWinEventHook` on foreground/minimize events → force-minimize

Schedule app activation evaluated in helper every **30 s**; manual app state
persisted helper-side.

### v1 helper-owned state

`/var/lib/redd-block/helper-state.json` (macOS) or
`%PROGRAMDATA%\ReDD Block\helper-state.json` (Windows legacy path):

- `manual_blocks`, `blocked_apps`, `schedules`, `keepBlockingOnUninstall`

Pause fields synced from app → helper; helper excluded paused sources from
effective hosts/app sets.

### v1 lifecycle

- **App close:** helper kept running (expiry loop, schedule evaluator, watcher)
- **App uninstall:** helper `app_existence_checker()` (5 min) could self-remove
  depending on `keepBlockingOnUninstall` and active rules
- **Keep blocking after uninstall:** user preference (removed in v2)

### v1 → v2 → v3 migration chain

| Transition | What happened |
|---|---|
| v1 → v2 | Drop helper + hosts; move website blocking to extensions; in-process app watcher; one-time elevated cleanup |
| v2 → v3 (macOS) | Drop Safari App Group extension path for Safari/Chromium; add Automation watcher; Firefox unchanged |
| Any upgrade from v1 | `migration.rs` still strips hosts markers and removes daemon if detected |

---

## Document maintenance

When changing enforcement architecture:

1. Update **Part I** first — it describes what ships today.
2. Move replaced designs into **Part II** or **Part III** rather than deleting history.
3. Keep file paths and tick intervals aligned with code comments at the top of
   each module (`web_automation.rs`, `enforcer.rs`, `app_watcher.rs`, etc.).

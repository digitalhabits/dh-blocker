# Digital Habits: Blocker Pre-Release Test Checklist

## Before Each Release

Run this checklist before publishing a new version. Use a test blocklist with safe, non-critical sites.  
For iOS builds, run **section 14 (iOS-Specific)** on a physical device.

**Platform notes (v3):**
- **macOS Safari/Chrome/Brave/Edge:** website blocking via **Automation** (no extension).
- **macOS Firefox + all Windows browsers:** Digital Habits: Focus **extension** + native messaging.
- **No helper daemon, no hosts-file writes** for blocking (v1 cleanup may still strip old markers once).

---

## 1. Automated Tests

- [ ] Start app in dev mode: `pnpm dev`
- [ ] Run Tier 1: **Cmd+Shift+T** (Mac) / **Ctrl+Shift+T** (Windows), or `runBlockingTests()`
- [ ] Run Tier 2 `core`: `runIntegrationTests('core')`
- [ ] If the release touches pause/schedule, overlap/clear, or app-blocking command paths, also run Tier 2 `full`
- [ ] Treat Tier 2 **hosts assertions (A1, C1, …) as legacy** — passing Tier 2 does not prove website blocking on v3
- [ ] Verify automated tests pass; fix regressions before proceeding

---

## 2. One-Off Blocks

### Basic Flow
- [ ] Create blocklist with 2 websites (e.g., example.com, test.com)
- [ ] Start a 2-minute one-off block
- [ ] **macOS (Safari/Chrome/Brave/Edge):** verify blocked URLs redirect to bundled block page
- [ ] **macOS Firefox / Windows:** verify blocked URLs redirect to extension block page
- [ ] If blocklist includes apps, verify warning and platform enforcement (§11), then check the app is usable after the block.
- [ ] Wait for expiration
- [ ] Verify sites are unblocked

### Cross-Midnight Block
- [ ] Start a block late at night that crosses midnight
- [ ] Verify block continues after midnight
- [ ] Verify correct "time left" display

### Pause / Resume (One-Off)
- [ ] Start a 10-minute one-off block; confirm sites are blocked
- [ ] Pause from block card/calendar → sites become unblocked while paused
- [ ] App blocking for that blocklist disabled while paused (if apps in list)
- [ ] UI shows paused state and resume countdown
- [ ] Resume before pause expiry → sites blocked again immediately
- [ ] Pause again; let pause expire naturally → block auto-resumes
- [ ] Final block end time still works after pause cycle

---

## 3. Scheduled Blocks

### Basic Schedule
- [ ] Create schedule starting in ~2 minutes → badge "In X mins"
- [ ] Wait for segment → sites blocked (and apps if in blocklist)
- [ ] Badge shows "X min left"
- [ ] Wait for segment end → sites unblocked

### Cross-Midnight Schedule
- [ ] Segment e.g. 23:00 → 02:00; verify time-left at both ends

### Pause / Resume (Schedule)
- [ ] Active schedule: pause → sites unblocked; resume → blocking returns if still in segment
- [ ] Pause until expiry → schedule auto-resumes; next segment/day still works

### Pause While Schedule Is Inactive
- [ ] Schedule with next segment in ~5 min, not active yet
- [ ] Pause shorter than gap → segment activates after pause ends
- [ ] Pause overlapping segment start → activation suppressed until resume

---

## 4. Overlap Scenarios

### Shared Domains and Apps
- [ ] Blocklists A and B share a domain (and optionally an app)
- [ ] Start both; stop A → shared domain still blocked by B

### One-off + Schedule (Same Blocklist)
- [ ] One-off + schedule on same list; override one-off → schedule still blocks
- [ ] Override schedule → sites unblocked

---

## 5. Blocklist Management

(Duplication flows — same as before: name derivation, override copy, schedule copy, scoped clear.)

- [ ] Duplicate one-off blocklist → derived name, same settings, not auto-started, scoped clear works
- [ ] Duplicate scheduled blocklist → full schedule copied, runs across segments, scoped clear works

---

## 6. Override Functionality

- [ ] Max difficulty UI: lock count, restore on uncheck
- [ ] Single-block override with challenge → block cleared
- [ ] Override All uses hardest challenge; clears all active blocks/schedules; blocklists remain

---

## 7. Edge Cases

- [ ] Block at exact time schedule ends → no gap
- [ ] Close/reopen app during active block → block persists
- [ ] Pause, close app, reopen → paused state preserved
- [ ] Override All during paused block → block cleared correctly

---

## 8. Advanced Settings

### Diagnostics
- [ ] Settings → Diagnostics opens without error
- [ ] **macOS:** Automation permission status per browser (Safari, Chrome, Brave, Edge)
- [ ] **macOS Firefox / Windows:** extension installed / enabled / private-browsing status per browser
- [ ] **Windows only:** native-messaging manifest paths listed and present on disk
- [ ] Copy to clipboard works

### Still Not Working
- [ ] Support modal opens/closes without closing Settings underneath

### Data / Reinstall
- [ ] Blocklists persist across close/reopen
- [ ] Reinstall (if tested): data restores from canonical shared path when applicable

---

## 9. First-Launch Upgrade Migration (from v1.x)

Test on a profile with v1 residue (or simulated hosts markers + legacy launchd plist).

- [ ] Launch → admin/UAC prompt to remove legacy daemon (user can cancel → retry banner)
- [ ] After success: hosts markers gone, legacy plist/binary cleaned, `migrationRanAtVersion` stamped
- [ ] **Windows:** native-messaging manifests written for Chromium/Firefox
- [ ] **macOS:** Chromium native-messaging manifests **not** auto-written (Automation path); Firefox manual
- [ ] Relaunch → idempotent, no re-prompt

---

## 9b. Per-User Data Migration (shared machine)

App data used to be one machine-wide file, so on a shared PC the whole
family got one blocklist and only the account that created the file could
write it. No automated layer covers this: it needs two real accounts on one
machine. Do steps 1–5 on Windows, then 6 on macOS.

Requires two local accounts, A and B, both of which have launched the app.
**B must run the Microsoft Store package** — sideload the `.msix` from
`pnpm build:win-store` with `scripts/sign-msix-dev.ps1 -Install` (its dev
signature gives it a different identity from the Store listing, so uninstall
the Store copy as B first). Almost every Windows user is on the Store, and a
Store app's writes under `%APPDATA%` are redirected into the package's private
folder unless `build-msix.ps1` excludes the directory; the native host runs
outside the package and would never see the file.

- [ ] 1. **Reproduce first, on the currently released build.** As A, set a
      blocklist. Log in as B: B sees A's list, and B's edits fail to persist.
- [ ] 2. Upgrade to the new build and launch as A → A's list survives, and now
      lives in `%APPDATA%\com.reddblock\redd-block-data.json`
- [ ] 3. Log in as B → B has **a copy of the rules already being enforced on
      them**, not an empty list. (Importing for the non-owning account is
      deliberate: skipping would silently unblock B.)
- [ ] 4. Edit B's list → A's is unchanged; edit A's → B's is unchanged. Both
      accounts can now actually save.
- [ ] 5. In each account, confirm a blocked domain is still blocked in a
      browser, and that the native host resolved the same per-user file the app
      writes (`native-host.log` sits next to it). As B, also confirm the file
      is on the real disk at `%APPDATA%\com.reddblock\redd-block-data.json` and
      not only under `%LOCALAPPDATA%\Packages\<package>\LocalCache\Roaming\`
- [ ] 6. Repeat 2–4 on macOS, including one machine that still has
      `/var/lib/redd-block/redd-block-data.json`, to cover the v1.x import path
- [ ] 7. `%PROGRAMDATA%` / `/var/lib/redd-block` copies are **left in place** —
      accounts that have not upgraded yet still need to import them

---

## 10. Website Blocking Compliance & Enforcer

Requires `settings.enforcementEnabled` (opt-in in extension/setup dialog). Grace period defaults to 60 s (user-configurable 5–300 s); **same duration for first and repeat offenses**.

### macOS — Safari, Chrome, Brave, Edge (Automation)

- [ ] Setup row shows per-browser Automation status
- [ ] Revoke Automation for browser X in System Settings → during active block, grace banner appears
- [ ] Re-grant before timer expires → banner clears, browser stays open
- [ ] Let timer expire → browser force-quit; `enforcer://browser-closed` event
- [ ] Start block → navigate to blocked domain → redirect to bundled `blocked.html` within ~1 s
- [ ] **Allowlist (Automation):** start allowlist with `github.com` only → open `reddit.com` → bundled `blocked.html` subtitle says site is not on your current allowlist; pill/countdown/source rows still populate from block metadata

### macOS Firefox / Windows (extension)

- [ ] Missing/disabled extension or private-browsing not allowed → setup/compliance banner
- [ ] During active block with enforcement on: disable extension → grace countdown → force-quit at expiry
- [ ] Re-enable before expiry → grace clears
- [ ] Navigate to blocked domain → extension `blocked.html` with metadata
- [ ] **Allowlist (extension):** start allowlist with `github.com` only → open `reddit.com` → extension `blocked.html` shows the same allowlist subtitle, pill, site row, reason, and countdown as Automation (via `mode=allowlist` query param)

### Native messaging (Windows + macOS Firefox)
- [ ] Block active → blocked domain redirects in browser
- [ ] Native host spawned on demand (check logs if available)

---

## 11. App Watcher (in-process, desktop)

- [ ] Windows — start with a disposable blocked app open. Verify "Let's go!" and the full 30 s save period. A mid-block launch skips both.
- [ ] macOS — verify the app is hidden as soon as the block starts, without a warning, and keeps running with its unsaved text. A mid-block launch is hidden at once. A full-screen app gets the cover. Stop the block and check the app comes back without taking focus.
- [ ] Windows — check normal Character Map stays alive and minimizes. Restore it and check it minimizes again. Pause the rule and confirm it stays restored.
- [ ] Windows — run Blocker normally and launch a fresh Character Map as administrator. Confirm elevation. If minimization is denied, check graceful taskkill, forced taskkill after 10 s and direct termination after another 500 ms if needed. Verify actual exit. Explicit access denial can shorten a wait.
- [ ] Windows — block a Store app by typing `CalculatorApp.exe` in the picker. Verify Calculator minimizes at block start, on restore and on a mid-block launch, and that another open Store app (e.g. Settings) is untouched.
- [ ] Windows — block Steam from the app picker. Verify its window minimizes at block start, on restore and on a mid-block launch, and that a game started from it is untouched.
- [ ] Windows — verify a Microsoft Outlook rule covers both new and classic Outlook. Test only with saved work.
- [ ] End block → app usable again
- [ ] **No** persistent `osascript` NSWorkspace subprocess (v3 uses sysinfo poll in-process)

### Window geometry around the warning (no automated layer covers this)

- [ ] **[windows]** Maximize the window, then open Settings, and alt-tab away
      and click back → the window stays maximized and the title-bar button
      still shows Restore (the shell reconcile must not re-apply size limits
      when no warning expanded the window)
- [ ] After a real "Let's go!" warning is acknowledged, the window returns to
      the size and position it had before the warning — including when it was
      maximized beforehand

---

## 12. macOS Automation Setup

- [ ] Fresh user or revoked Automation: setup rows show "Grant access" / "Show me how"
- [ ] Grant access → macOS Automation consent for that **browser** (not generic System Events)
- [ ] Open Automation settings → System Settings → Privacy & Security → Automation
- [ ] Launch probe does **not** relaunch force-closed browser on background UI refresh (only on explicit Grant)

---

## 13. Persistence: Hide-on-Close + Launch-at-Login (macOS)

Run `bash scripts/ci/test-macos-package-agent.sh` in a Mac GUI session for a disposable launchd restart and bundle-swap check. For release acceptance, upgrade the signed package with two GUI users logged in, then uninstall and confirm the app stays closed in both sessions.

- [ ] ⌘W / red close → window hides, tray remains
- [ ] Tray click reopens window; Dock icon follows Regular/Accessory policy
- [ ] Tray Quit fully exits
- [ ] Launch at login (release build): agent registered; survives logout/login when enabled

---

## 14. iOS-Specific (Physical Device Only)

Screen Time APIs — no hosts file, helper, or browser extension.

(Cover permissions, one-off/schedule blocks, pause/resume, overlap, override, app blocking — same behavioral intent as desktop sections 2–7 where applicable.)

- [ ] Screen Time authorization on first block
- [ ] One-off and schedule blocking for websites/apps
- [ ] Pause/resume and override flows
- [ ] No desktop-only settings (Clean hosts, helper lifecycle)

### 14.0 Screen Time picker cannot loosen a running block

Only a real `FamilyActivityPicker` can cover this — no automated tier can drive
the native sheet. Block-mode focus space, with a block or committed schedule
currently running:

- [ ] Edit → Browse → deselect a blocked app → Done: the app is still listed,
      and still blocked after Save
- [ ] Edit → Browse → deselect *everything* → Done: the selection returns to
      what was saved, not empty
- [ ] Edit → Browse → add an app → Done: the addition sticks (tightening stays
      free) and enforces after Save
- [ ] Pause the block first → Browse → deselect: the removal now goes through
- [ ] While paused, deselect → Done, then let the pause expire before Save: the
      persisted selection is restored instead of loosening the resumed block
- [ ] After enforcement resumes, undo a picker merge and Save: the persisted
      selection still remains the floor
- [ ] No block or schedule running → Browse → deselect: removal goes through

### 14.1 iOS allowlist matrix (Allow-mode focus spaces)

Prereqs: physical device, Screen Time authorized, note any other authorized
Screen Time apps and Settings › Screen Time › Always Allowed contents first
(both are known enforcement carve-outs — see architecture.md §12.3).

- [ ] Websites-only allowlist: allowed sites load, all other sites shielded (manual block)
- [ ] Apps-only allowlist: allowed apps open (no shield, not even a generic "Restricted" one), other apps shielded, websites unaffected
- [ ] Mixed allowlist (websites + Screen Time apps): both resource types enforce
- [ ] Two concurrent allowlists: allowed sets union (both spaces' items usable)
- [ ] Allowlist + blocklist overlap (domain): overlapping domain blocked, rest of allowlist intact
- [ ] Allowlist + blocklist overlap (app token): overlapping app shielded (blocklist wins)
- [ ] Manual allowlist ends via one-off with app fully closed: enforcement lifts
- [ ] Allowlist schedule segment starts/ends with app fully closed: enforcement flips at boundaries
- [ ] Pause → resume (manual and schedule): free during pause, allowlist (not blocklist) semantics return on resume
- [ ] Stop-all clears both stores: no stuck shields or web filter afterwards
- [ ] Shield copy on allowlist-blocked app: "isn't one of the apps you've allowed yourself to use" + "Focus space information:" + focus-space pill + timing line
- [ ] Shield copy on allowlist-blocked site: "isn't one of the ones you've allowed yourself to use" + "Focus space information:" + focus-space pill + timing line
- [ ] Explicit-blocklist shield copy unchanged (regression)
- [ ] >50 allowed websites: start fails with the domain-limit alert, no enforcement
- [ ] >50 allowed apps: start fails with the app-limit alert, no enforcement
- [ ] Allow-mode picker shows the category-expansion footnote; ticking a category returns its member apps as individual app tokens and stores no category token (chip shows "N apps selected", N = member count)
- [ ] Allow-mode start with a picker-expanded category: member apps stay usable, everything else shielded; no categories dialog
- [ ] Legacy allow-mode selection with category tokens alongside apps: "App categories are not supported" dialog with Cancel/OK — OK starts with app tokens only, Cancel aborts the start
- [ ] Allowlist with only unenforceable apps (desktop names / legacy categories-only): websites-only confirm dialog; decline aborts
- [ ] Card "Allows {n}" / "Blocks {n}" counts every Screen Time app individually (block mode: each category still counts as 1)
- [ ] Always Allowed app behavior recorded (expected: resists the shield)
- [ ] Fresh-install upgrade with pre-existing shield snapshot data: shield extension renders without crashing
- [ ] Save/edit/duplicate/import round-trips keep Allow mode; card shows "Allows N"

### 14.2 Screen Time token refresh (iOS 26.5+)

Apple only exposes token refresh and expiry notifications from iOS 26.5. Use a
physical device on 26.5 or later and keep a second iOS 16–26.4 device/simulator
for the availability-guard check.

- [ ] Existing picker selections survive app relaunch and still shield the same apps
- [ ] Existing manual and scheduled app/category blocks still enforce after startup refresh
- [ ] A schedule transition with the app closed refreshes tokens before applying shields
- [ ] Corrupt one saved token in a development build: the focus space stays visible,
      is marked for reselection, and cannot start a new block/schedule silently
- [ ] Re-select in `FamilyActivityPicker`: the reselection marker clears and enforcement resumes
- [ ] On iOS 16–26.4, startup and schedule transitions remain unchanged (no unavailable-API crash)

### 14.3 Timed automatic resume (physical device only)

- [ ] On a physical device, verify 10-minute re-enable for a manual block and
      an active recurring schedule while the app is backgrounded.
- [ ] Repeat both cases at 24 hours; without reopening the app before the
      deadline, verify next-day blocking resumes.
- [ ] Test deadlines just before and after midnight; verify the intended date.
      With overlapping schedules, verify the other space remains enforced.
- [ ] Change a pending restart deadline and verify only the new deadline wins.
- [ ] Suspend or terminate the app and record callback delivery while the
      device is used. Apple documents this boundary in
      [DeviceActivitySchedule.nextInterval](https://developer.apple.com/documentation/deviceactivity/deviceactivityschedule/nextinterval): sleeping through the entire 15-minute window can miss callbacks.
- [ ] Force native registration failure in a development build; verify the
      running space stays blocked and the retry error is shown. Foundation and
      Tier 1 tests do not cover device callback delivery.

### 14.4 Pre-start notifications (start warnings)

A local notification 2 minutes before a scheduled focus space starts, or before
a paused/stopped space (scheduled or manual) comes back on. At most 64 are
booked, soonest first, rebuilt on every schedule sync, app foreground, language
change and Settings switch change. Times follow the phone's 12/24-hour setting.
Diagnostics: Console.app, subsystem `com.reddblock.app`, line
`[ReDD Schedule] start warnings rebuilt enabled=… status=… scheduled=…`.
Physical device, Screen Time authorized, app closed (swiped away) unless a step
says otherwise.

Onboarding and permission:

- [ ] Fresh install → grant Screen Time: "Get a heads-up before blocks start"
      appears straight after, with "Turn on notifications" and "Not now"
- [ ] "Turn on notifications" → iOS prompt → Allow: main UI shows; Settings ›
      General › "Warn me before blocks start" is on
- [ ] Reinstall, "Not now": main UI shows, no iOS prompt; the switch reads off;
      turning it on shows the iOS prompt
- [ ] Existing install upgraded: never sees the onboarding screen; only the
      Settings switch (off until iOS has granted permission)
- [ ] Deny at the iOS prompt: the switch is replaced by the "turned off in iOS
      Settings" note and "Open iOS Settings"; the button opens the app's page
      there; allow notifications, return to the app: the switch shows on and
      the log reads `status=authorized` with `scheduled` > 0
- [ ] Settings switch off: log `enabled=false scheduled=0`, nothing arrives;
      back on: `enabled=true`, warnings return

Wording and delivery:

- [ ] Block space scheduled ~5 min ahead: at T−2 "<emoji> <name> starts in 2
      minutes" / "Time to wrap up. From <time>, your blocked apps and websites
      won't open."; block enforces at T
- [ ] Allow-mode space: body reads "…only the apps and websites you've allowed
      will open."
- [ ] App open in front at T−2: banner still shows
- [ ] Tap the notification with the app fully closed: the app opens, nothing
      else happens
- [ ] Two spaces starting the same minute: one notification, "2 focus spaces
      start in 2 minutes", body lists both names and the time
- [ ] Switch the phone between 12- and 24-hour time, reopen the app: the next
      warning's time follows it
- [ ] Language → Dansk, close the app: later warnings read "… starter om 2
      minutter" / "Tid til at runde af. Fra kl. …"

Pause and stop (resume warning):

- [ ] Pause a running schedule for 10 min: at 8 min "<name> is back on in 2
      minutes" / "Your pause ends at <time>…"; blocking resumes at the time
- [ ] Same with a manual block stopped for 10 min (block's end is later than
      the resume): same resume warning
- [ ] Pause/stop for 24 h: resume warning arrives next day, 2 min before the
      pause ends (schedule: only if its window is open at that moment)
- [ ] Paused or switched-off space: no start warning for occurrences it skips

Schedule edits (each rebuilds the booking; check the log line):

- [ ] Switch a schedule off: its pending warning is gone; on again: back
- [ ] Delete a space: its warning never arrives
- [ ] Edit the start time: the warning moves to the new T−2, not the old one
- [ ] Remove today from its days: no warning today; date range ended: none
- [ ] Stop all: no warnings arrive afterwards (log `scheduled=0`)

No warning expected:

- [ ] Space A ends as space B starts: B still warns (different spaces always do)
- [ ] One space with touching segments (e.g. 09:00–10:00 and 10:00–11:00): only
      09:00 warns; overnight carry-over and consecutive all-day days likewise
      warn once, at the first start
- [ ] Space switched on 90 s before its start: no warning (time already past),
      block still starts
- [ ] Start at 00:01: warning arrives at 23:59 the previous day

Persistence and time zone:

- [ ] Force-quit after booking, and separately reboot: warnings still arrive
      without opening the app
- [ ] Change time zone in iOS Settings (Date & Time, automatic off), reopen the
      app: warnings follow the new wall clock (rebuilt on foreground)

---

## 15. Desktop Allowlist (Allow-Mode Focus Spaces)

On macOS, test Safari and Chromium browsers with Automation. On Windows,
test Edge with UI Automation. Repeat the website checks with the Focus
extension for supported browsers, including Firefox. Run the app checks
on both desktops using a disposable account with no important work open.

Before manual checks, run the automated allowlist coverage: Tier 1 Category 14
(`Cmd+Shift+T`), Tier 2 Group H (`runIntegrationTests('full')`), and
`cargo test --lib` in `src-tauri`.

### Websites (per channel: Automation, then extension)

- [ ] Create allow-mode focus space (e.g. allow `github.com` only); card shows "Allows N"
- [ ] Start manual block: `github.com` loads; `reddit.com` redirects to the block page
- [ ] Block page shows allowlist copy ("not on your current allowlist") with the focus space's pill/emoji/countdown (`mode=allowlist` param)
- [ ] Two concurrent allowlists (e.g. `github.com` / `wikipedia.org`): both load, everything else blocked (union)
- [ ] Allowlist + blocklist overlap: blocklist blocking `github.com` runs alongside → `github.com` blocked (blocklist wins), block page attributes the blocklist space
- [ ] Pause allowlist → all sites usable; resume → allowlist semantics return (not blocklist)
- [ ] Upgrade with a scheduled Allow space. Check its sites and apps survive, its schedule is removed and it stays off at the former start time. Ordinary schedules still run.
- [ ] Start two Allow spaces at different times. Both show the same deadline. Choose a break covering the remaining time and check the button says “End session”. Neither space restarts after expiry.
- [ ] Stop all: browsing fully restored; parked block-page tabs recover (Automation channel)

### Apps (macOS and Windows)

Use three ordinary, unprotected apps. Allow two, leave the third outside
the list and type a disposable unsaved draft in it. Record the process IDs.
For the overlap check, choose an allowed app that can safely close.

- [ ] The desktop Allow editor offers only manual starts. Start the space and check the “Let's go!” card shows the allowed apps without a quit countdown for the excluded app.
- [ ] On macOS, the excluded app hides. On Windows, its windows minimise. Its process stays alive. Both allowed apps stay visible and usable after dismissing the card.
- [ ] Bring the excluded app back. It hides or minimises again without quitting. A newly opened excluded app behaves the same way.
- [ ] Start a second Allow space that permits the newly opened app. Both spaces' apps must be usable and other apps must stay restricted. Stop only the second space. Its app should hide or minimise again while the first space keeps its original deadline.
- [ ] Pause the space. The excluded app returns with the same PID and draft. Resume and confirm the restriction takes effect again.
- [ ] Stop the space and repeat with natural expiry. Windows put away by Blocker return with their contents intact. Independently hidden or minimised windows stay put. Apps remain usable afterwards.
- [ ] While Allow is active, explicitly block one allowed app. Only that app gets a quit warning and the 30-second countdown after acknowledgement. The other allowed app stays usable and the excluded app stays running.
- [ ] Blocker and protected system apps remain available. On macOS, check a non-allowed full-screen app is covered and becomes usable again on release.
- [ ] macOS, two displays, a blocked app in full screen on each, and Blocker's window open: both are covered whichever display you click. Slide each away and back; the app never shows, not even during the slide. Open Spotlight over a cover and type for a few seconds: it keeps the text. Put a blocked and an allowed app side by side in Split View: only the blocked half is covered and you can type in the other.

The **Live desktop enforcement** workflow also checks fresh launches,
overlapping spaces and an app hidden or minimised before the session.
Check full-screen Spaces, protected apps and multi-window layouts manually.

### Diagnostics

- [ ] Diagnostics view shows "Current enforcement" with the allow-mode entry, mode label, and allowed website union while an allowlist is active

---

## Windows MSIX block-page resources

- [ ] Build x64 and arm64 MSIX packages. Unpack each and confirm
  `blocked/blocked.html`, `blocked/blocked.js` and `blocked/reddblock-icon.svg`
  sit beside `redd-block.exe` and match the source hashes.
- [ ] Install the signed package on a clean Windows account/VM without the
  source checkout (so the development fallback cannot hide missing resources).
- [ ] With Chrome, Edge, Brave and Firefox in Automation mode and no extension,
  activate a safe website block: the browser opens the packaged block page
  under `C:/Program Files/WindowsApps/...`, including its script and icon.
- [ ] End the block and confirm the original URL restores, including its query
  string. Verify the displayed block-page URL retains a decodable `u=` value.
- [ ] Repeat after a Store package update; review Store certification results.

## Windows Automation power and idle checks

- [ ] With no active website rules and no restore ledger entries, verify no UIA
  address-bar reads occur; activate a block/allowlist and verify enforcement resumes.
- [ ] Park two tabs in the same window, end the block, and activate each tab:
  both restore, including after restarting the blocker before restoration.
- [ ] Lock/unlock and turn the display off/on during a block: no watcher ticks
  while suspended; enforcement resumes after the desktop is interactive.
  Unlocking while the display remains off must not resume polling.
- [ ] Repeat with a disconnected/reconnected remote session and with a dimmed
  screen (dimming alone must not suspend enforcement).
- [ ] Measure idle/active/suspended CPU and battery on a packaged Store build;
  these guards alone do not establish battery consumption or Store compatibility.

## Sign-off

| Tester | Date | Version | Platform | Pass/Fail |
|--------|------|---------|----------|-----------|
|        |      |         |          |           |

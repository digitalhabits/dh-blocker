// Blocking platform: app-blocking "Let's go!" warning, iOS blocking
// init, warning-overlay coordinator, window sizing, handset
// modal screens, platform detection. Extracted verbatim from app.js.
import { state } from './state.js';
import { createWarningDelivery } from './warning-delivery.js';

import { getCurrentWindow } from '@tauri-apps/api/window';
import { tauriAPI, openUrl } from './tauri-api.js';
import { escapeHtml } from './utils.js';
import { tSettings, tSettingsFmt } from './i18n.js';
import { applyIOSScreenTimeTokenRefreshResult, getBlocklistIOSScreenTimeSelection, hasUsableIOSScreenTimeSelection, isAllowlistBlocklist, isProtectedApp, normalizeBlockedAppKey, uniqueBlockedAppDisplayNames } from './blocklist-utils.js';
import { isSchedulePausedNow, scheduleHasFutureSingleOccurrence, syncIOSSchedules } from './schedule-engine.js';
import { saveData, syncBlockingState } from './persistence.js';

import { renderBlocklists } from './blocklists.js';
import { isScheduleSegmentActiveNow } from './schedule-editor.js';


import { CURRENT_EULA_REVISION, getAcceptedEulaRevision, hasAcceptedEula, isFirstRunOnboardingInProgress } from './onboarding.js';
import { hideIntro } from './onboarding-intro.js';
import { runPostAcceptanceStartup } from './app.js';
import { isIOSLeftEdgeBackSwipe } from './ios-gesture.js';

// Update blocked apps sent to the in-process app watcher (desktop only).
// Computes the effective union of apps from active one-off blocks AND active schedule
// segments. Both sources are evaluated on the frontend now that the legacy helper
// daemon (which previously merged schedule + manual apps internally) is gone.
/// Set of app names that were in the blocked set at the LAST
/// `updateBlockedApps` call. Used to compute which apps just
/// transitioned to blocking ("newly added") so the watcher can
/// distinguish "block just starting → raise Let's-go warning" from
/// "user launched a blocked app while a block was already running →
/// silent SIGTERM". `null` until the first call so the very first
/// sync (typically right after app launch, when blocks may already
/// be active from a prior session) doesn't fire warnings — we treat
/// that initial state as "what was already running before we got
/// here", not as a transition the user just initiated.
let appBlockingPreviousAppsSet = null;

export async function updateBlockedApps() {
    // iOS uses Screen Time API for app blocking
    if (state.isIOS) return;

    const now = Date.now();
    const nowDate = new Date(now);
    const manualApps = collectManualBlockedApps(now);
    const scheduleApps = collectScheduleBlockedApps(now);
    const allBlockedApps = new Set([...manualApps, ...scheduleApps]);
    const appsArray = Array.from(allBlockedApps).sort();
    const allowedApps = Array.from(collectAllowedApps(now)).sort();

    const prevAll = appBlockingPreviousAppsSet;

    // Compute the diff against the last sync so the watcher knows
    // which apps just transitioned to blocked (warning-eligible) vs
    // which were already blocked (silent enforcement). On the very
    // first call the previous sets are null — we treat that as
    // "initial state, no transitions" and skip warnings entirely.
    const newlyAddedApps = prevAll === null
        ? []
        : appsArray.filter((a) => !prevAll.has(a));
    // Which spaces switched on since the last sync, so the start card names
    // them rather than guessing from app names. Same first-call rule as apps.
    const running = collectRunningSpaces(now, nowDate);
    const runningKeys = new Set(running.map(spaceKey));
    const started = appBlockingPreviousSpaceKeys === null
        ? []
        : running.filter((s) => !appBlockingPreviousSpaceKeys.has(spaceKey(s)));
    appBlockingJustStarted = (started.length ? started : appBlockingJustStarted)
        .filter((s) => runningKeys.has(spaceKey(s)));
    appBlockingPreviousSpaceKeys = runningKeys;
    appBlockingPreviousAppsSet = new Set(appsArray);
    // The watcher can raise the card before this sync lands; re-render so it names the new space.
    if (started.length > 0 && appBlockingWarningRows.size > 0) renderAppBlockingWarningOverlay();

    try {
        await tauriAPI.setBlockedApps(appsArray, newlyAddedApps, {
            allowedApps,
            allowlistActive: allowedApps.length > 0,
        });
        console.log(
            '[updateBlockedApps] Apps synced to watcher:',
            appsArray.length, 'apps,', newlyAddedApps.length, 'newly added',
        );
    } catch (e) {
        console.warn('[updateBlockedApps] Failed to sync blocked apps to watcher:', e);
    }
}

// ---- App-blocking: "Let's go!" warning (driven by native watcher) ---------
//
// Two pieces of UI:
//   1. The full-screen always-on-top overlay (raised by the native watcher
//      when a blocked PID first appears; rendered out of `appBlockingWarningRows`
//      entries that have NO `ackedDeadlineMs`).
//   2. The in-app countdown banner (shown after the user clicks "Let's go!";
//      driven by entries that have an `ackedDeadlineMs` set).
//
// Per-row ack metadata so the overlay and banner can coexist sensibly
// when a new blocked app gets launched mid-countdown — the new PID
// shows in the overlay while the previously-acked PIDs continue
// counting down in the banner.

/** @type {Map<number, { name: string, process?: string, ackedDeadlineMs?: number }>} */
export const appBlockingWarningRows = new Map();
export const newWarningRow = (pid, name, process) => ({ name: name || 'App', process });
const isWarningRowAwaitingAck = (row) => !row.ackedDeadlineMs;
let appBlockingWarningUiAttached = false;
let appBlockingClosedownTickInterval = null;

/// 30 seconds of wrap-up time after the user clicks "Let's go!" before
/// the watcher sends the polite Cmd-Q. Mirrors `PREQUIT_DURATION` in
/// `app_watcher.rs`. Kept in JS too so the banner can show the right
/// countdown without a server round-trip.
export const APP_BLOCKING_CLOSEDOWN_PREQUIT_MS = 30 * 1000;

/** `source:blocklistId` keys of the spaces running at the last sync; null before the first. */
let appBlockingPreviousSpaceKeys = null;
/** The spaces that switched on at the latest start, while still running: [{ blocklistId, source }]. */
let appBlockingJustStarted = [];

/** Display names of the apps the card is still waiting on the user for. */
function pendingWarningAppNames() {
    const unknownApp = tSettings('appBlockingUnknownApp');
    const rows = [];
    for (const [, row] of appBlockingWarningRows) {
        if (!isWarningRowAwaitingAck(row)) continue;
        rows.push([(row.name || unknownApp).trim() || unknownApp, row.process]);
    }
    return uniqueBlockedAppDisplayNames(rows);
}

export function formatStartsIn(remainingMs) {
    const mins = Math.max(1, Math.ceil(remainingMs / 60000));
    if (mins < 60) {
        return tSettingsFmt('blocklistScheduleStartsInMinutesFmt', { n: String(mins) });
    }
    const hrs = Math.floor(mins / 60);
    const remMins = mins % 60;
    if (hrs < 24) {
        if (remMins > 0) {
            return tSettingsFmt('blocklistScheduleStartsInHoursFmt', { n: String(hrs) })
                + ` ${remMins}m`;
        }
        return tSettingsFmt('blocklistScheduleStartsInHoursFmt', { n: String(hrs) });
    }
    return tSettingsFmt('blocklistScheduleStartsInDaysFmt', {
        n: String(Math.floor(mins / (24 * 60))),
    });
}

export function collectManualBlockedApps(now = Date.now()) {
    const set = new Set();
    for (const block of state.appData.activeBlocks || []) {
        if (block.startTime > now || block.endTime <= now || block.isPaused) continue;
        const blocklist = state.appData.blocklists.find((bl) => bl.id === block.blocklistId);
        if (isAllowlistBlocklist(blocklist)) continue;
        for (const app of blocklist?.apps || []) {
            if (!isProtectedApp(app)) set.add(app);
        }
    }
    return set;
}

export function collectScheduleBlockedApps(now = Date.now()) {
    const set = new Set();
    const nowDate = new Date(now);
    for (const schedule of state.appData.schedules || []) {
        if (!schedule.segments) continue;
        if (isSchedulePausedNow(schedule, now)) continue;
        if (!isScheduleSegmentActiveNow(schedule, nowDate)) continue;
        const blocklist = state.appData.blocklists.find((bl) => bl.id === schedule.blocklistId);
        if (isAllowlistBlocklist(blocklist)) continue;
        for (const app of blocklist?.apps || []) {
            if (!isProtectedApp(app)) set.add(app);
        }
    }
    return set;
}

/** Apps the active manual allow-mode spaces want kept open —
 *  the watcher quits everything else. Mirrors `derive_allowed_apps` in
 *  native_host.rs, which the Rust 2 s disk sync uses between our pushes. */
export function collectAllowedApps(now = Date.now()) {
    const set = new Set();
    const add = (blocklist) => {
        if (!isAllowlistBlocklist(blocklist)) return;
        for (const app of blocklist.apps || []) {
            if (!isProtectedApp(app)) set.add(app);
        }
    };
    for (const block of state.appData.activeBlocks || []) {
        if (block.startTime > now || block.endTime <= now || block.isPaused) continue;
        add(state.appData.blocklists.find((bl) => bl.id === block.blocklistId));
    }
    return set;
}

const spaceKey = (s) => `${s.source}:${s.blocklistId}`;

/** Every space enforcing right now, either mode: [{ blocklistId, source }]. */
function collectRunningSpaces(now = Date.now(), nowDate = new Date(now)) {
    const out = [];
    for (const block of state.appData.activeBlocks || []) {
        if (block.startTime > now || block.endTime <= now || block.isPaused) continue;
        out.push({ blocklistId: block.blocklistId, source: 'manual' });
    }
    for (const schedule of state.appData.schedules || []) {
        if (!schedule.segments || isSchedulePausedNow(schedule, now) || !isScheduleSegmentActiveNow(schedule, nowDate)) continue;
        if (isAllowlistBlocklist(state.appData.blocklists.find(bl => bl.id === schedule.blocklistId))) continue;
        out.push({ blocklistId: schedule.blocklistId, source: 'schedule' });
    }
    return out;
}

/** The block spaces the start card speaks for: those that just started and list
 *  one of `appNames`, else any running space that does — never a stopped one. */
export function findResponsibleBlocklistsForWarningApps(appNames, now = Date.now()) {
    const running = collectRunningSpaces(now);
    const runningKeys = new Set(running.map(spaceKey));
    const targets = new Set(appNames.map(normalizeBlockedAppKey));
    const pick = (spaces) => spaces.filter((s) => runningKeys.has(spaceKey(s)))
        .map((s) => state.appData.blocklists.find((bl) => bl.id === s.blocklistId))
        .filter((bl) => bl && !isAllowlistBlocklist(bl)
            && (bl.apps || []).some((app) => targets.has(normalizeBlockedAppKey(app))));
    const started = pick(appBlockingJustStarted);
    return [...new Set(started.length ? started : pick(running))];
}

export function setupAppBlockingWarningOverlay() {
    if (state.isIOS || appBlockingWarningUiAttached) return;
    appBlockingWarningUiAttached = true;

    // Resolve friendly app names (e.g. "Microsoft Edge") when the warning UI needs them.
    void ensureInstalledAppsCache().then(() => {
        if (appBlockingWarningRows.size > 0) {
            renderAppBlockingWarningOverlay();
            renderAppBlockingClosedownBanner();
        }
        if (typeof renderBlocklists === 'function' && state.appData?.blocklists?.length) {
            renderBlocklists();
        }
    });

    const onFail = (label) => (e) => {
        console.warn(`[app-blocking-ui] failed to attach ${label}:`, e);
        appBlockingWarningUiAttached = false;
    };

    const delivery = createWarningDelivery(
        () => tauriAPI.listPendingBlockingWarnings(),
        (pending) => {
            for (const row of pending) {
                const pid = Number(row?.pid);
                if (!Number.isFinite(pid) || appBlockingWarningRows.has(pid)) continue;
                appBlockingWarningRows.set(pid, newWarningRow(pid, row.name, row.process));
            }
            renderAppBlockingWarningOverlay();
            renderAppBlockingClosedownBanner();
        },
    );
    const refreshPending = () => delivery.refresh().catch((error) => {
        // Preserve already-visible warnings on read failure, but never create
        // an unverified row from a potentially stale event. Native enforcement
        // is unchanged; a pending native acknowledgement is not auto-accepted.
        console.warn('[app-blocking-ui] pending warning verification failed:', error);
    });

    // The new flow has just two events: warning-show (user-ack required)
    // and warning-hide (the PID exited or got SIGKILLed). The old
    // warning-update countdown stream is gone — there's no number to tick.
    tauriAPI.onAppBlockingWarningShow((event) => {
        const p = event?.payload || {};
        const pid = Number(p.pid);
        if (!Number.isFinite(pid)) return;
        void refreshPending();
    }).catch(onFail('warning-show'));

    tauriAPI.onAppBlockingWarningHide((event) => {
        const p = event?.payload || {};
        const pid = Number(p.pid);
        if (!Number.isFinite(pid)) return;
        delivery.invalidate();
        appBlockingWarningRows.delete(pid);
        renderAppBlockingWarningOverlay();
        renderAppBlockingClosedownBanner();
        void refreshPending();
    }).catch(onFail('warning-hide'));

    // Cold-start race: the watcher can emit warning-show (and expand the
    // shell) before these listeners attach. Tauri events are not queued,
    // so replay any still-awaiting PIDs from Rust, then reconcile chrome.
    void refreshPending().finally(() => reconcileBlockingWarningShell());

    // "Let's go!" button — ack every currently-awaiting row, hide the
    // full-screen overlay immediately, and surface the in-app close-down
    // countdown banner. The watcher's AwaitingUserAck → PreQuit
    // transition happens server-side via `letsGoAcknowledge`; we just
    // mirror that timeline in the UI so the user sees how long they
    // have to wrap up.
    const letsGoBtn = document.getElementById('app-blocking-lets-go-btn');
    letsGoBtn?.addEventListener('click', () => {
        delivery.invalidate();
        const ackedDeadlineMs = Date.now() + APP_BLOCKING_CLOSEDOWN_PREQUIT_MS;
        for (const row of appBlockingWarningRows.values()) {
            if (!isWarningRowAwaitingAck(row)) continue;
            row.ackedDeadlineMs = ackedDeadlineMs;
        }
        // `letsGoAcknowledge` owns the native AwaitingUserAck -> PreQuit
        // transition and restores the saved window geometry. Do not ask the
        // native shell to reconcile before that command: while the watcher
        // still has pending acknowledgements, reconciliation deliberately
        // leaves the expanded warning window in place.
        applyWarningOverlayPresence({ reconcileNativeShell: false });
        renderAppBlockingClosedownBanner();
        tauriAPI
            .letsGoAcknowledge()
            .then(() => refreshPending())
            .catch((e) => console.warn('[app-blocking-ui] lets-go ack:', e));
    });
}

export function renderAppBlockingWarningOverlay() {
    const names = pendingWarningAppNames();
    if (names.length > 0) {
        const responsible = findResponsibleBlocklistsForWarningApps(names);
        const spaces = responsible.map((bl) => bl.name);
        const blocklist = escapeHtml(spaces.length > 1
            ? `${spaces.slice(0, -1).join(', ')} ${tSettings('andWord')} ${spaces.at(-1)}`
            : spaces[0] || tSettings('appBlockingFallbackBlocklistName'));
        const plural = responsible.length > 1 ? 'Plural' : '';
        const element = (id) => document.getElementById(id);
        element('app-blocking-warning-heading').innerHTML = tSettingsFmt(`appBlockingWarningHeading${plural}Html`, { name: blocklist });
        element('app-blocking-warning-summary').innerHTML = tSettingsFmt(
            `appBlockingWarningSummary${names.length === 1 ? 'Single' : 'Multi'}${plural}Html`,
            { blocklist, letsGo: escapeHtml(tSettings('appBlockingLetsGo')), apps: joinAppListWithLimit(names, 3) },
        );
        element('app-blocking-warning-emoji').textContent = responsible[0]?.emoji || '🎯';
        element('app-blocking-lets-go-btn').removeAttribute('disabled');
    }
    applyWarningOverlayPresence();
}

// ---- Warning-overlay coordinator -----------------------------------------
//
// Reconciles the always-on-top compact-window panel mode with the only
// warning surface we now have — the app-blocking "Let's go!" warning.
// The native watcher's `blocking_warning_begin/end` already manages the
// panel-mode refcount in Rust (see `emit_warning_show/_hide`), so this
// function is purely DOM-side: overlay visibility, body class for the
// compact-mode CSS, and resize-observer setup.
export function applyWarningOverlayPresence({ reconcileNativeShell = true } = {}) {
    if (state.isIOS) return;
    const overlay = document.getElementById('app-blocking-warning-overlay');
    if (!overlay) return;

    // Show the overlay only for rows the user hasn't yet acknowledged
    // — once they've clicked "Let's go!" the row gets an
    // `ackedDeadlineMs` and migrates from the overlay to the banner.
    const inWarningMode = [...appBlockingWarningRows.values()]
        .some(isWarningRowAwaitingAck);

    overlay.classList.toggle('hidden', !inWarningMode);
    document.documentElement.classList.toggle('app-blocking-warning-window-mode', inWarningMode);
    document.body.classList.toggle('app-blocking-warning-window-mode', inWarningMode);

    if (!inWarningMode && reconcileNativeShell) {
        void restoreBlockingWarningShellIfIdle();
    }
}

export function restoreBlockingWarningShellIfIdle() {
    if (state.isIOS) return Promise.resolve();
    return tauriAPI.reconcileBlockingWarningShell().catch(() => {});
}

export async function reconcileBlockingWarningShell() {
    if (state.isIOS) return;
    applyWarningOverlayPresence();
}

/// Render the in-app close-down countdown banner. Idempotent — call
/// whenever rows change or the timer ticks. Shows the soonest deadline
/// across acked rows so the countdown reads honestly.
export function renderAppBlockingClosedownBanner() {
    const banner = document.getElementById('app-blocking-closedown-banner');
    const text = document.getElementById('app-blocking-closedown-banner-text');
    if (!banner || !text) return;

    const acked = [...appBlockingWarningRows.values()].filter(
        (row) => typeof row.ackedDeadlineMs === 'number',
    );
    if (acked.length === 0) {
        banner.classList.add('hidden');
        stopAppBlockingClosedownTick();
        return;
    }

    const appFallback = tSettings('appBlockingBannerAppFallback');
    const names = uniqueBlockedAppDisplayNames(
        acked.map((r) => [(r.name || appFallback).trim() || appFallback, r.process]),
    );
    const appsHtml = joinAppListWithLimit(names, 3);
    const soonestDeadline = Math.min(...acked.map((r) => r.ackedDeadlineMs));
    const remainingMs = Math.max(0, soonestDeadline - Date.now());
    const remainingSecs = Math.ceil(remainingMs / 1000);

    if (remainingSecs > 0) {
        text.innerHTML = tSettingsFmt('appBlockingClosedownCountdownHtml', {
            apps: appsHtml,
            seconds: String(remainingSecs),
        });
    } else {
        // PreQuit elapsed — Rust is now minimising.
        // Banner stays up until the watcher's warning-hide event clears the row.
        const finalKey = names.length === 1
            ? 'appBlockingClosedownFinalSingleHtml'
            : 'appBlockingClosedownFinalMultiHtml';
        text.innerHTML = tSettingsFmt(finalKey, { apps: appsHtml });
    }

    banner.classList.remove('hidden');
    ensureAppBlockingClosedownTick();
}

export function ensureAppBlockingClosedownTick() {
    if (appBlockingClosedownTickInterval !== null) return;
    appBlockingClosedownTickInterval = window.setInterval(() => {
        renderAppBlockingClosedownBanner();
    }, 1000);
}

export function stopAppBlockingClosedownTick() {
    if (appBlockingClosedownTickInterval !== null) {
        window.clearInterval(appBlockingClosedownTickInterval);
        appBlockingClosedownTickInterval = null;
    }
}

let installedAppsCachePromise = null;

/** Cache installed desktop app names for display and selection. */
export async function ensureInstalledAppsCache({ refresh = false } = {}) {
    if (state.installedAppsCache && !refresh) return;
    if (state.isIOS) return;
    if (installedAppsCachePromise) return installedAppsCachePromise;

    installedAppsCachePromise = (async () => {
        try {
            state.installedAppsCache = await tauriAPI.listInstalledApps();
        } catch (e) {
            console.warn('[installed-apps] Failed to load installed apps cache:', e);
        } finally {
            installedAppsCachePromise = null;
        }
    })();
    return installedAppsCachePromise;
}

/** Pretty list join: "A", "A and B", "A, B and C", "A, B and 4 more". */
export function joinAppListWithLimit(names, max = 3, { bold = true, oxford = false } = {}) {
    const arr = names.filter(Boolean);
    const wrap = bold
        ? (n) => `<strong>${escapeHtml(n)}</strong>`
        : (n) => escapeHtml(n);
    if (arr.length === 0) return '';
    if (arr.length === 1) return wrap(arr[0]);
    const and = tSettings('andWord');
    if (arr.length <= max) {
        const head = arr.slice(0, -1).map(wrap).join(', ');
        const tail = wrap(arr[arr.length - 1]);
        return oxford ? `${head}, ${and} ${tail}` : `${head} ${and} ${tail}`;
    }
    const shown = arr.slice(0, max - 1).map(wrap).join(', ');
    const remaining = arr.length - (max - 1);
    const moreLabel = tSettingsFmt('appBlockingListMoreFmt', { n: String(remaining) });
    return `${shown} ${and} ${wrap(moreLabel)}`;
}

// Check Screen Time authorization (iOS only)
export async function checkScreentimeAuth() {
    try {
        const result = await tauriAPI.screentimeCheckAuth();
        state.screentimeAuthorized = result.granted;
        console.log('Screen Time auth status:', result.status);
        if (!state.screentimeAuthorized) {
            console.log('Screen Time not authorized - will prompt on first block');
        }
    } catch (err) {
        console.error('Error checking Screen Time auth:', err);
        state.screentimeAuthorized = false;
    } finally {
        state.screentimeAuthChecked = true;
    }
    updateOnboardingVisibility();
}

// Request Screen Time authorization (iOS only)
export async function requestScreentimeAuth() {
    try {
        const result = await tauriAPI.screentimeRequestAuth();
        state.screentimeAuthorized = result.granted;
        console.log('Screen Time auth result:', result);
        return result;
    } catch (err) {
        console.error('Error requesting Screen Time auth:', err);
        state.screentimeAuthorized = false;
        return { granted: false, status: 'error', error: err.toString() };
    } finally {
        state.screentimeAuthChecked = true;
    }
}

export async function initializeIOSBlockingState() {
    await refreshIOSScreenTimeSelections();
    // Sync state.lastBlockedDomains from active (non-paused) blocks so pause/resume works after restart
    const now = Date.now();
    const activeDomains = new Set();
    state.appData.activeBlocks
        .filter(b => b.startTime <= now && b.endTime > now && !b.isPaused)
        .forEach(b => {
            const bl = state.appData.blocklists.find(bl => bl.id === b.blocklistId);
            if (bl && bl.websites) bl.websites.forEach(d => activeDomains.add(d));
        });
    state.lastBlockedDomains = activeDomains;
    // Re-register DeviceActivity schedules so background activation survives app restarts.
    await syncIOSSchedules();
}

/**
 * Refresh Apple's opaque Screen Time tokens before rebuilding native schedule
 * state. ManagedSettingsStore.refresh is new in iOS 26.5; the native command
 * reports `supported: false` on older releases and this becomes a no-op.
 *
 * Refresh each focus space separately so a failure marks only that selection
 * for picker reselection. Keep the old tokens visible instead of silently
 * replacing the selection with an empty one.
 */
export async function refreshIOSScreenTimeSelections() {
    if (!state.isIOS) return { supported: false, changed: false, failures: 0 };

    let supported = false;
    let changed = false;
    let failures = 0;

    for (const blocklist of state.appData.blocklists || []) {
        const selection = getBlocklistIOSScreenTimeSelection(blocklist);
        if (!hasUsableIOSScreenTimeSelection(selection)) continue;

        let result;
        try {
            result = await tauriAPI.screentimeRefreshActivityTokens(
                selection.applicationTokens,
                selection.categoryTokens,
            );
        } catch (error) {
            console.error('[iOS token refresh] Native refresh failed:', error);
            result = { supported: true, success: false, error: String(error) };
        }

        if (result?.supported !== true) {
            return { supported: false, changed: false, failures: 0 };
        }
        supported = true;

        const refreshed = applyIOSScreenTimeTokenRefreshResult(selection, result);
        if (refreshed?.requiresReselection) failures += 1;
        if (JSON.stringify(refreshed) !== JSON.stringify(selection)) {
            blocklist.iosScreenTimeSelection = refreshed;
            changed = true;
        }
    }

    if (changed) await saveData();
    return { supported, changed, failures };
}

export function updateOnboardingVisibility() {
    if (activeExclusiveOnboardingScreenId()) {
        return;
    }
    const eulaOverlay = document.getElementById('eula-onboarding');
    const screentimeOverlay = document.getElementById('ios-screentime-onboarding');

    const main = document.getElementById('main-content');
    const showEula = !hasAcceptedEula();
    const showScreentime = state.isIOS && !showEula && state.screentimeAuthChecked && !state.screentimeAuthorized;
    const showNotifications = state.isIOS && !showEula && state.screentimeAuthorized && state.iosNotificationOnboardingPending;
    const notificationsOverlay = document.getElementById('ios-notifications-onboarding');

    const keepEulaVisibleForPendingSetup = !state.isIOS
        && isFirstRunOnboardingInProgress()
        && !state.migrationOnboardingActive;
    const showEulaScreen = showEula || keepEulaVisibleForPendingSetup;
    const blockMainUi = showEulaScreen
        || showScreentime
        || showNotifications
        || state.migrationOnboardingActive
        || (!state.isIOS && isFirstRunOnboardingInProgress());

    eulaOverlay?.classList.toggle('hidden', !showEulaScreen);
    screentimeOverlay?.classList.toggle('hidden', !showScreentime);
    notificationsOverlay?.classList.toggle('hidden', !showNotifications);
    main?.classList.toggle('hidden', blockMainUi);

}

export function activeExclusiveOnboardingScreenId() {
    const screenIds = [
        'rebrand-onboarding',
        'welcome-onboarding',
        'fda-onboarding',
        'migration-onboarding',
    ];
    return screenIds.find((id) => {
        const screen = document.getElementById(id);
        return screen != null && !screen.classList.contains('hidden');
    }) || null;
}

export function showExclusiveOnboardingScreen(activeId) {
    const screenIds = [
        'rebrand-onboarding',
        'welcome-onboarding',
        'eula-onboarding',
        'fda-onboarding',
        'migration-onboarding',
        'ios-screentime-onboarding',
        'ios-notifications-onboarding',
    ];
    screenIds.forEach((id) => {
        document.getElementById(id)?.classList.toggle('hidden', id !== activeId);
    });
}

/** `beforeSetup` runs once the agreement is saved and before anything asks for permissions. */
export async function acceptEula({ beforeSetup } = {}) {
    if (!state.appData.settings) {
        state.appData.settings = {};
    }
    const alreadyAccepted = getAcceptedEulaRevision() === CURRENT_EULA_REVISION;
    state.forceShowEulaThisSession = false;
    if (!alreadyAccepted) {
        state.appData.settings.eulaAcceptedRevision = CURRENT_EULA_REVISION;
        state.appData.settings.eulaAcceptedAt = Date.now();
        await saveData();
    }
    await beforeSetup?.();
    if (state.isIOS) {
        hideIntro();
        await checkScreentimeAuth();
    } else {
        if (!state.appData.settings.onboardingComplete) {
            state.firstRunExtensionSetupPending = true;
        } else {
            hideIntro();
        }
        updateOnboardingVisibility();
    }
    try {
        await runPostAcceptanceStartup();
    } finally {
        // Browser setup replaces the intro. If it never opened, don't stay on it.
        if (!state.isIOS && activeExclusiveOnboardingScreenId() === 'welcome-onboarding') {
            hideIntro();
            updateOnboardingVisibility();
        }
    }
}

export function getExternalLinkTarget(href) {
    if (!href || typeof href !== 'string') return null;
    const trimmed = href.trim();
    const lower = trimmed.toLowerCase();
    if (lower.startsWith('https://') || lower.startsWith('http://') || lower.startsWith('mailto:')) {
        return trimmed;
    }
    return null;
}

export async function openExternal(target) {
    try {
        await openUrl(target);
    } catch (err) {
        console.warn('[openExternal] opener plugin failed:', err);
        if (!state.isIOS) {
            window.open(target, '_blank', 'noopener,noreferrer');
        }
    }
}

/** Mobile webviews do not reliably open target=_blank links in the system browser; route via opener plugin. */
export function setupMobileExternalLinkOpens() {
    if (!state.isIOS) return;
    document.addEventListener('click', (event) => {
        // `data-opens-itself`: the link's own handler opens it and has more to do.
        const anchor = event.target.closest('a[href]:not([data-opens-itself])');
        if (!anchor) return;
        const url = getExternalLinkTarget(anchor.dataset.externalUrl || anchor.getAttribute('href'));
        if (!url) return;
        event.preventDefault();
        event.stopPropagation();
        void openExternal(url);
    }, true);
}

// Load data from main process
/// Clear expired blocks and pauses, then apply the remaining enforcement state.
export async function runExpiryOnce() {
    const now = Date.now();
    let changed = false;

    // Clear expired pause on blocks
    for (const block of state.appData.activeBlocks) {
        if (block.isPaused && block.pauseEndTime && block.pauseEndTime <= now) {
            delete block.isPaused;
            delete block.pauseEndTime;
            changed = true;
        }
    }
    // Clear expired pause on schedules
    if (state.appData.schedules) {
        for (const schedule of state.appData.schedules) {
            if (schedule.isPaused && schedule.pauseEndTime && schedule.pauseEndTime <= now) {
                delete schedule.isPaused;
                delete schedule.pauseEndTime;
                changed = true;
            }
        }
    }
    // Remove expired blocks
    const prevCount = state.appData.activeBlocks.length;
    state.appData.activeBlocks = state.appData.activeBlocks.filter(b => b.endTime > now);
    if (state.appData.activeBlocks.length !== prevCount) changed = true;

    // Remove expired schedules (date-limited or non-repeating past end)
    if (state.appData.schedules && state.appData.schedules.length > 0) {
        const nowDate = new Date(now);
        const expiredIds = [];
        for (const schedule of state.appData.schedules) {
            if (schedule.repeatType === 'forever') continue;
            if (schedule.repeatType === 'date' && schedule.repeatDate) {
                const endDate = new Date(schedule.repeatDate);
                endDate.setHours(23, 59, 59, 999);
                if (nowDate > endDate) expiredIds.push(schedule.id);
                continue;
            }
            if (!scheduleHasFutureSingleOccurrence(schedule, nowDate)) {
                expiredIds.push(schedule.id);
            }
        }
        if (expiredIds.length > 0) {
            state.appData.schedules = state.appData.schedules.filter(s => !expiredIds.includes(s.id));
            changed = true;
        }
    }

    if (!changed) return;
    await saveData();
    await syncBlockingState();
    await syncIOSSchedules();
    await updateBlockedApps();
}

export function getModalDismissButton(modalOverlay) {
    if (!modalOverlay) return null;
    return modalOverlay.querySelector('.modal-buttons .cancel-btn, [id^="cancel-"], [id^="close-"]');
}

export function resetModalScrollPosition(modalEl) {
    if (!modalEl) return;
    const apply = () => {
        modalEl.scrollTop = 0;
        const content = modalEl.querySelector('.modal-content');
        if (content) content.scrollTop = 0;
        const scrollBody = modalEl.querySelector('.mobile-modal-scroll-body');
        if (scrollBody) scrollBody.scrollTop = 0;
    };
    apply();
    requestAnimationFrame(apply);
}

export function attachModalScrollResetOnShow(modalEl) {
    if (!modalEl || modalEl.dataset.scrollResetOnShow === '1') return;
    modalEl.dataset.scrollResetOnShow = '1';
    new MutationObserver(() => {
        if (!modalEl.classList.contains('hidden')) {
            resetModalScrollPosition(modalEl);
        }
    }).observe(modalEl, { attributes: true, attributeFilter: ['class'] });
}

function bindIOSModalBackSwipe(overlay, backButton) {
    if (!state.isIOS || !document.body?.classList.contains('ios-phone')) return;
    if (!overlay || !backButton || overlay.dataset.iosEdgeSwipeBound === '1') return;

    overlay.dataset.iosEdgeSwipeBound = '1';
    let gestureStart = null;

    overlay.addEventListener('touchstart', (event) => {
        if (!event.touches || event.touches.length !== 1) {
            gestureStart = null;
            return;
        }
        const touch = event.touches[0];
        gestureStart = {
            startX: touch.clientX,
            startY: touch.clientY,
            touchCount: event.touches.length,
        };
    }, { passive: true, capture: true });

    overlay.addEventListener('touchend', (event) => {
        if (
            !gestureStart
            || !event.changedTouches
            || event.changedTouches.length !== 1
            || (event.touches && event.touches.length !== 0)
        ) {
            gestureStart = null;
            return;
        }

        const touch = event.changedTouches[0];
        const isBackSwipe = isIOSLeftEdgeBackSwipe({
            ...gestureStart,
            endX: touch.clientX,
            endY: touch.clientY,
        });
        gestureStart = null;
        if (isBackSwipe && !overlay.classList.contains('hidden')) backButton.click();
    }, { passive: true, capture: true });

    overlay.addEventListener('touchcancel', () => {
        gestureStart = null;
    }, { passive: true, capture: true });
}

export function setupHandsetModalScreens() {
    const modalIds = [
        'blocklist-modal',
        'override-modal',
        'start-block-confirm-modal',
        'settings-modal',
        'override-all-modal',
        // Desktop single-column reuses this sheet; wrap chrome on every platform.
        'enter-scheduler-modal',
    ];

    for (const modalId of modalIds) {
        const overlay = document.getElementById(modalId);
        const content = overlay?.querySelector('.modal-content');
        const titleSource = content?.querySelector('h3');
        if (!overlay || !content || !titleSource) continue;

        overlay.classList.add('mobile-fullscreen-modal');
        const existingHeader = content.querySelector('.mobile-modal-header');
        if (existingHeader) {
            bindIOSModalBackSwipe(overlay, existingHeader.querySelector('.mobile-modal-back-btn'));
            continue;
        }

        // Stop carries the same title + space chip as Start, so it builds its
        // sticky header the same way.
        const isRoomStyleConfirmModal =
            modalId === 'start-block-confirm-modal'
            || modalId === 'start-schedule-confirm-modal'
            || modalId === 'override-modal';
        if (!isRoomStyleConfirmModal) {
            titleSource.classList.add('mobile-modal-title-source');
        }

        const header = document.createElement('div');
        header.className = 'mobile-modal-header';

        const backButton = document.createElement('button');
        backButton.type = 'button';
        backButton.className = 'mobile-modal-back-btn';
        backButton.setAttribute('aria-label', 'Back');
        backButton.innerHTML = `
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M15 18l-6-6 6-6"></path>
            </svg>
        `;

        const headerTitle = document.createElement('div');
        headerTitle.className = 'mobile-modal-header-title';

        const syncHeaderTitle = () => {
            const nextTitle = titleSource.textContent?.trim() || titleSource.innerText?.trim() || '';
            if (!isRoomStyleConfirmModal) {
                headerTitle.textContent = nextTitle;
            }
            backButton.setAttribute('aria-label', nextTitle ? `Back from ${nextTitle}` : 'Back');
        };

        syncHeaderTitle();
        new MutationObserver(syncHeaderTitle).observe(titleSource, {
            childList: true,
            characterData: true,
            subtree: true
        });

        backButton.addEventListener('click', () => {
            const dismissButton = getModalDismissButton(overlay);
            if (dismissButton) dismissButton.click();
            else overlay.classList.add('hidden');
        });
        bindIOSModalBackSwipe(overlay, backButton);

        header.append(backButton);
        if (!isRoomStyleConfirmModal) {
            header.append(headerTitle);
        }
        if (modalId === 'settings-modal') {
            const versionEl = content.querySelector('#current-app-version');
            const settingsHeader = content.querySelector('.settings-modal-header');
            if (document.body.classList.contains('handset-device')) {
                if (versionEl) {
                    versionEl.classList.add('settings-header-version');
                    header.appendChild(versionEl);
                }
                settingsHeader?.classList.add('hidden');
            }
        }
        content.prepend(header);

        const scrollBody = document.createElement('div');
        scrollBody.className = 'mobile-modal-scroll-body';
        // Only the long forms pin their buttons to the bottom of the sheet.
        // The start confirmations are short, so a pinned footer leaves a wide
        // gap above it; their buttons follow the content instead.
        const keepFooterOutsideScroll =
            modalId === 'blocklist-modal'
            || modalId === 'settings-modal'
            || modalId === 'enter-scheduler-modal';
        // Each sheet names its action row differently.
        const footerClass = {
            'enter-scheduler-modal': 'editor-panel-footer',
        }[modalId] || 'modal-buttons';
        while (header.nextSibling) {
            const node = header.nextSibling;
            if (
                keepFooterOutsideScroll
                && node.nodeType === Node.ELEMENT_NODE
                && node.classList.contains(footerClass)
            ) {
                break;
            }
            scrollBody.appendChild(node);
        }
        content.appendChild(scrollBody);

        // Whether this modal is currently a full-screen sheet. Read the header
        // rather than naming platforms: three separate rules decide it — the
        // handset class, the compact-desktop class and a width media query — and
        // they have drifted apart before.
        const sheetShowing = () => getComputedStyle(header).display !== 'none';

        if (isRoomStyleConfirmModal) {
            // The title and its space chip belong in the sticky header wherever
            // that header is on screen, phone sheet and narrow desktop alike.
            const roomHeader = content.querySelector('.start-confirm-header-room');
            const placeRoomHeader = () => {
                if (!roomHeader) return;
                const wanted = sheetShowing() ? header : scrollBody;
                if (roomHeader.parentElement === wanted) return;
                if (wanted === header) header.appendChild(roomHeader);
                else scrollBody.prepend(roomHeader);
            };
            placeRoomHeader();
            window.addEventListener('resize', placeRoomHeader);
            new MutationObserver(placeRoomHeader)
                .observe(overlay, { attributes: true, attributeFilter: ['class'] });
        }

        if (modalId === 'enter-scheduler-modal') {
            // The editor's footer is buried inside #focus-space-editor, which moves
            // between the two-column panel and this sheet, so the sweep above never
            // sees it and CSS cannot lift it out of the scrolling area — which is why
            // the scrollbar overlapped it. Hoist it beside the scroll body while the
            // sheet header is on screen, and hand it back to the editor when it is not.
            // Look both up on every call: #focus-space-editor is one node that lives
            // in the side panel and is MOVED into this modal when the sheet opens, so
            // at setup neither is here yet.
            const placeEditorFooter = () => {
                const footer = document.getElementById('editor-panel-footer');
                const editor = document.getElementById('focus-space-editor');
                if (!footer || !editor) return;
                const wanted = sheetShowing() && content.contains(editor) ? content : editor;
                if (footer.parentElement !== wanted) wanted.appendChild(footer);
            };
            // The editor re-renders constantly, so coalesce to one check a frame
            // rather than reading layout on every mutation.
            let queued = false;
            const queuePlaceEditorFooter = () => {
                if (queued) return;
                queued = true;
                requestAnimationFrame(() => { queued = false; placeEditorFooter(); });
            };
            placeEditorFooter();
            window.addEventListener('resize', queuePlaceEditorFooter);
            const watch = new MutationObserver(queuePlaceEditorFooter);
            watch.observe(overlay, { attributes: true, attributeFilter: ['class'] });
            // The editor arrives after the overlay unhides, so watch for it landing.
            watch.observe(content, { childList: true, subtree: true });
        }

        if (keepFooterOutsideScroll) {
            const footer = content.querySelector(`:scope > .${footerClass}`);
            if (footer) content.appendChild(footer);
        }
        attachModalScrollResetOnShow(overlay);
    }
}

function configureMobileBlocklistFields() {
    // Mobile apps are selected from the platform picker. Keep the text fields
    // out of the UI and the tab order so app names cannot be entered manually.
    ['app-input', 'modal-app-input'].forEach((id) => {
        const input = document.getElementById(id);
        if (!input) return;
        input.style.display = 'none';
        input.disabled = true;
        input.setAttribute('aria-hidden', 'true');
        input.tabIndex = -1;
    });

    // Keep desktop's website-first layout, but put apps first on mobile.
    // Moving the nodes also keeps accessibility/tab order in sync with what
    // is shown on screen.
    [
        ['blocklist-apps-group', 'blocklist-websites-group'],
    ].forEach(([appsId, websitesId]) => {
        const appsGroup = document.getElementById(appsId);
        const websitesGroup = document.getElementById(websitesId);
        if (!appsGroup || !websitesGroup || appsGroup.parentElement !== websitesGroup.parentElement) return;
        websitesGroup.parentElement.insertBefore(appsGroup, websitesGroup);
    });

}

// Detect platform for window controls and iOS
export function detectPlatform() {
    // Check for iOS (Tauri iOS uses a WKWebView with standard iOS user agent)
    const isIOSDevice = /iPad|iPhone|iPod/.test(navigator.userAgent) ||
        (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);

    if (isIOSDevice) {
        state.isIOS = true;
        document.body.classList.add('ios');
        // iPhone / iPod (anything not iPad): used for layout (e.g. hide week calendar)
        const isIPad = /iPad/.test(navigator.userAgent) ||
            (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
        if (!isIPad) {
            document.body.classList.add('ios-phone');
            document.body.classList.add('mobile-phone-home');
            document.body.classList.add('handset-device');
        }
        // Hide desktop-only UI on iOS
        document.getElementById('window-controls')?.classList.add('hidden');
        document.querySelector('.title-bar')?.classList.add('hidden');

        // iOS app blocking uses Screen Time tokens (not app names).
        configureMobileBlocklistFields();
    } else {
        const isMac = navigator.platform.toUpperCase().indexOf('MAC') >= 0;
        if (isMac) {
            document.body.classList.add('mac');
            state.isMacOSDesktop = true;
            // Hide controls on macOS - native traffic lights are used
            document.getElementById('window-controls')?.classList.add('hidden');
        } else {
            document.body.classList.add('windows');
            state.isWindowsDesktop = true;
            // Show custom HTML controls on Windows (frameless window)
            document.getElementById('window-controls')?.classList.remove('hidden');
        }
    }
}

export function updateWindowHeight() {
    // Keep the content measurement on the next frame. Tauri handles sizing.
    requestAnimationFrame(() => {
        const appContainer = document.querySelector('.app-container');
        void appContainer?.scrollHeight;
    });
}

// Update maximize button icon based on window state (Windows custom title bar only).
let lastMaximizedButtonState = null;
let maximizeButtonSyncInFlight = false;
let maximizeButtonResizeSyncTimer = null;
let maximizeButtonSyncInitialized = false;
/** @type {(() => void) | null} */
let unlistenMaximizeButtonResized = null;
/** @type {(() => void) | null} */
let unlistenMaximizeButtonFocus = null;

export function isWindowsDesktopWithCustomTitleBar() {
    return document.body.classList.contains('windows')
        && !!document.getElementById('titlebar-maximize')
        && !document.getElementById('window-controls')?.classList.contains('hidden');
}

export async function updateMaximizeButton() {
    const maximizeBtn = document.getElementById('titlebar-maximize');
    const maximizeIcon = document.getElementById('maximize-icon');
    const restoreIcon = document.getElementById('restore-icon');

    if (!maximizeBtn || !maximizeIcon || !restoreIcon) return;

    const win = getCurrentWindow();
    let isMaximized;
    try {
        isMaximized = await win.isMaximized();
    } catch (err) {
        console.warn('Failed to read window maximize state:', err);
        return;
    }

    if (isMaximized === lastMaximizedButtonState) return;
    lastMaximizedButtonState = isMaximized;

    if (isMaximized) {
        maximizeIcon.style.display = 'none';
        restoreIcon.style.display = 'block';
        maximizeBtn.title = 'Restore';
    } else {
        maximizeIcon.style.display = 'block';
        restoreIcon.style.display = 'none';
        maximizeBtn.title = 'Maximize';
    }
}

export async function syncMaximizeButtonFromWindow({ force = false } = {}) {
    if (!isWindowsDesktopWithCustomTitleBar()) return;
    if (maximizeButtonSyncInFlight) return;
    maximizeButtonSyncInFlight = true;
    try {
        if (force) lastMaximizedButtonState = null;
        await updateMaximizeButton();
    } finally {
        maximizeButtonSyncInFlight = false;
    }
}

export function scheduleMaximizeButtonSyncFromResize() {
    if (maximizeButtonResizeSyncTimer) {
        clearTimeout(maximizeButtonResizeSyncTimer);
    }
    // Coalesce rapid resize events (e.g. drag-resize) without delaying click/focus syncs.
    maximizeButtonResizeSyncTimer = setTimeout(() => {
        maximizeButtonResizeSyncTimer = null;
        void syncMaximizeButtonFromWindow();
    }, 50);
}

export async function setupMaximizeButtonSync() {
    if (maximizeButtonSyncInitialized || !isWindowsDesktopWithCustomTitleBar()) return;
    maximizeButtonSyncInitialized = true;

    await syncMaximizeButtonFromWindow({ force: true });

    const win = getCurrentWindow();

    if (unlistenMaximizeButtonResized) {
        unlistenMaximizeButtonResized();
        unlistenMaximizeButtonResized = null;
    }
    if (unlistenMaximizeButtonFocus) {
        unlistenMaximizeButtonFocus();
        unlistenMaximizeButtonFocus = null;
    }

    unlistenMaximizeButtonResized = await win.onResized(() => {
        scheduleMaximizeButtonSyncFromResize();
    });

    unlistenMaximizeButtonFocus = await win.onFocusChanged(({ payload: focused }) => {
        if (focused) void syncMaximizeButtonFromWindow();
    });

    document.addEventListener('visibilitychange', () => {
        if (document.visibilityState === 'visible') {
            void syncMaximizeButtonFromWindow();
        }
    });
}

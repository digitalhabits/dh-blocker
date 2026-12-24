// App data persistence and platform blocking synchronisation.
import { enforceAllowLimits } from './allow-expiry.js';
import { state } from './state.js';
import { tauriAPI } from './tauri-api.js';
import { normalizeBlocklist, isManualBlockInForce, isProtectedDomain, collectActiveIOSManualBlockPayload, healFocusSpaceColors, healWwwWebsiteEntries, iosManualSyncAction, migrateLegacyQuickStartBlocklists } from './blocklist-utils.js';
import { isSchedulePausedNow, buildPersistedAppData } from './schedule-engine.js';
import { updateBlockedApps } from './blocking-platform.js';
import { normalizeLoadedEulaState } from './onboarding.js';
import { migrateBlocklistStartOverlaysToGlobal, migrateLegacyScheduleStartOverlays } from './schedule-overlay.js';
import { migrateLegacyRepeatType } from './when-to-block.js';
import { getMaxOverrideWords, migrateOverrideDifficultyToWords } from './override-challenge.js';
import { getLastBreakMinutes } from './unlock-duration.js';
import { isScheduleSegmentActiveNow } from './schedule-editor.js';
import { WINDOWS_BLOCKING_METHOD_KEYS } from './browser-blocking-method.js';

export async function loadData() {
    state.appData = await tauriAPI.loadData();
    let shouldSave = false;
    if (!state.appData || !state.appData.blocklists) {
        state.appData = {
            blocklists: [],
            activeBlocks: [],
            schedules: [],
            settings: {}
        };
    }
    // Ensure schedules array exists for older data
    if (!state.appData.schedules) {
        state.appData.schedules = [];
    }
    // A pre-fix bug could insert a duplicate schedule for the same blocklist when
    // saving edits (both the start-flow and edit-flow proceed handlers fired). If
    // that left two entries, keep the one with the most segments and drop the rest.
    if (state.appData.schedules.length > 1) {
        const byBlocklist = new Map();
        for (const s of state.appData.schedules) {
            const existing = byBlocklist.get(s.blocklistId);
            const segCount = Array.isArray(s.segments) ? s.segments.length : 0;
            const existingCount = existing && Array.isArray(existing.segments) ? existing.segments.length : -1;
            if (!existing || segCount > existingCount) {
                byBlocklist.set(s.blocklistId, s);
            }
        }
        if (byBlocklist.size < state.appData.schedules.length) {
            state.appData.schedules = [...byBlocklist.values()];
            shouldSave = true;
        }
    }
    // Ensure settings exists
    if (!state.appData.settings) {
        state.appData.settings = {};
    }
    if (normalizeLoadedEulaState()) {
        shouldSave = true;
    }
    state.appData.blocklists = (state.appData.blocklists || []).map((bl) => normalizeBlocklist(bl));
    if (!state.isIOS && enforceAllowLimits(state.appData)) shouldSave = true;
    if (migrateLegacyQuickStartBlocklists(state.appData)) {
        shouldSave = true;
    }
    // The editor keeps unsaved edits in memory only; drop the per-space drafts
    // and the Timer / Schedule tab preferences older versions persisted.
    for (const key of ['pendingScheduleSegments', 'pendingScheduleRepeatOptions', 'preferredStartMode', 'alwaysOnMode', 'instantBlockDuration']) {
        if (key in state.appData.settings) {
            delete state.appData.settings[key];
            shouldSave = true;
        }
    }
    // "Until" has no one-shot option any more.
    for (const schedule of state.appData.schedules) {
        if (migrateLegacyRepeatType(schedule)) shouldSave = true;
    }
    // overrideDifficulty.count is a word count everywhere now. Desktop stores
    // written before this flag hold character targets; phone stores already
    // held words. Gibberish and Max difficulty are folded in the same pass.
    if (state.appData.settings.overrideCountUnit !== 'words') {
        const countsAreChars = !(state.isIOS);
        for (const bl of state.appData.blocklists) {
            bl.overrideDifficulty = migrateOverrideDifficultyToWords(bl.overrideDifficulty, {
                maxWords: getMaxOverrideWords(),
                countsAreChars,
            });
        }
        state.appData.settings.overrideCountUnit = 'words';
        shouldSave = true;
    }
    // The dialog remembers a global timed choice. Never change existing pauses
    // or infer a preference from legacy per-space unlockMinutes.
    const lastBreakMinutes = getLastBreakMinutes(state.appData.settings);
    if (state.appData.settings.lastBreakMinutes !== lastBreakMinutes) {
        state.appData.settings.lastBreakMinutes = lastBreakMinutes;
        shouldSave = true;
    }
    if ('defaultPauseMinutes' in state.appData.settings) {
        delete state.appData.settings.defaultPauseMinutes;
        shouldSave = true;
    }
    if (healFocusSpaceColors(state.appData.blocklists)) {
        shouldSave = true;
    }
    if (healWwwWebsiteEntries(state.appData.blocklists)) {
        shouldSave = true;
    }
    if (migrateBlocklistStartOverlaysToGlobal()) {
        shouldSave = true;
    }
    if (migrateLegacyScheduleStartOverlays()) {
        shouldSave = true;
    }

    // No default focus space: a fresh install starts empty, so the first
    // space is built by hand and teaches how the app works.

    if (shouldSave) {
        await saveData();
    }

    // Fresh installs need no extension: Automation on Windows, Accessibility for Firefox on macOS.
    // Existing installs keep the extension default. Set by command because saveData() drops
    // blockingMethods once a data file exists, and only the command wakes the macOS Firefox watcher.
    if (!hasSeenAnyOnboarding()) {
        for (const [key, method] of state.isWindowsDesktop ? WINDOWS_BLOCKING_METHOD_KEYS.map((k) => [k, 'automation'])
            : state.isMacOSDesktop ? [['firefox', 'accessibility']] : []) {
            if (state.appData.settings.blockingMethods?.[key]) continue;
            state.appData.settings.blockingMethods = await tauriAPI.setBlockingMethod(key, method);
        }
    }
}

// True when this install has been through onboarding before — the signal
// that distinguishes an existing (upgrading) user from a fresh install.
export function hasSeenAnyOnboarding() {
    const settings = state.appData?.settings || {};
    return settings.onboardingComplete === true
        || settings.welcomeOnboardingShown === true
        || settings.eulaAcceptedRevision != null
        || settings.eulaAcceptedAt != null;
}

// Save data to main process
export async function saveData() {
    await tauriAPI.saveData(buildPersistedAppData());
}

let iosOperationTail = Promise.resolve();

/**
 * Run one iOS manual-policy change at a time. Each Screen Time call replaces the
 * whole manual policy, so an operation still waiting on one must not be
 * overtaken by a sync that read the state before it finished.
 *
 * Inside `operation`, sync with applyBlockingState. syncBlockingState joins this
 * queue and would wait for the operation it was called from, forever.
 * Desktop runs the operation directly.
 */
export function runIOSOperation(operation) {
    if (!state.isIOS) return operation();
    const result = iosOperationTail.then(operation);
    iosOperationTail = result.then(() => {}, () => {});
    return result;
}

export function syncBlockingState(options) {
    return runIOSOperation(() => applyBlockingState(options));
}

/**
 * Sync without queueing: only for code already inside runIOSOperation.
 * `activeBlocks` lets iOS try a change before it is recorded in the app data.
 */
export async function applyBlockingState({ activeBlocks = state.appData.activeBlocks, isManualStop = false, pruneRestarts = false } = {}) {
    const allDomains = new Set();
    const now = Date.now();

    const isActive = block => isManualBlockInForce(block, now);
    activeBlocks
        .filter(isActive)
        .forEach(block => {
            const blocklist = state.appData.blocklists.find(bl => bl.id === block.blocklistId);
            if (blocklist && blocklist.websites) {
                blocklist.websites.forEach(domain => allDomains.add(domain));
            }
        });

    // Also check scheduled blocks - add domains if a schedule segment is currently active
    const nowDate = new Date();

    if (state.appData.schedules) {
        state.appData.schedules.forEach(schedule => {
            if (!schedule.segments) return;

            // Skip paused schedules
            if (isSchedulePausedNow(schedule)) return;

            if (isScheduleSegmentActiveNow(schedule, nowDate)) {
                const blocklist = state.appData.blocklists.find(bl => bl.id === schedule.blocklistId);
                if (blocklist && blocklist.websites) {
                    blocklist.websites.forEach(domain => allDomains.add(domain));
                }
            }
        });
    }

    // Filter out protected domains (localhost etc. must never be blocked)
    const domainsArray = Array.from(allDomains)
        .filter(d => !isProtectedDomain(d))
        .sort();
    const lastDomainsArray = Array.from(state.lastBlockedDomains).sort();
    const domainsChanged = JSON.stringify(domainsArray) !== JSON.stringify(lastDomainsArray);

    // Active iOS blocks always reach Screen Time, including app-only blocks.
    if (state.isIOS) {
        try {
            const manualPayload = collectActiveIOSManualBlockPayload(now, activeBlocks);
            const hasActiveBlocks = activeBlocks.some(isActive);
            // The monitor can start a segment just before its wall-clock minute.
            // Only clear both channels when there are no schedules left.
            const action = iosManualSyncAction({ hasActiveBlocks, hasSchedules: !!state.appData.schedules?.length });
            // Launch only: a space deleted just before the app was killed can leave its
            // automatic restart booked, which would bring back a block no space owns.
            const pausedBlockIds = pruneRestarts
                ? activeBlocks.filter(block => block.isPaused && block.pauseEndTime > now && block.endTime > now
                    && state.appData.blocklists.some(bl => bl.id === block.blocklistId)).map(block => block.id)
                : undefined;
            if (action !== 'start') {
                console.log(`[syncBlockingState] iOS: no manual blocks, ${action}`);
                const cleared = action === 'clear-manual'
                    ? await tauriAPI.screentimeClearManualBlock(pausedBlockIds)
                    : await tauriAPI.screentimeClearBlock(pausedBlockIds);
                if (cleared?.success === false) return cleared;
                state.lastBlockedDomains = new Set();
                return { success: true };
            }
            if (manualPayload.domains.length === 0) {
                console.log('[syncBlockingState] iOS: active blocks with no domains (app-only), applying app shield');
            } else {
                console.log('[syncBlockingState] iOS: starting Screen Time block for', manualPayload.domains);
            }
            if (isManualStop) manualPayload.isManualStop = true;
            if (pausedBlockIds) manualPayload.pausedBlockIds = pausedBlockIds;
            const result = await tauriAPI.screentimeStartBlock(manualPayload);
            if (result?.success !== true) return { success: false, error: result?.error || 'Screen Time did not confirm the block' };
            state.lastBlockedDomains = new Set(manualPayload.domains);
            return { success: true };
        } catch (err) {
            console.error('[syncBlockingState] iOS Screen Time error:', err);
            return { success: false, error: err.toString() };
        }
    }

    if (!domainsChanged) {
        return { success: true, unchanged: true };
    }

    // Desktop website enforcement reads the saved app data.
    state.lastBlockedDomains = allDomains;
    await updateBlockedApps();
    return { success: true };
}

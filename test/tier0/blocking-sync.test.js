import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { syncBlockingState } from '../../src/persistence.js';
import { syncIOSSchedules } from '../../src/schedule-engine.js';
import { state } from '../../src/state.js';
import { tauriAPI } from '../../src/tauri-api.js';

let previous;
beforeEach(() => {
    previous = { screentimeAuthorized: state.screentimeAuthorized, appData: state.appData, isIOS: state.isIOS, lastBlockedDomains: state.lastBlockedDomains };
    state.appData = { blocklists: [], activeBlocks: [], schedules: [], settings: {} };
    state.lastBlockedDomains = new Set();
});
afterEach(() => {
    Object.assign(state, previous);
});

test('desktop domain changes update the app watcher and unchanged domains skip the update', async () => {
    state.isIOS = false;
    state.appData.blocklists = [{ id: 'manual', websites: ['manual.invalid'], apps: ['Slack'] }];
    state.appData.activeBlocks = [{ blocklistId: 'manual', startTime: 0, endTime: Date.now() + 60_000 }];
    const watcher = vi.spyOn(tauriAPI, 'setBlockedApps').mockResolvedValue(null);
    const screenTime = vi.spyOn(tauriAPI, 'screentimeStartBlock');
    const schedules = vi.spyOn(tauriAPI, 'setSchedulesPlugin');

    await expect(syncBlockingState()).resolves.toEqual({ success: true });
    expect(watcher).toHaveBeenCalledExactlyOnceWith(['Slack'], [], { allowedApps: [], allowlistActive: false });
    expect(state.lastBlockedDomains).toEqual(new Set(['manual.invalid']));
    await expect(syncBlockingState()).resolves.toEqual({ success: true, unchanged: true });
    await syncIOSSchedules();
    expect(watcher).toHaveBeenCalledOnce();
    expect(screenTime).not.toHaveBeenCalled();
    expect(schedules).not.toHaveBeenCalled();
});

test('iOS clears only the manual channel while a schedule is active', async () => {
    state.isIOS = true;
    state.appData.schedules = [{
        id: 'schedule', repeatType: 'forever',
        segments: [{ startHour: 0, startMinute: 0, endHour: 0, endMinute: 0, days: [0, 1, 2, 3, 4, 5, 6] }],
    }];
    state.lastBlockedDomains = new Set(['previous.invalid']);
    const clearManual = vi.spyOn(tauriAPI, 'screentimeClearManualBlock').mockResolvedValue({ success: true });
    const clearAll = vi.spyOn(tauriAPI, 'screentimeClearBlock').mockResolvedValue({ success: true });
    const watcher = vi.spyOn(tauriAPI, 'setBlockedApps');

    await expect(syncBlockingState()).resolves.toEqual({ success: true });
    expect(clearManual).toHaveBeenCalledOnce();
    expect(clearAll).not.toHaveBeenCalled();
    expect(watcher).not.toHaveBeenCalled();
    expect(state.lastBlockedDomains.size).toBe(0);
});

test('iOS reports a rejected Screen Time call without recording a new policy', async () => {
    state.isIOS = true;
    state.appData.blocklists = [{ id: 'manual', websites: ['manual.invalid'] }];
    state.appData.activeBlocks = [{ blocklistId: 'manual', startTime: 0, endTime: Date.now() + 60_000 }];
    const startBlock = vi.spyOn(tauriAPI, 'screentimeStartBlock').mockRejectedValue(new Error('permission denied'));
    const watcher = vi.spyOn(tauriAPI, 'setBlockedApps');

    await expect(syncBlockingState()).resolves.toEqual({ success: false, error: 'Error: permission denied' });
    expect(startBlock).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ domains: ['manual.invalid'] }));
    expect(watcher).not.toHaveBeenCalled();
    expect(state.lastBlockedDomains.size).toBe(0);
});

test('iOS preserves the schedule channel before JavaScript sees an early start', async () => {
    state.isIOS = true;
    vi.useFakeTimers();
    try {
        vi.setSystemTime(new Date(2026, 9, 5, 10, 59, 55));
        state.appData.schedules = [{
            id: 'early', repeatType: 'forever',
            segments: [{ startHour: 11, startMinute: 0, endHour: 12, endMinute: 0, days: [0] }],
        }];
        const manual = vi.spyOn(tauriAPI, 'screentimeClearManualBlock').mockResolvedValue({ success: true });
        const both = vi.spyOn(tauriAPI, 'screentimeClearBlock').mockResolvedValue({ success: true });
        await syncBlockingState();
        expect(manual).toHaveBeenCalledOnce();
        expect(both).not.toHaveBeenCalled();
    } finally {
        vi.useRealTimers();
    }
});

function pausedAllowlist() {
    state.isIOS = true;
    const now = Date.now();
    const block = { id: 'timed', blocklistId: 'allow', startTime: now - 1000, endTime: now + 3600000,
        isPaused: true, pauseEndTime: now + 600000 };
    state.appData.blocklists = [{ id: 'allow', mode: 'allowlist', websites: ['allowed.invalid'] }];
    state.appData.activeBlocks = [block];
    vi.spyOn(tauriAPI, 'setSchedulesPlugin').mockResolvedValue({ success: true });
    vi.spyOn(tauriAPI, 'screentimeClearBlock').mockResolvedValue({ success: true });
    return block;
}

test('failed early iOS resume preserves the pause and its native restart', async () => {
    const { resumePausedBlock } = await import('../../src/confirm-modals.js');
    vi.spyOn(await import('../../src/render.js'), 'render').mockImplementation(() => {});
    const block = pausedAllowlist();
    const original = { ...block };
    const cancel = vi.spyOn(tauriAPI, 'screentimeCancelResume').mockResolvedValue({ success: true });
    const save = vi.spyOn(tauriAPI, 'saveData').mockResolvedValue();
    vi.spyOn(window, 'alert').mockImplementation(() => {});
    const start = vi.spyOn(tauriAPI, 'screentimeStartBlock').mockResolvedValue({ success: false, error: 'Screen Time unavailable' });
    expect(await resumePausedBlock(block)).toBe(false);
    expect(start).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        allowedDomains: ['allowed.invalid'], allowlistBlockEndMs: original.endTime,
    }));
    expect(block).toEqual(original);
    expect(cancel).not.toHaveBeenCalled();
    expect(save).not.toHaveBeenCalled();
    expect(window.alert).toHaveBeenCalled();

    start.mockResolvedValue({ success: true });
    expect(await resumePausedBlock(block)).toBe(true);
    expect(block.isPaused).toBeFalsy();
    expect(cancel).toHaveBeenCalledExactlyOnceWith(block.id);
    expect(save).toHaveBeenCalledOnce();
});

test('iOS preserves allow mode when ordinary blocks cover every website and app exception', async () => {
    state.isIOS = true;
    const now = Date.now();
    state.appData.blocklists = ['allowlist', 'blocklist'].map(mode => ({
        id: mode, mode, websites: ['docs.invalid'],
        iosScreenTimeSelection: { applicationTokens: ['app-token'], categoryTokens: [] },
    }));
    state.appData.activeBlocks = state.appData.blocklists.map(({ id }) => ({
        blocklistId: id, startTime: now - 1000, endTime: now + 60000,
    }));
    const start = vi.spyOn(tauriAPI, 'screentimeStartBlock').mockResolvedValue({ success: true });
    await syncBlockingState();
    expect(start).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        domains: ['docs.invalid'], allowedDomains: ['docs.invalid'],
        appTokenData: ['app-token'], allowedAppTokenData: ['app-token'],
        allowlistBlockEndMs: now + 60000,
    }));
});

test.each(['websites', 'apps'])('iOS reserves all 50 %s even when an ordinary block hides an exception', async kind => {
    const { iosAllowlistUnionBreach } = await import('../../src/allowlist-ios.js');
    const items = Array.from({ length: 51 }, (_, i) => 'item' + i + '.invalid');
    const list = (id, values, mode = 'allowlist') => ({
        id, mode, websites: kind === 'websites' ? values : [],
        iosScreenTimeSelection: { applicationTokens: kind === 'apps' ? values : [], categoryTokens: [] },
    });
    const now = Date.now();
    state.appData.blocklists = [list('running', items.slice(0, 50)), list('deny', items.slice(50), 'blocklist')];
    state.appData.activeBlocks = state.appData.blocklists.map(({ id }) => ({
        blocklistId: id, startTime: now - 1000, endTime: now + 60000,
    }));
    const candidate = list('new', items.slice(50));
    expect(iosAllowlistUnionBreach(list('duplicate', items.slice(0, 1)), now)).toBeNull();
    expect(iosAllowlistUnionBreach(candidate, now)?.count).toBe(51);
    const running = state.appData.activeBlocks[0];
    running.isPaused = true;
    running.pauseEndTime = now + 1000;
    expect(iosAllowlistUnionBreach(candidate, now)?.count).toBe(51);
    running.pauseEndTime = running.endTime;
    expect(iosAllowlistUnionBreach(candidate, now)).toBeNull();
    state.appData.schedules = [{ blocklistId: 'running', repeatType: 'forever',
        segments: [{ startHour: 0, startMinute: 0, endHour: 0, endMinute: 0, days: [0,1,2,3,4,5,6] }] }];
    expect(iosAllowlistUnionBreach(candidate, now)?.count).toBe(51);
});

test.each([0, 10])('iOS retains manual enforcement when replacement fails on a %i-minute stop', async minutes => {
    const { stopFocusSpaceTarget } = await import('../../src/confirm-modals.js');
    const allow = pausedAllowlist();
    delete allow.isPaused;
    delete allow.pauseEndTime;
    const target = { ...allow, id: 'target', blocklistId: 'target' };
    state.appData.blocklists.push({ id: 'target', websites: ['target.invalid'] }, { id: 'other', websites: ['other.invalid'] });
    state.appData.activeBlocks.push(target, { ...allow, id: 'other', blocklistId: 'other' });
    const original = structuredClone(state.appData.activeBlocks);
    vi.spyOn(tauriAPI, 'screentimeCheckAuth').mockResolvedValue({ granted: true });
    const clear = vi.spyOn(tauriAPI, 'screentimeClearManualBlock').mockResolvedValue({ success: true });
    const save = vi.spyOn(tauriAPI, 'saveData').mockResolvedValue();
    const cancel = vi.spyOn(tauriAPI, 'screentimeCancelResume').mockResolvedValue({ success: true });
    for (const name of ['screentimeSetResumePayload', 'screentimeRegisterOneOffActivity', 'screentimeSetStartWarnings']) {
        vi.spyOn(tauriAPI, name).mockResolvedValue({ success: true });
    }
    vi.spyOn(window, 'alert').mockImplementation(() => {});
    const start = vi.spyOn(tauriAPI, 'screentimeStartBlock')
        .mockResolvedValueOnce({ success: false, error: 'Screen Time unavailable' })
        .mockResolvedValue({ success: true });
    expect(await stopFocusSpaceTarget({ block: target, minutes })).toBeNull();
    expect(clear).not.toHaveBeenCalled();
    expect(tauriAPI.screentimeClearBlock).not.toHaveBeenCalled();
    expect(start).toHaveBeenCalledOnce();
    expect(state.appData.activeBlocks).toEqual(original);
    expect(save.mock.calls.at(-1)[0].activeBlocks).toEqual(original);
    if (minutes) expect(cancel).toHaveBeenCalledWith(target.id, false);
    else expect(cancel).not.toHaveBeenCalled();
    expect(window.alert).toHaveBeenCalled();
});

test('stopping an ordinary iOS block replaces it directly with the surviving allowlist', async () => {
    const { stopFocusSpaceTarget } = await import('../../src/confirm-modals.js');
    const allow = pausedAllowlist();
    delete allow.isPaused;
    delete allow.pauseEndTime;
    const target = { ...allow, id: 'target', blocklistId: 'target' };
    state.appData.blocklists.push({ id: 'target', websites: ['allowed.invalid'] });
    state.appData.activeBlocks.push(target);
    for (const name of ['saveData', 'screentimeCancelResume', 'screentimeSetStartWarnings', 'screentimeClearManualBlock']) {
        vi.spyOn(tauriAPI, name).mockResolvedValue({ success: true });
    }
    const start = vi.spyOn(tauriAPI, 'screentimeStartBlock').mockResolvedValue({ success: true });
    expect(await stopFocusSpaceTarget({ block: target, minutes: 0 })).toEqual({ kind: 'removed' });
    expect(tauriAPI.screentimeClearManualBlock).not.toHaveBeenCalled();
    expect(tauriAPI.screentimeClearBlock).not.toHaveBeenCalled();
    expect(start).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        domains: [], allowedDomains: ['allowed.invalid'], allowlistBlockEndMs: allow.endTime,
    }));
});

test('iOS launch restores unlimited manual and scheduled allowlists together', async () => {
    const { initializeIOSBlockingState } = await import('../../src/blocking-platform.js');
    const { ALWAYS_ON_END_TIME } = await import('../../src/blocklist-utils.js');
    state.isIOS = true;
    state.appData.blocklists = ['manual', 'daily'].map(id => ({
        id, mode: 'allowlist', websites: [id + '.invalid'], apps: [],
    }));
    state.appData.activeBlocks = [{
        id: 'old', blocklistId: 'manual', startTime: Date.now() - 172800000,
        isAlwaysOn: true, endTime: ALWAYS_ON_END_TIME,
    }];
    state.appData.schedules = [{
        id: 'schedule', blocklistId: 'daily', repeatType: 'forever',
        segments: [{ startHour: 0, startMinute: 0, endHour: 0, endMinute: 0, days: [0, 1, 2, 3, 4, 5, 6] }],
    }];
    vi.spyOn(tauriAPI, 'screentimeSetStartWarnings').mockResolvedValue({ success: true });
    const schedules = vi.spyOn(tauriAPI, 'setSchedulesPlugin').mockResolvedValue({ success: true });
    const start = vi.spyOn(tauriAPI, 'screentimeStartBlock').mockResolvedValue({ success: true });
    await initializeIOSBlockingState();
    expect(schedules).toHaveBeenCalledExactlyOnceWith([expect.objectContaining({
        mode: 'allowlist', domains: ['daily.invalid'],
    })]);
    expect(start).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        allowedDomains: ['manual.invalid'], allowlistBlockEndMs: ALWAYS_ON_END_TIME,
    }));
});

test.each(['websites', 'apps'])('an existing excess of allowed %s cannot trap an ordinary block', async kind => {
    const { stopFocusSpaceTarget } = await import('../../src/confirm-modals.js');
    state.isIOS = true;
    const now = Date.now();
    const lists = ['one', 'two'].map(id => {
        const items = Array.from({ length: 35 }, (_, i) => id + i + '.invalid');
        return { id, mode: 'allowlist', websites: kind === 'websites' ? items : [],
            iosScreenTimeSelection: { applicationTokens: kind === 'apps' ? items : [] } };
    });
    state.appData.blocklists = [...lists, { id: 'deny', websites: ['deny.invalid'] }];
    state.appData.activeBlocks = state.appData.blocklists.map(({ id }) => ({
        id, blocklistId: id, startTime: now - 1000, endTime: now + 60000,
    }));
    for (const name of ['saveData', 'screentimeCancelResume', 'screentimeSetStartWarnings', 'setSchedulesPlugin']) {
        vi.spyOn(tauriAPI, name).mockResolvedValue({ success: true });
    }
    vi.spyOn(window, 'alert').mockImplementation(() => {});
    const start = vi.spyOn(tauriAPI, 'screentimeStartBlock').mockImplementation(async payload => ({
        success: payload.isManualStop === true || Math.max(payload.allowedDomains.length, payload.allowedAppTokenData.length) <= 50,
    }));
    const stop = await stopFocusSpaceTarget({ block: state.appData.activeBlocks[2], minutes: 0 });
    expect(stop?.kind).toBe('removed');
    expect(state.appData.activeBlocks.map(b => b.id)).toEqual(['one', 'two']);
    const payload = start.mock.calls[0][0];
    expect(payload.domains).toEqual([]);
    expect(kind === 'apps' ? payload.allowedAppTokenData : payload.allowedDomains).toHaveLength(70);
    expect((await syncBlockingState()).success).toBe(false);
});

test('revoked Screen Time access permits permanent removal without claiming a successful native sync', async () => {
    const { stopFocusSpaceTarget } = await import('../../src/confirm-modals.js');
    const allow = pausedAllowlist();
    delete allow.isPaused;
    const target = { ...allow, id: 'deny', blocklistId: 'deny' };
    state.appData.blocklists.push({ id: 'deny', websites: ['deny.invalid'] });
    state.appData.activeBlocks.push(target);
    vi.spyOn(window, 'alert').mockImplementation(() => {});
    vi.spyOn(tauriAPI, 'saveData').mockResolvedValue();
    vi.spyOn(tauriAPI, 'screentimeCancelResume').mockResolvedValue({ success: true });
    vi.spyOn(tauriAPI, 'screentimeStartBlock').mockResolvedValue({ success: false });
    vi.spyOn(tauriAPI, 'screentimeCheckAuth').mockResolvedValue({ granted: false, status: 'denied' });
    expect(await stopFocusSpaceTarget({ block: target, minutes: 0 })).toEqual({ kind: 'removed' });
    expect(state.appData.activeBlocks).toEqual([allow]);
    expect(tauriAPI.setSchedulesPlugin).not.toHaveBeenCalled();
});

// Recovery when an iOS save or Screen Time call fails, or two changes overlap.
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { initializeIOSBlockingState, reconcileIOSOnForeground, runExpiryOnce } from '../../src/blocking-platform.js';
import { resumePausedBlock, startManualBlock, stopFocusSpaceTarget } from '../../src/confirm-modals.js';
import { CURRENT_EULA_REVISION } from '../../src/onboarding.js';
import { syncBlockingState } from '../../src/persistence.js';
import * as renderModule from '../../src/render.js';
import { performOverrideAll } from '../../src/settings.js';
import { state } from '../../src/state.js';
import { tauriAPI } from '../../src/tauri-api.js';

const KEYS = ['appData', 'isIOS', 'lastBlockedDomains', 'screentimeAuthorized', 'startupInitializationComplete'];
let previous;
let calls;
beforeEach(() => {
    previous = Object.fromEntries(KEYS.map(key => [key, state[key]]));
    Object.assign(state, {
        isIOS: true, lastBlockedDomains: new Set(), screentimeAuthorized: true, startupInitializationComplete: true,
        appData: {
            blocklists: ['a', 'b'].map(id => ({ id, name: id, websites: [id + '.invalid'] })),
            activeBlocks: [], schedules: [], settings: { eulaAcceptedRevision: CURRENT_EULA_REVISION },
        },
    });
    calls = {};
    for (const name of ['saveData', 'screentimeStartBlock', 'screentimeClearBlock', 'screentimeClearManualBlock',
        'screentimeCancelResume', 'screentimeSetStartWarnings', 'setSchedulesPlugin', 'screentimeRefreshActivityTokens']) {
        calls[name] = vi.spyOn(tauriAPI, name).mockResolvedValue({ success: true });
    }
    calls.checkAuth = vi.spyOn(tauriAPI, 'screentimeCheckAuth').mockResolvedValue({ granted: true, status: 'approved' });
    calls.alert = vi.spyOn(window, 'alert').mockImplementation(() => {});
    vi.spyOn(renderModule, 'render').mockImplementation(() => {});
});
afterEach(() => { Object.assign(state, previous); });

function addBlock(id, extra = {}) {
    const now = Date.now();
    const block = { id: 'block-' + id, blocklistId: id, startTime: now - 1000, endTime: now + 3_600_000, ...extra };
    state.appData.activeBlocks.push(block);
    return block;
}
const timedPause = () => ({ isPaused: true, pauseEndTime: Date.now() + 600_000 });
const lastPolicy = () => calls.screentimeStartBlock.mock.calls.at(-1)[0].domains;

test('a block Screen Time refuses is never recorded', async () => {
    calls.screentimeStartBlock.mockImplementation(async () => {
        expect(state.appData.activeBlocks).toEqual([]);
        return { success: false, error: 'refused' };
    });
    expect(await startManualBlock('a')).toBe(false);
    expect(state.appData.activeBlocks).toEqual([]);
    expect(calls.saveData).not.toHaveBeenCalled();
    expect(calls.alert).toHaveBeenCalledOnce();
});

test('a start that cannot be saved puts the earlier policy back', async () => {
    const running = addBlock('b');
    calls.saveData.mockRejectedValueOnce(new Error('disk full'));
    expect(await startManualBlock('a')).toBe(false);
    expect(state.appData.activeBlocks).toEqual([running]);
    expect(calls.screentimeStartBlock).toHaveBeenCalledTimes(2);
    expect(lastPolicy()).toEqual(['b.invalid']);
    expect(calls.alert).toHaveBeenCalledOnce();
});

test('a resume that cannot be saved keeps the pause and its restart', async () => {
    const block = addBlock('a', timedPause());
    const original = { ...block };
    calls.saveData.mockRejectedValueOnce(new Error('disk full'));
    expect(await resumePausedBlock(block)).toBe(false);
    expect(block).toEqual(original);
    expect(calls.screentimeCancelResume).not.toHaveBeenCalled();
});

test('overlapping starts end with both spaces enforced', async () => {
    // Without a queue the second start cannot see the first, and replaces it.
    expect(await Promise.all([startManualBlock('a'), startManualBlock('b')])).toEqual([true, true]);
    expect(lastPolicy()).toEqual(expect.arrayContaining(['a.invalid', 'b.invalid']));
    expect(state.appData.activeBlocks).toHaveLength(2);
});

test('a sync requested during a start waits and includes the new block', async () => {
    const gate = Promise.withResolvers();
    calls.screentimeStartBlock.mockImplementationOnce(() => gate.promise);
    const start = startManualBlock('a');
    const sync = syncBlockingState();
    await vi.waitFor(() => expect(calls.screentimeStartBlock).toHaveBeenCalledOnce());
    expect(calls.screentimeClearBlock).not.toHaveBeenCalled();
    gate.resolve({ success: true });
    await Promise.all([start, sync]);
    expect(calls.screentimeClearBlock).not.toHaveBeenCalled();
    expect(lastPolicy()).toEqual(['a.invalid']);
});

test('an operation that throws does not block the next one', async () => {
    const block = addBlock('a');
    calls.saveData.mockRejectedValueOnce(new Error('disk full'));
    await expect(stopFocusSpaceTarget({ block, minutes: 0 })).rejects.toThrow('disk full');
    expect(state.appData.activeBlocks).toEqual([block]);
    expect(await stopFocusSpaceTarget({ block, minutes: 0 })).toEqual({ kind: 'removed' });
});

test('returning to the app rebuilds the manual policy, and says so once if it cannot', async () => {
    addBlock('a');
    await reconcileIOSOnForeground();
    expect(lastPolicy()).toEqual(['a.invalid']);
    expect(calls.setSchedulesPlugin).not.toHaveBeenCalled();

    calls.screentimeStartBlock.mockResolvedValue({ success: false, error: 'unavailable' });
    await reconcileIOSOnForeground();
    await reconcileIOSOnForeground();
    expect(calls.alert).toHaveBeenCalledExactlyOnceWith(expect.stringContaining('unavailable'));
});

test('returning after granting access again also registers schedules', async () => {
    state.screentimeAuthorized = false;
    await reconcileIOSOnForeground();
    expect(calls.setSchedulesPlugin).toHaveBeenCalledOnce();
});

test.each([
    ['access is revoked', () => calls.checkAuth.mockResolvedValue({ granted: false, status: 'denied' })],
    ['startup has not finished', () => { state.startupInitializationComplete = false; }],
    ['the EULA is not accepted', () => { state.appData.settings = {}; }],
])('returning to the app leaves Screen Time alone when %s', async (_name, arrange) => {
    addBlock('a');
    arrange();
    await reconcileIOSOnForeground();
    expect(calls.screentimeStartBlock).not.toHaveBeenCalled();
    expect(calls.screentimeSetStartWarnings).toHaveBeenCalled();
});

test('a pause that ended while the app was away is enforced before the tick clears it', async () => {
    addBlock('a', { isPaused: true, pauseEndTime: Date.now() - 1000 });
    await reconcileIOSOnForeground();
    expect(lastPolicy()).toEqual(['a.invalid']);
});

test('launch keeps only the restarts of saved pauses; ordinary syncs leave restarts alone', async () => {
    const paused = addBlock('a', timedPause());
    addBlock('deleted-space', timedPause());
    await initializeIOSBlockingState();
    expect(calls.screentimeClearBlock).toHaveBeenLastCalledWith([paused.id]);
    await syncBlockingState();
    expect(calls.screentimeClearBlock).toHaveBeenLastCalledWith(undefined);

    addBlock('b');
    await initializeIOSBlockingState();
    expect(calls.screentimeStartBlock).toHaveBeenLastCalledWith(expect.objectContaining({ pausedBlockIds: [paused.id] }));
});

test('launch enforces blocks even when its cleanup cannot be saved', async () => {
    addBlock('a', { isPaused: true, pauseEndTime: Date.now() - 1000 });
    calls.saveData.mockRejectedValue(new Error('disk full'));
    await runExpiryOnce();
    expect(lastPolicy()).toEqual(['a.invalid']);
});

test('Stop all that cannot be saved changes nothing', async () => {
    const block = addBlock('a');
    const schedule = { id: 's', blocklistId: 'b', repeatType: 'forever', segments: [], ...timedPause() };
    state.appData.schedules = [schedule];
    const original = structuredClone(schedule);
    calls.saveData.mockRejectedValueOnce(new Error('disk full'));
    expect(await performOverrideAll()).toBe(false);
    expect(state.appData.activeBlocks).toEqual([block]);
    expect(state.appData.schedules).toEqual([original]);
    expect(calls.screentimeClearBlock).not.toHaveBeenCalled();
    expect(calls.screentimeCancelResume).not.toHaveBeenCalled();
    expect(calls.alert).toHaveBeenCalledOnce();
});

test('Stop all reports shields that will not clear, and a retry finishes the job', async () => {
    addBlock('a');
    calls.screentimeClearBlock.mockResolvedValueOnce({ success: false, error: 'stuck' })
        .mockResolvedValueOnce({ success: false, error: 'stuck' });
    expect(await performOverrideAll()).toBe(false);
    expect(calls.alert).toHaveBeenCalledExactlyOnceWith(expect.stringContaining('stuck'));
    expect(await performOverrideAll()).toBe(true);
    expect(calls.screentimeClearBlock).toHaveBeenLastCalledWith([]);
});

test('desktop starts still save without touching Screen Time', async () => {
    state.isIOS = false;
    vi.spyOn(tauriAPI, 'setBlockedApps').mockResolvedValue(null);
    expect(await startManualBlock('a')).toBe(true);
    expect(calls.saveData).toHaveBeenCalledOnce();
    expect(calls.screentimeStartBlock).not.toHaveBeenCalled();
});

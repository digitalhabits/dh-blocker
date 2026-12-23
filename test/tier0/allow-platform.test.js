import { afterEach, expect, test, vi } from 'vitest';
import { state } from '../../src/state.js';
import { tauriAPI } from '../../src/tauri-api.js';
import { startManualBlock } from '../../src/confirm-modals.js';
import { ALWAYS_ON_END_TIME } from '../../src/blocklist-utils.js';
import { loadData } from '../../src/persistence.js';
import * as rendering from '../../src/render.js';

const previous = { ...state };
afterEach(() => Object.assign(state, previous));

test.each([true, false])('allow-only migration and manual start respect isIOS=%s', async isIOS => {
    const allow = { id: 'a', mode: 'allowlist', websites: ['docs.invalid'], apps: [] };
    const old = { id: 'old', blocklistId: 'a', startTime: Date.now() - 90000000, endTime: ALWAYS_ON_END_TIME, isAlwaysOn: true };
    const schedule = { id: 'daily', blocklistId: 'a', repeatType: 'forever', segments: [] };
    Object.assign(state, { isIOS, screentimeAuthorized: true, activatedBlockIds: new Set() });
    vi.spyOn(tauriAPI, 'loadData').mockResolvedValue({
        blocklists: [allow], activeBlocks: [old], schedules: [schedule], settings: {},
    });
    vi.spyOn(tauriAPI, 'saveData').mockResolvedValue();
    vi.spyOn(tauriAPI, 'screentimeStartBlock').mockResolvedValue({ success: true });
    vi.spyOn(tauriAPI, 'setBlockedApps').mockResolvedValue();
    vi.spyOn(rendering, 'render').mockImplementation(() => {});
    await loadData();
    expect(state.appData.schedules).toHaveLength(isIOS ? 1 : 0);
    expect(state.appData.activeBlocks).toHaveLength(isIOS ? 1 : 0);
    state.appData.schedules = [];
    state.appData.activeBlocks = [];
    expect(await startManualBlock('a')).toBe(true);
    const [block] = state.appData.activeBlocks;
    expect(block.isAlwaysOn).toBe(isIOS);
    expect(block.endTime).toBe(isIOS ? ALWAYS_ON_END_TIME : block.startTime + 86400000);
});

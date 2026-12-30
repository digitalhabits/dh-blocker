import { expect, test, vi } from 'vitest';
import { message } from '@tauri-apps/plugin-dialog';
import { state } from '../../src/state.js';
import { tauriAPI } from '../../src/tauri-api.js';
import { setBlocklistModalMode } from '../../src/list-mode.js';
import { saveFocusSpace } from '../../src/focus-space-save.js';

vi.mock('@tauri-apps/plugin-dialog', async importOriginal => ({ ...await importOriginal(), message: vi.fn() }));

function preparePausedSpace() {
    document.body.innerHTML = '<input id="blocklist-name" value="Work"><input id="override-type" value="random-words"><textarea id="custom-override-text"></textarea><input id="override-count" value="10"><input id="show-item-details-checkbox" type="checkbox">';
    const now = Date.now();
    const lists = ['editing', 'running'].map(id => ({ id, mode: 'allowlist', websites: [id + '.invalid'], apps: [] }));
    const activeBlocks = lists.map(({ id }) => ({ id, blocklistId: id, startTime: now - 1000, endTime: now + 60000 }));
    Object.assign(activeBlocks[0], { isPaused: true, pauseEndTime: now + 30000 });
    Object.assign(state, { isIOS: true, editingBlocklistId: 'editing', editorKind: 'manual',
        appData: { blocklists: lists, activeBlocks, schedules: [], settings: {} } });
    setBlocklistModalMode('allowlist');
    const save = vi.spyOn(tauriAPI, 'saveData').mockRejectedValue(new Error('invalid edit reached persistence'));
    return { lists, save };
}

test('saving a paused manual allowlist checks the union before the timed restart', async () => {
    const { lists, save } = preparePausedSpace();
    await saveFocusSpace({ appInput: { value: '' }, websiteInput: { value: '' }, apps: [],
        websites: Array.from({ length: 50 }, (_, i) => i + '.invalid') });
    expect(message).toHaveBeenCalledOnce();
    expect(save).not.toHaveBeenCalled();
    expect(lists[0].websites).toEqual(['editing.invalid']);
});

test.each([['manual', 'focus space'], ['daily', 'schedule']])('the iOS reselection alert names the %s save action', async (kind, target) => {
    const { save } = preparePausedSpace();
    state.editorKind = kind;
    const alert = vi.spyOn(window, 'alert').mockImplementation(() => {});
    await saveFocusSpace({ appInput: { value: '' }, websiteInput: { value: '' }, apps: [],
        websites: ['editing.invalid'], iosSelection: { applicationCount: 1, requiresReselection: true } });
    expect(alert).toHaveBeenCalledWith(expect.stringContaining('before saving this ' + target + '.'));
    expect(save).not.toHaveBeenCalled();
});

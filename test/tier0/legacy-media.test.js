import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { ask, message } from '@tauri-apps/plugin-dialog';
import { setupLegacyMediaCleanup } from '../../src/settings.js';
import { tauriAPI } from '../../src/tauri-api.js';
import { state } from '../../src/state.js';

vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: vi.fn(), message: vi.fn() }));

let previousIOS;
beforeEach(() => {
    previousIOS = state.isIOS;
    state.isIOS = false;
    document.body.innerHTML = '<div id="legacy-media-row" class="hidden"><button id="delete-legacy-media-btn"></button></div>';
});
afterEach(() => {
    state.isIOS = previousIOS;
    document.body.replaceChildren();
    vi.restoreAllMocks();
    vi.clearAllMocks();
});

test('only confirmed deletion removes old media, with retry after a disk error', async () => {
    vi.spyOn(tauriAPI, 'hasLegacyMedia').mockResolvedValue(true);
    const remove = vi.spyOn(tauriAPI, 'deleteLegacyMedia').mockRejectedValueOnce(new Error('busy')).mockResolvedValue(null);
    ask.mockResolvedValueOnce(false).mockResolvedValue(true);
    await setupLegacyMediaCleanup();
    const row = document.querySelector('#legacy-media-row');
    const button = row.querySelector('button');
    expect(row.classList.contains('hidden')).toBe(false);
    button.click();
    await vi.waitFor(() => expect(button.disabled).toBe(false));
    expect(remove).not.toHaveBeenCalled();
    button.click();
    await vi.waitFor(() => expect(message).toHaveBeenCalledOnce());
    expect(row.classList.contains('hidden')).toBe(false);
    button.click();
    await vi.waitFor(() => expect(row.classList.contains('hidden')).toBe(true));
    expect(remove).toHaveBeenCalledTimes(2);
});

test('iOS never requests desktop media access', async () => {
    state.isIOS = true;
    const probe = vi.spyOn(tauriAPI, 'hasLegacyMedia');
    await setupLegacyMediaCleanup();
    expect(probe).not.toHaveBeenCalled();
});

test('accounts without old media have no deletion prompt', async () => {
    vi.spyOn(tauriAPI, 'hasLegacyMedia').mockResolvedValue(false);
    await setupLegacyMediaCleanup();
    expect(document.querySelector('#legacy-media-row').classList.contains('hidden')).toBe(true);
    document.querySelector('button').click();
    expect(ask).not.toHaveBeenCalled();
});

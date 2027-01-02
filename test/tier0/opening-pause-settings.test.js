import { readFileSync } from 'node:fs';
import { beforeEach, expect, test, vi } from 'vitest';

const saveData = vi.fn(async () => {});
vi.mock('../../src/persistence.js', async (load) => ({ ...(await load()), saveData }));
const openInstalledAppsPicker = vi.fn();
vi.mock('../../src/apps-picker.js', async (load) => ({ ...(await load()), openInstalledAppsPicker }));

const { state } = await import('../../src/state.js');
const { setupOpeningPause } = await import('../../src/opening-pause.js');
const { tauriAPI } = await import('../../src/tauri-api.js');
const { getOpeningPause, openingPauseHasUnsavedEdits, renderOpeningPauseSettings } = await import('../../src/opening-pause-settings.js');

const byId = (id) => document.getElementById(id);
const save = () => byId('opening-pause-save').click();
const page = new DOMParser().parseFromString(readFileSync('src/index.html', 'utf8'), 'text/html');

beforeEach(async () => {
    vi.clearAllMocks();
    state.isIOS = false;
    state.selectedBlocklistId = null;
    state.appData = { blocklists: [], activeBlocks: [], schedules: [], settings: {} };
    document.body.replaceChildren(...['main-content', 'app-picker-modal', 'editor-discard-modal'].map((id) => document.importNode(page.getElementById(id), true)));
    await setupOpeningPause();
    byId('opening-pause-row').click();
    await vi.waitFor(() => expect(byId('opening-pause-panel').classList.contains('hidden')).toBe(false));
});

test('websites are cleaned, added once, and can be removed', async () => {
    const add = (text) => { byId('opening-pause-website').value = text; byId('opening-pause-add-website').click(); };
    add('https://www.reddit.com/r/all');
    add('reddit.com');
    save();
    expect(getOpeningPause().websites).toEqual(['reddit.com']);
    expect(saveData).toHaveBeenCalledTimes(1);
    expect(byId('opening-pause-detail').textContent).toContain('1 website');

    add('not a website');
    save();
    expect(saveData).toHaveBeenCalledTimes(1);

    byId('opening-pause-website').value = '';
    byId('opening-pause-websites').querySelector('.tag-remove').click();
    save();
    expect(getOpeningPause().websites).toEqual([]);
    expect(byId('opening-pause-detail').textContent).toBe('Off');
});

test('apps come from the picker, next to the ones already chosen', () => {
    state.appData.settings.openingPause = { apps: ['Slack'] };
    byId('opening-pause-add-apps').click();
    const { chosen, onAdd } = openInstalledAppsPicker.mock.calls[0][0];
    expect(chosen).toEqual(['Slack']);
    onAdd(['WhatsApp']);
    save();
    expect(getOpeningPause().apps).toEqual(['Slack', 'WhatsApp']);
});

test('the wait is shown while sliding', () => {
    const wait = byId('opening-pause-wait');
    wait.value = '25';
    wait.dispatchEvent(new Event('input'));
    expect(byId('opening-pause-wait-value').textContent).toBe('25 seconds');
    wait.dispatchEvent(new Event('change'));
    save();
    expect(getOpeningPause().seconds).toBe(25);
});

test('a ready-made list adds only what is not there yet', () => {
    state.appData.settings.openingPause = { websites: ['reddit.com'] };
    byId('opening-pause-lists-menu').querySelector('[data-preset="social-media"]').click();
    save();
    const { websites } = getOpeningPause();
    expect(websites[0]).toBe('reddit.com');
    expect(websites).toContain('instagram.com');
    expect(new Set(websites).size).toBe(websites.length);
});

test('"tomorrow" is kept, and not mistaken for nothing chosen', () => {
    const again = byId('opening-pause-again');
    again.value = '0';
    again.dispatchEvent(new Event('change'));
    save();
    expect(getOpeningPause().pauseAgainMinutes).toBe(0);
    expect(again.selectedOptions[0].textContent).toBe('tomorrow');
});

test('nothing is saved before Save, and leaving asks first', async () => {
    const message = byId('opening-pause-message');
    expect(byId('opening-pause-save').disabled).toBe(true);
    message.value = 'Why?';
    message.dispatchEvent(new Event('input'));
    expect(byId('opening-pause-save').disabled).toBe(false);
    expect(byId('opening-pause-pending-bar').classList.contains('is-clean')).toBe(false);
    expect(getOpeningPause().message).toBe('');

    byId('opening-pause-back').click();
    await vi.waitFor(() => expect(byId('editor-discard-modal').classList.contains('hidden')).toBe(false));
    expect(byId('editor-discard-body').textContent).toContain('Pause before opening');
    byId('cancel-editor-discard-btn').click();
    await Promise.resolve();
    expect(byId('opening-pause-panel').classList.contains('hidden')).toBe(false);
    expect(message.value).toBe('Why?');

    byId('opening-pause-back').click();
    byId('confirm-editor-discard-btn').click();
    await vi.waitFor(() => expect(byId('opening-pause-panel').classList.contains('hidden')).toBe(true));
    expect(openingPauseHasUnsavedEdits()).toBe(false);
    expect(saveData).not.toHaveBeenCalled();
});

test('a website still in the field is added on Save', () => {
    const website = byId('opening-pause-website');
    website.value = 'reddit.com';
    website.dispatchEvent(new Event('input'));
    save();
    expect(getOpeningPause().websites).toEqual(['reddit.com']);
});

test('on a Mac without Accessibility access, paused apps come with a note about moving them', async () => {
    const hidden = () => byId('opening-pause-drag-note').classList.contains('hidden');
    const trusted = vi.spyOn(tauriAPI, 'accessibilityTrusted').mockResolvedValue(false);
    const choose = (apps) => { state.appData.settings.openingPause = { apps }; renderOpeningPauseSettings(); };
    state.isMacOSDesktop = true;
    choose([]);
    await Promise.resolve();
    expect(hidden()).toBe(true);
    choose(['Slack']);
    await vi.waitFor(() => expect(hidden()).toBe(false));
    trusted.mockResolvedValue(true);
    choose(['Slack']);
    await vi.waitFor(() => expect(hidden()).toBe(true));
    state.isMacOSDesktop = false;
});

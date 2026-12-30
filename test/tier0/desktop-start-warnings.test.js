import { beforeEach, expect, test, vi } from 'vitest';

const tauriAPI = { setStartWarningTexts: vi.fn(async () => {}) };
const saveData = vi.fn(async () => {});
vi.mock('../../src/tauri-api.js', () => ({ tauriAPI }));
vi.mock('../../src/persistence.js', () => ({ saveData }));
vi.mock('../../src/blocking-platform.js', () => ({ updateOnboardingVisibility: vi.fn() }));

const { state } = await import('../../src/state.js');
const { applyStartWarningsLanguage, setupStartWarningsToggle } = await import('../../src/ios-start-warnings.js');
const input = () => document.getElementById('settings-start-warnings-input');

beforeEach(() => {
    document.body.innerHTML = `<div id="settings-start-warnings-row" class="hidden">
        <label id="settings-start-warnings-switch"><input type="checkbox" id="settings-start-warnings-input"></label>
        <span id="settings-start-warnings-denied" class="hidden"></span></div>`;
    state.isIOS = false;
    state.notificationPermission = null;
    state.appData = { settings: { language: 'da' }, blocklists: [], activeBlocks: [] };
    vi.clearAllMocks();
});

test('desktop shows the switch, on by default, and sends the wording in the chosen language', () => {
    applyStartWarningsLanguage();
    expect(document.getElementById('settings-start-warnings-row').classList.contains('hidden')).toBe(false);
    expect(input().checked).toBe(true);
    const texts = tauriAPI.setStartWarningTexts.mock.calls[0][0];
    expect(texts.startTitleFmt).toBe('{name} starter om 2 minutter');
    expect(Object.values(texts).every(Boolean)).toBe(true);
});

test('switching it off on desktop saves the setting', async () => {
    setupStartWarningsToggle();
    input().checked = false;
    input().dispatchEvent(new Event('change'));
    await vi.waitFor(() => expect(saveData).toHaveBeenCalled());
    expect(state.appData.settings.startWarningsEnabled).toBe(false);
});

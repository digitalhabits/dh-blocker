import { beforeEach, expect, test, vi } from 'vitest';

vi.mock('../../src/app.js', () => ({}));

const { state } = await import('../../src/state.js');
const { updateOverrideAllButtonVisibility } = await import('../../src/settings.js');

const toggle = () => document.getElementById('settings-enforcement-toggle-input');
const grace = () => document.getElementById('grace-seconds-input');
const tooltip = () => document.querySelector('.enforcement-switch-tooltip');

beforeEach(() => {
    document.body.innerHTML = `
        <label class="enforcement-switch-with-tip">
            <input type="checkbox" id="settings-enforcement-toggle-input" class="enforcement-toggle-input" checked>
            <span class="enforcement-switch-tooltip hidden"></span>
        </label>
        <div id="settings-grace-row"><span id="settings-grace-input-wrap"><input id="grace-seconds-input"></span></div>`;
    state.appData.schedules = [];
    state.appData.activeBlocks = [{ blocklistId: 'a', startTime: 0, endTime: Date.now() + 60_000 }];
    updateOverrideAllButtonVisibility();
});

test('the auto-close switch locks and unlocks as blocks start and stop, with Settings open', () => {
    expect(toggle().disabled).toBe(true);
    expect(tooltip().classList.contains('hidden')).toBe(false);

    state.appData.activeBlocks = [];
    updateOverrideAllButtonVisibility();

    expect(toggle().disabled).toBe(false);
    expect(tooltip().classList.contains('hidden')).toBe(true);
    expect(grace().disabled).toBe(false);
});

test('a switch that is off can be turned on while a block runs', () => {
    toggle().checked = false;
    updateOverrideAllButtonVisibility();

    expect(toggle().disabled).toBe(false);
});

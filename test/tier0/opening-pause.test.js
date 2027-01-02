import { readFileSync } from 'node:fs';
import { beforeEach, expect, test, vi } from 'vitest';

const tauriAPI = { screentimeOpeningPause: vi.fn() };
vi.mock('../../src/tauri-api.js', () => ({ tauriAPI }));

const { state } = await import('../../src/state.js');
const { setupOpeningPause } = await import('../../src/opening-pause.js');

const row = () => document.getElementById('opening-pause-row');
const detail = () => document.getElementById('opening-pause-detail').textContent;

beforeEach(() => {
    state.isIOS = true;
    tauriAPI.screentimeOpeningPause.mockReset();
    document.body.innerHTML = '<button id="opening-pause-row" class="hidden"><span id="opening-pause-title"></span><span id="opening-pause-detail"></span></button>';
});

test('the row says what the pause covers, also after its settings close', async () => {
    tauriAPI.screentimeOpeningPause.mockResolvedValue({ supported: true, appCount: 0, seconds: 10 });
    await setupOpeningPause();
    expect(row().classList.contains('hidden')).toBe(false);
    expect(detail()).toBe('Off');

    tauriAPI.screentimeOpeningPause.mockResolvedValue({ supported: true, appCount: 3, seconds: 20 });
    row().click();
    await vi.waitFor(() => expect(detail()).toBe('3 apps · 20 seconds'));
    expect(tauriAPI.screentimeOpeningPause).toHaveBeenLastCalledWith(true);
});

test('the row stays hidden where a pause is not possible', async () => {
    tauriAPI.screentimeOpeningPause.mockResolvedValue({ supported: false, appCount: 0, seconds: 0 });
    await setupOpeningPause();
    expect(row().classList.contains('hidden')).toBe(true);
});

test('the app and its extensions share one definition of the pause', () => {
    const read = (path) => readFileSync(`${path}/OpeningPauseStore.swift`, 'utf8');
    expect(read('tauri-plugin-screentime/ios/Sources')).toBe(read('src-tauri/gen/apple/Shared'));
});

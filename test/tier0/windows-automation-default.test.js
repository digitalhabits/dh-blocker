import { beforeEach, expect, test, vi } from 'vitest';

// Fresh Windows installs start every browser on Automation; existing installs keep the extension default.

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({
    getCurrentWindow: () => ({ onFocusChanged: async () => () => {} }),
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: vi.fn() }));

beforeEach(() => vi.resetModules());

const ALL = { chrome: 'automation', edge: 'automation', brave: 'automation', firefox: 'automation' };

// Returns what the backend has saved, which is what enforcement reads.
const firstLoad = async (settings, { windows = true } = {}) => {
    const { invoke } = await import('@tauri-apps/api/core');
    const saved = { ...settings.blockingMethods };
    invoke.mockImplementation(async (cmd, args) => {
        if (cmd === 'load_data') return { blocklists: [], activeBlocks: [], schedules: [], settings: structuredClone(settings) };
        if (cmd === 'set_blocking_method') saved[args.browser] = args.method;
        return cmd === 'set_blocking_method' ? { ...saved } : [];
    });
    const { state } = await import('../../src/state.js');
    state.isWindowsDesktop = windows;
    await (await import('../../src/persistence.js')).loadData();
    expect(state.appData.settings.blockingMethods ?? {}).toEqual(saved);
    return saved;
};

test('a fresh Windows install saves Automation for every browser', async () => {
    expect(await firstLoad({})).toEqual(ALL);
});

test('an existing install is left alone', async () => {
    expect(await firstLoad({ eulaAcceptedRevision: 1, onboardingComplete: true })).toEqual({});
});

test('a saved choice wins', async () => {
    expect(await firstLoad({ blockingMethods: { chrome: 'extension' } })).toEqual({ ...ALL, chrome: 'extension' });
});

test('other platforms are untouched', async () => {
    expect(await firstLoad({}, { windows: false })).toEqual({});
});

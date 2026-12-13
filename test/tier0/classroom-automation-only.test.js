import { beforeEach, describe, expect, test, vi } from 'vitest';
import { AUTOMATION_ONLY } from '@app-edition';

// Classroom blocks websites through Automation and Accessibility only. Both
// editions answer to the one browser connection the extension uses, so a
// Classroom that used it would take it from the ordinary Blocker. This is the
// UI's copy of the rule in src-tauri/src/blocking_method.rs.
//
// Run as the Classroom edition: pnpm exec vitest run --mode classroom

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => []) }));
vi.mock('@tauri-apps/api/window', () => ({
    getCurrentWindow: () => ({ onFocusChanged: async () => () => {} }),
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: vi.fn() }));

const EVERYTHING_ON_EXTENSION = { safari: 'extension', chrome: 'extension', edge: 'extension', brave: 'extension', firefox: 'extension' };

const load = async ({ mac }) => {
    const { state } = await import('../../src/state.js');
    state.isMacOSDesktop = mac;
    state.isWindowsDesktop = !mac;
    state.appData = { settings: { blockingMethods: EVERYTHING_ON_EXTENSION } };
    return import('../../src/enforcement.js');
};

describe.runIf(AUTOMATION_ONLY)('Classroom never uses the extension', () => {
    beforeEach(() => vi.resetModules());

    test('on macOS a saved extension choice is ignored and not offered', async () => {
        const e = await load({ mac: true });
        for (const key of ['safari', 'chrome', 'edge', 'brave']) {
            expect(e.browserBlockingMethod(key)).toBe('automation');
            expect(e.methodOptionsForKey(key)).toEqual(['automation']);
            expect(e.methodIsValidForKey(key, 'extension')).toBe(false);
        }
        expect(e.browserBlockingMethod('firefox')).toBe('accessibility');
        expect(e.methodOptionsForKey('firefox')).toEqual(['accessibility']);
    });

    test('on Windows a saved extension choice is ignored and not offered', async () => {
        const e = await load({ mac: false });
        for (const key of ['chrome', 'edge', 'brave', 'firefox']) {
            expect(e.browserBlockingMethod(key)).toBe('automation');
            expect(e.methodOptionsForKey(key)).toEqual(['automation']);
        }
    });
});

describe.runIf(!AUTOMATION_ONLY)('the ordinary Blocker keeps the extension', () => {
    beforeEach(() => vi.resetModules());

    test('a saved extension choice is honoured on both platforms', async () => {
        const mac = await load({ mac: true });
        expect(mac.browserBlockingMethod('chrome')).toBe('extension');
        expect(mac.browserBlockingMethod('firefox')).toBe('extension');
        vi.resetModules();
        const windows = await load({ mac: false });
        expect(windows.browserBlockingMethod('chrome')).toBe('extension');
    });
});

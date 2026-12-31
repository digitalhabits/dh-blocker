import { beforeEach, describe, expect, test, vi } from 'vitest';

// The setup screen offers Skip until a browser is allowed, then Continue. A
// closed browser cannot be checked, and must not read as allowed: people would
// be waved through with nothing blocking yet.

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({
    getCurrentWindow: () => ({ onFocusChanged: async () => () => {} }),
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: vi.fn() }));

const browsers = { safari: { installed: true }, chrome: { installed: true }, firefox: { installed: true } };

const setup = async ({ safari = 'unknown', safariRunning = true, trusted = false } = {}) => {
    const { invoke } = await import('@tauri-apps/api/core');
    invoke.mockImplementation(async (cmd) => {
        if (cmd === 'accessibility_trusted') return trusted;
        if (cmd === 'web_automation_permission_status') {
            return [
                { label: 'Safari', state: safari, running: safariRunning },
                { label: 'Chrome', state: 'unknown', running: false },
            ];
        }
        return null;
    });
    document.body.innerHTML = `
        <div id="migration-post-title-row" class="hidden"></div><div id="migration-post-header"></div>
        <div class="migration-post-actions"><button id="migration-done-btn"></button><button id="migration-skip-btn"></button></div>`;
    const { state } = await import('../../src/state.js');
    state.isMacOSDesktop = true;
    state.appData = { settings: { blockingMethods: { firefox: 'accessibility' } } };
    const e = await import('../../src/enforcement.js');
    await e.refreshAutomationPermissionStatus({ force: true });
    e.syncMigrationPostHeader({ browsers });
    const hidden = (id) => document.getElementById(id).classList.contains('hidden');
    return { skip: !hidden('migration-skip-btn'), done: !hidden('migration-done-btn') };
};

describe('macOS browser setup buttons', () => {
    beforeEach(() => vi.resetModules());

    test('only Skip while nothing is allowed', async () => {
        expect(await setup()).toEqual({ skip: true, done: false });
    });

    test('only Skip when every browser is closed and unchecked', async () => {
        expect(await setup({ safariRunning: false })).toEqual({ skip: true, done: false });
    });

    test('only Continue once one browser is allowed', async () => {
        expect(await setup({ safari: 'granted' })).toEqual({ skip: false, done: true });
        vi.resetModules();
        expect(await setup({ trusted: true })).toEqual({ skip: false, done: true });
    });
});

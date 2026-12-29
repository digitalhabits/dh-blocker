import { afterEach, expect, test, vi } from 'vitest';
import { SETTINGS_TRANSLATIONS as T } from '../../src/i18n.js';
import { buildDefaultWarningSummaryHtml, warningCopyKey } from '../../src/schedule-overlay.js';
import { state } from '../../src/state.js';

// Windows minimises blocked apps where macOS hides them. The card must say
// which, because it is what the user decides to save their work on.

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({
    getCurrentWindow: () => ({ onFocusChanged: async () => () => {} }),
}));
vi.mock('@tauri-apps/api/webview', () => ({ getCurrentWebview: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: vi.fn(), message: vi.fn(), open: vi.fn() }));

afterEach(() => { state.isWindowsDesktop = false; });

test('the block-start card says minimise on Windows and hide on macOS', () => {
    const summary = () => buildDefaultWarningSummaryHtml(['Notepad'], 'Work', 'Go');
    expect(summary()).toContain('then we’ll hide it.');
    state.isWindowsDesktop = true;
    expect(summary()).toContain('then we’ll minimise it. If that doesn’t work, we’ll close it.');
});

// A missing key falls back or prints the raw key, only on Windows and only in that language.
test.each(Object.keys(T))('%s has Windows copy for every warning that says hide', (lang) => {
    state.isWindowsDesktop = true;
    const keys = Object.keys(T.en).filter((key) => !key.includes('Windows')
        && /^appBlocking(WarningSummary|AllowlistAction\w+[^o]Warned|Closedown)/.test(key));
    expect(keys).toHaveLength(9);
    expect(keys.filter((key) => !T[lang][warningCopyKey(key)])).toEqual([]);
});

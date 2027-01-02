import { beforeEach, describe, expect, test, vi } from 'vitest';

const tauriAPI = { openAppPicker: vi.fn() };
const pushModalUndo = vi.fn();

vi.mock('../../src/tauri-api.js', () => ({ tauriAPI }));
vi.mock('../../src/app.js', () => ({ pushModalUndo }));
const ensureInstalledAppsCache = vi.fn(async () => {});
vi.mock('../../src/blocking-platform.js', () => ({ ensureInstalledAppsCache }));

const { state } = await import('../../src/state.js');
const { appOwnNamesToSave, canOfferTypedAppName, openInstalledAppsPicker } = await import('../../src/apps-picker.js');
const { setBlocklistModalMode } = await import('../../src/list-mode.js');

// What the file dialog gives back for these app names.
const browsed = (names) => names.map((name) => ({ name }));
const modal = () => document.getElementById('app-picker-modal');
const row = (name) => document.querySelector(`#app-picker-list input[data-process="${name}"]`);

beforeEach(() => {
    document.body.classList.remove("windows");
    state.isIOS = false;
    document.body.innerHTML = `
        <div id="app-picker-modal" class="hidden">
            <h3 id="app-picker-title">Select Apps to Block</h3>
            <input id="app-picker-search">
            <div id="app-picker-list"></div>
            <button id="app-picker-browse-btn"></button>
            <button id="app-picker-cancel-btn"></button>
            <button id="app-picker-add-btn"></button>
        </div>`;
    state.isAndroid = false;
    state.isMacOSDesktop = false;
    state.installedAppsCache = [
        { display_name: 'Google Chrome', process_name: 'Google Chrome' },
        { display_name: 'Slack', process_name: 'Slack' },
    ];
    window.modalApps = [];
    window.renderModalTags = vi.fn();
    pushModalUndo.mockClear();
});

test('browsing manually keeps earlier ticks and adds nothing until Add Selected', async () => {
    await openInstalledAppsPicker();
    row('Slack').click();

    tauriAPI.openAppPicker.mockResolvedValue(browsed(['Photoshop', 'Google Chrome']));
    await document.getElementById('app-picker-browse-btn').onclick();

    // Still open, nothing written to the editor behind the user's back.
    expect(modal().classList.contains('hidden')).toBe(false);
    expect(window.modalApps).toEqual([]);
    expect(pushModalUndo).not.toHaveBeenCalled();
    // The earlier tick survives; the browsed apps arrive ticked, the unlisted one as a new row.
    expect(row('Slack').checked).toBe(true);
    expect(row('Photoshop').checked).toBe(true);
    expect(row('Google Chrome').checked).toBe(true);

    document.getElementById('app-picker-add-btn').click();
    expect(window.modalApps.sort()).toEqual(['Google Chrome', 'Photoshop', 'Slack']);
    expect(pushModalUndo).toHaveBeenCalledTimes(1);
    expect(modal().classList.contains('hidden')).toBe(true);
});

test('browsing manually cannot select the blocker itself', async () => {
    await openInstalledAppsPicker();
    tauriAPI.openAppPicker.mockResolvedValue(browsed(['Digital Habits Blocker']));
    await document.getElementById('app-picker-browse-btn').onclick();

    expect(row('Digital Habits Blocker')).toBeNull();
    expect(document.getElementById('app-picker-add-btn').disabled).toBe(true);
});

test('a browsed macOS bundle ticks its installed executable exactly once', async () => {
    state.isMacOSDesktop = true;
    state.installedAppsCache.push({ display_name: 'Visual Studio Code', process_name: 'Code' });
    await openInstalledAppsPicker();
    row('Slack').click();

    tauriAPI.openAppPicker.mockResolvedValue(browsed(['Visual Studio Code', 'visual studio code']));
    await document.getElementById('app-picker-browse-btn').onclick();

    expect(row('Code').checked).toBe(true);
    expect(document.getElementById('app-picker-add-btn').textContent).toBe('Add Selected (2)');
    expect(window.modalApps).toEqual([]);
    document.getElementById('app-picker-add-btn').click();
    expect(window.modalApps).toEqual(['Slack', 'Code']);
    expect(pushModalUndo).toHaveBeenCalledTimes(1);
    pushModalUndo.mock.calls[0][1]();
    expect(window.modalApps).toEqual([]);
});

test('browsing matches Windows executable stems, even when a shortcut has the same label', async () => {
    state.installedAppsCache.push({ display_name: 'Contoso', process_name: 'ContosoLauncher' });
    await openInstalledAppsPicker();

    tauriAPI.openAppPicker.mockResolvedValue(browsed(['Contoso', 'CONTOSO', 'contosolauncher']));
    await document.getElementById('app-picker-browse-btn').onclick();

    expect(row('Contoso')?.checked).toBe(true);
    expect(row('ContosoLauncher').checked).toBe(true);
    expect(document.getElementById('app-picker-add-btn').textContent).toBe('Add Selected (2)');
    document.getElementById('app-picker-cancel-btn').click();
    expect(window.modalApps).toEqual([]);
    expect(pushModalUndo).not.toHaveBeenCalled();
});

const installed = [
    { display_name: 'Google Chrome', process_name: 'Google Chrome' },
    { display_name: 'Xcode', process_name: 'Xcode' },
];

describe('offering to add an app the scan missed', () => {
    test('offered only when the search found nothing', () => {
        expect(canOfferTypedAppName('Photoshop', installed)).toBe(true);
        expect(canOfferTypedAppName('  Xcode  ', installed)).toBe(false);
        expect(canOfferTypedAppName('google chrome', installed)).toBe(false);
        expect(canOfferTypedAppName('   ', installed)).toBe(false);
    });

    test('the blocker itself is refused however it is spelled', () => {
        // Blocking it would take enforcement down with it, so this path must not
        // hand the user a way in that the installed list already refuses.
        for (const name of ['Digital Habits Blocker', 'digital habits: blocker', 'ReDD Blocker', 'redd-block']) {
            expect(canOfferTypedAppName(name, installed)).toBe(false);
        }
    });
});


test('Windows typed names recognise an optional .exe suffix', async () => {
    document.body.classList.add('windows');
    state.installedAppsCache.push({ display_name: 'Visual Studio Code', process_name: 'Code' });
    await openInstalledAppsPicker();
    const search = document.getElementById('app-picker-search');
    const fill = (value) => {
        search.value = value;
        search.dispatchEvent(new Event('input'));
    };
    fill('Code.EXE');
    expect(row('Code')).not.toBeNull();
    expect(document.querySelector('.app-picker-add-typed')).toBeNull();
    fill('redd-block.exe');
    expect(document.querySelector('.app-picker-add-typed')).toBeNull();
    fill('unlisted.exe');
    search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }));
    expect(row('unlisted')?.checked).toBe(true);
    document.getElementById('app-picker-add-btn').click();
    expect(window.modalApps).toEqual(['unlisted']);
});

test('typed entries retain ticks, escape markup, and commit in one undo step', async () => {
    state.isMacOSDesktop = true;
    await openInstalledAppsPicker();
    row('Slack').click();
    const search = document.getElementById('app-picker-search');
    search.value = '<missing app>';
    search.dispatchEvent(new Event('input'));
    expect(document.querySelector('#app-picker-list missing')).toBeNull();
    document.querySelector('.app-picker-add-typed').click();
    expect(row('<missing app>').checked).toBe(true);
    expect(row('Slack').checked).toBe(true);
    expect(window.modalApps).toEqual([]);
    document.getElementById('app-picker-add-btn').click();
    expect(window.modalApps).toEqual(['Slack', '<missing app>']);
    expect(pushModalUndo).toHaveBeenCalledTimes(1);
    pushModalUndo.mock.calls[0][1]();
    expect(window.modalApps).toEqual([]);
});

test('cancelling discards a typed entry', async () => {
    await openInstalledAppsPicker();
    const search = document.getElementById('app-picker-search');
    search.value = 'MissingApp';
    search.dispatchEvent(new Event('input'));
    document.querySelector('.app-picker-add-typed').click();
    document.getElementById('app-picker-cancel-btn').click();
    expect(window.modalApps).toEqual([]);
    expect(pushModalUndo).not.toHaveBeenCalled();
});

test.each(['isAndroid', 'isIOS'])('typed entries are unavailable on %s', async (platform) => {
    state[platform] = true;
    await openInstalledAppsPicker();
    const search = document.getElementById('app-picker-search');
    search.value = 'MissingApp';
    search.dispatchEvent(new Event('input'));
    expect(document.querySelector('.app-picker-add-typed')).toBeNull();
    search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }));
    expect(document.getElementById('app-picker-add-btn').disabled).toBe(true);
});

test('the title says allow in an allow space and block in a block space', async () => {
    const title = () => document.getElementById('app-picker-title').textContent;

    setBlocklistModalMode('allowlist');
    await openInstalledAppsPicker();
    expect(title()).toBe('Select Apps to Allow');

    // The same picker element is reused, so the wording must switch back.
    setBlocklistModalMode('blocklist');
    await openInstalledAppsPicker();
    expect(title()).toBe('Select Apps to Block');
});

test('Enter ticks and unticks the focused app', async () => {
    await openInstalledAppsPicker();
    const add = document.getElementById('app-picker-add-btn');
    const enter = (init) => row('Slack').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ...init }));
    enter();
    expect(row('Slack').checked).toBe(true);
    expect(add.textContent).toBe('Add Selected (1)');
    enter({ repeat: true });
    expect(row('Slack').checked).toBe(true);
    enter();
    expect(row('Slack').checked).toBe(false);
    expect(add.disabled).toBe(true);
});

describe('an app installed while Blocker is running', () => {
    const game = { display_name: 'PvZ Replanted', process_name: 'PvZ Replanted' };
    let finishScan;

    beforeEach(() => {
        ensureInstalledAppsCache.mockImplementation(({ refresh = false } = {}) => (refresh
            ? new Promise((resolve) => {
                finishScan = () => {
                    state.installedAppsCache = [...state.installedAppsCache, game];
                    resolve();
                };
            })
            : Promise.resolve()));
        return () => ensureInstalledAppsCache.mockImplementation(async () => {});
    });

    test('turns up in the open list and keeps the search and the ticks', async () => {
        await openInstalledAppsPicker();
        // The known apps are there without waiting for the scan.
        row('Slack').click();
        const search = document.getElementById('app-picker-search');
        search.value = 'plan';
        search.dispatchEvent(new Event('input'));
        expect(row('PvZ Replanted')).toBeNull();

        finishScan();
        await vi.waitFor(() => expect(row('PvZ Replanted')).not.toBeNull());
        expect(row('Slack')).toBeNull();
        row('PvZ Replanted').click();
        document.getElementById('app-picker-add-btn').click();
        expect(window.modalApps.sort()).toEqual(['PvZ Replanted', 'Slack']);
    });

    test('does not redraw a list that was closed before the scan was done', async () => {
        await openInstalledAppsPicker();
        document.getElementById('app-picker-cancel-btn').click();
        const before = document.getElementById('app-picker-list').innerHTML;
        finishScan();
        await new Promise((resolve) => setTimeout(resolve));
        expect(document.getElementById('app-picker-list').innerHTML).toBe(before);
    });
});

test('a browsed macOS app listed under a translated name ticks that row', async () => {
    state.isMacOSDesktop = true;
    state.installedAppsCache.push({ display_name: 'Noter', process_name: 'Notes' });
    await openInstalledAppsPicker();
    tauriAPI.openAppPicker.mockResolvedValue(browsed(['Notes']));
    await document.getElementById('app-picker-browse-btn').onclick();

    expect(document.querySelectorAll('#app-picker-list input[data-process="Notes"]')).toHaveLength(1);
    expect(row('Notes').checked).toBe(true);
});

test('the line below the list shows where the app you point at is installed', async () => {
    document.getElementById('app-picker-modal').insertAdjacentHTML('beforeend', '<p id="app-picker-path"></p>');
    const line = () => document.getElementById('app-picker-path').textContent;
    state.installedAppsCache = [
        { display_name: 'Mail', process_name: 'Mail', path: '/System/Applications/Mail.app' },
        { display_name: 'Notes', process_name: 'Notes', path: '/System/Applications/Notes.app' },
    ];
    await openInstalledAppsPicker();
    const hint = line();

    row('Mail').closest('label').dispatchEvent(new Event('mouseenter'));
    expect(line()).toBe('/System/Applications/Mail.app');
    row('Notes').dispatchEvent(new Event('focusin', { bubbles: true }));
    expect(line()).toBe('/System/Applications/Notes.app');

    // A new search clears a path whose app may no longer be listed.
    const search = document.getElementById('app-picker-search');
    search.value = 'Photoshop';
    search.dispatchEvent(new Event('input'));
    expect(line()).toBe(hint);

    // An app typed in by hand has no path, so it must not keep the last one's.
    document.querySelector('.app-picker-add-typed').click();
    row('Notes').dispatchEvent(new Event('focusin', { bubbles: true }));
    row('Photoshop').dispatchEvent(new Event('focusin', { bubbles: true }));
    expect(line()).toBe(hint);
});

describe('what an app calls itself (Windows)', () => {
    const addSelected = () => document.getElementById('app-picker-add-btn').click();

    beforeEach(() => {
        state.pickedAppOwnNames = {};
        state.installedAppsCache = [
            { display_name: 'Git Bash', process_name: 'git-bash', own_name: 'git' },
            { display_name: 'Tauri app', process_name: 'tauri-app', own_name: '' },
            { display_name: 'Unreadable', process_name: 'unreadable' },
        ];
    });

    test('is kept for the apps picked from the list or browsed to', async () => {
        await openInstalledAppsPicker();
        row('git-bash').click();
        row('tauri-app').click();
        row('unreadable').click();
        tauriAPI.openAppPicker.mockResolvedValue([{ name: 'notepad', own_name: 'NOTEPAD' }]);
        await document.getElementById('app-picker-browse-btn').onclick();
        addSelected();

        // Empty for an app without a name inside; nothing when we could not tell.
        expect(appOwnNamesToSave(window.modalApps))
            .toEqual({ 'git-bash': 'git', 'tauri-app': '', notepad: 'NOTEPAD' });
        // Only for the apps in the space.
        expect(appOwnNamesToSave(['notepad'])).toEqual({ notepad: 'NOTEPAD' });
    });

    test('is not kept for an app that was ticked but never added', async () => {
        await openInstalledAppsPicker();
        row('git-bash').click();
        document.getElementById('app-picker-cancel-btn').click();
        expect(appOwnNamesToSave(['git-bash'])).toBeUndefined();
    });

    test('stays as saved until the app is picked again', async () => {
        const saved = { 'git-bash': 'old name', 'tauri-app': 'old name', gone: 'Gone' };
        expect(appOwnNamesToSave(['git-bash', 'tauri-app'], saved))
            .toEqual({ 'git-bash': 'old name', 'tauri-app': 'old name' });

        await openInstalledAppsPicker();
        row('git-bash').click();
        row('tauri-app').click();
        addSelected();
        expect(appOwnNamesToSave(['git-bash', 'tauri-app'], saved)).toEqual({ 'git-bash': 'git', 'tauri-app': '' });
    });

    test('adds nothing to a space saved before, or on another platform', () => {
        expect(appOwnNamesToSave(['Notes', 'Mail'])).toBeUndefined();
    });
});

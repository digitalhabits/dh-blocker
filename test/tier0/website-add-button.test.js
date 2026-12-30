import { beforeEach, expect, test, vi } from 'vitest';

const openInstalledAppsPicker = vi.fn();
vi.mock('../../src/app.js', () => ({ pushModalUndo: vi.fn() }));
vi.mock('../../src/apps-picker.js', () => ({ openInstalledAppsPicker }));
vi.mock('../../src/tauri-api.js', () => ({ tauriAPI: {} }));
vi.mock('../../src/focus-space-editor.js', () => ({ notifyEditorChanged: vi.fn() }));
vi.mock('../../src/focus-space-editor-fields.js', () => ({ setupFocusSpaceNameField: vi.fn() }));
vi.mock('../../src/blocklists.js', () => ({ isBlocklistEditFrictionRequired: () => false }));

const { setupFocusSpaceTagEditors } = await import('../../src/focus-space-tags.js');
const click = (id) => document.getElementById(id).click();
let tags;

beforeEach(() => {
    document.body.innerHTML = `<div id="modal-websites-tags"></div><div id="modal-apps-tags"></div>
        <input id="modal-website-input"><button id="modal-add-website-btn"></button><span id="website-input-error" class="hidden"></span>
        <input id="modal-app-input"><button id="modal-browse-apps-btn"></button>`;
    window.renderModalTags = vi.fn();
    openInstalledAppsPicker.mockClear();
    tags = setupFocusSpaceTagEditors();
});

test('the plus adds the typed address, like Enter', () => {
    tags.websiteInput.value = 'https://www.facebook.com/feed';
    click('modal-add-website-btn');
    expect(tags.websites).toEqual(['facebook.com']);
    expect(tags.websiteInput.value).toBe('');
});

test('"Add apps" first adds an address that was typed but not added', () => {
    tags.websiteInput.value = 'facebook.com';
    click('modal-browse-apps-btn');
    expect(tags.websites).toEqual(['facebook.com']);
    expect(openInstalledAppsPicker).toHaveBeenCalledTimes(1);
});

test('"Add apps" leaves a word that is no address alone', () => {
    tags.websiteInput.value = 'facebook';
    click('modal-browse-apps-btn');
    expect(tags.websites).toEqual([]);
    expect(tags.websiteInput.value).toBe('facebook');
});

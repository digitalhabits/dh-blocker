// The settings of "Pause before opening" on macOS and Windows, in the place and
// style of the focus-space editor, with the same Save changes bar. The choices are
// those of the native page on iPhone (OpeningPauseSettingsView.swift).
import { state } from './state.js';
import { openInstalledAppsPicker } from './apps-picker.js';
import { displayNameForBlockedApp } from './blocklist-utils.js';
import { deselectBlocklist, syncSchedulerChromeVisibility } from './confirm-modals.js';
import { enhanceSelect } from './custom-select.js';
import { requestAccessibilityGrant } from './enforcement.js';
import { confirmDiscardEditorEdits, editorHasUnsavedEdits } from './focus-space-editor.js';
import { tSettings, tSettingsFmt } from './i18n.js';
import { syncOpeningPause } from './opening-pause.js';
import { saveData } from './persistence.js';
import { tauriAPI } from './tauri-api.js';
import { processWebsiteInput, setupWebsitesImportMenu } from './website-input.js';

/** `pauseAgainMinutes`: how long something stays open, or this for "until tomorrow". */
const TOMORROW = 0;
const PAUSE_AGAIN_MINUTES = [1, 5, 10, 15, 30, 60, TOMORROW];

const byId = (id) => document.getElementById(id);

export function getOpeningPause() {
    const saved = state.appData.settings?.openingPause || {};
    return {
        websites: saved.websites || [],
        apps: saved.apps || [],
        seconds: saved.seconds || 10,
        message: saved.message || '',
        pauseAgainMinutes: saved.pauseAgainMinutes ?? 10,
    };
}

/** The settings as they are being edited, until they are saved. */
let draft = null;

const edited = () => draft ?? getOpeningPause();

function change(changes) {
    draft = { ...edited(), ...changes };
    renderOpeningPauseSettings();
}

export function openingPauseHasUnsavedEdits() {
    return draft !== null && JSON.stringify(draft) !== JSON.stringify(getOpeningPause());
}

async function save() {
    // A website still in the field was meant to be added, as in the editor.
    if (!addTypedWebsites()) return;
    state.appData.settings.openingPause = edited();
    draft = null;
    renderOpeningPauseSettings();
    syncOpeningPause();
    await saveData();
}

export function discardOpeningPauseEdits() {
    draft = null;
    byId('opening-pause-website').value = '';
    byId('opening-pause-website-error').classList.add('hidden');
    renderOpeningPauseSettings();
}

export function isOpeningPauseOpen() {
    return byId('opening-pause-panel')?.classList.contains('hidden') === false;
}

export async function openOpeningPauseSettings() {
    if (editorHasUnsavedEdits() && !(await confirmDiscardEditorEdits())) return;
    deselectBlocklist();
    // Nothing may have been selected, and a lone space must not select itself now.
    state.userExplicitlyDeselected = true;
    byId('opening-pause-panel').classList.remove('hidden');
    byId('opening-pause-row').classList.add('selected');
    renderOpeningPauseSettings();
    syncSchedulerChromeVisibility();
}

/** Closes the settings, after asking when something is not saved. */
export async function leaveOpeningPauseSettings() {
    if (await confirmDiscardEditorEdits()) closeOpeningPauseSettings();
}

export function closeOpeningPauseSettings() {
    if (!isOpeningPauseOpen()) return;
    discardOpeningPauseEdits();
    byId('opening-pause-panel').classList.add('hidden');
    byId('opening-pause-row').classList.remove('selected');
    syncSchedulerChromeVisibility();
}

function pauseAgainText(minutes) {
    if (minutes === TOMORROW) return tSettings('pauseAgainTomorrow');
    return tSettingsFmt(minutes === 1 ? 'pauseAgainOne' : 'pauseAgainFmt', { minutes });
}

function showWait(seconds) {
    const slider = byId('opening-pause-wait');
    slider.value = String(seconds);
    slider.style.setProperty('--slider-pct', `${((slider.value - slider.min) / (slider.max - slider.min)) * 100}%`);
    byId('opening-pause-wait-value').textContent = tSettingsFmt('pauseSecondsFmt', { seconds });
}

function renderChosen(kind, title, items, label) {
    const line = byId(`opening-pause-${kind}`);
    line.classList.toggle('hidden', items.length === 0);
    line.querySelector('.chosen-text').textContent = title;
    line.querySelector('.tags-container').replaceChildren(...items.map((item) => {
        const tag = document.createElement('span');
        tag.className = 'tag';
        const remove = document.createElement('button');
        remove.type = 'button';
        remove.className = 'tag-remove';
        remove.textContent = '×';
        remove.setAttribute('aria-label', tSettingsFmt('pauseRemoveFmt', { name: label(item) }));
        remove.addEventListener('click', () => change({ [kind]: items.filter((other) => other !== item) }));
        tag.append(label(item), remove);
        return tag;
    }));
}

/** macOS lets us move an app's window along with its countdown only with this access. */
async function syncDragNote() {
    const hasApps = state.isMacOSDesktop && edited().apps.length > 0;
    const allowed = !hasApps || await tauriAPI.accessibilityTrusted().catch(() => true);
    byId('opening-pause-drag-note').classList.toggle('hidden', allowed);
}

export function renderOpeningPauseSettings() {
    if (!isOpeningPauseOpen()) return;
    const { websites, apps, seconds, message, pauseAgainMinutes } = edited();
    const setText = (id, text) => { byId(id).textContent = text; };
    setText('opening-pause-heading', tSettings('openingPauseTitle'));
    setText('opening-pause-intro', tSettings('pauseIntro'));
    setText('opening-pause-what-title', tSettings('pauseWhatTitle'));
    setText('opening-pause-add-apps-label', tSettings('modalBrowseAppsCaption'));
    setText('opening-pause-website-error', tSettings('invalidDomainMsg'));
    setText('opening-pause-countdown-title', tSettings('pauseCountdownTitle'));
    setText('opening-pause-wait-label', tSettings('pauseWaitLabel'));
    setText('opening-pause-message-label', tSettings('pauseMessageLabel'));
    setText('opening-pause-again-label', tSettings('pauseAgainLabel'));
    setText('opening-pause-lists-label', tSettings('modalPremadeListsCaption'));
    byId('opening-pause-website').placeholder = tSettings('placeholderWebsiteBlock');
    renderChosen('websites', tSettings('pauseWebsites'), websites, (website) => website);
    renderChosen('apps', tSettings('pauseApps'), apps, displayNameForBlockedApp);
    setText('opening-pause-drag-text', tSettings('pauseDragNote'));
    setText('opening-pause-drag-allow', tSettings('firefoxAxSettingsGrantBtn'));
    void syncDragNote();

    showWait(seconds);
    const messageInput = byId('opening-pause-message');
    messageInput.placeholder = tSettings('pauseMessageDefault');
    if (document.activeElement !== messageInput) messageInput.value = message;

    const select = byId('opening-pause-again');
    select.replaceChildren(...PAUSE_AGAIN_MINUTES.map((minutes) => new Option(pauseAgainText(minutes), String(minutes))));
    select.value = String(pauseAgainMinutes);

    const unsaved = openingPauseHasUnsavedEdits();
    setText('opening-pause-pending-label', tSettings('pendingChangesLabel'));
    setText('opening-pause-discard', tSettings('pendingChangesDiscard'));
    setText('opening-pause-save', tSettings('pendingChangesSave'));
    byId('opening-pause-pending-bar').classList.toggle('is-clean', !unsaved);
    syncSaveButton();
}

/** Also on while a website is typed but not added yet. */
function syncSaveButton() {
    byId('opening-pause-save').disabled = !openingPauseHasUnsavedEdits() && !byId('opening-pause-website').value.trim();
}

function addWebsites(domains) {
    const { websites } = edited();
    const added = [...new Set(domains)].filter((domain) => !websites.includes(domain));
    if (added.length > 0) change({ websites: [...websites, ...added] });
}

/** False when the field holds something that is not a website. */
function addTypedWebsites() {
    const input = byId('opening-pause-website');
    const { toAdd, websiteInvalid, inputValueToSet } = processWebsiteInput(input.value);
    input.value = inputValueToSet;
    byId('opening-pause-website-error').classList.toggle('hidden', !websiteInvalid);
    addWebsites(toAdd);
    syncSaveButton();
    return !websiteInvalid;
}

export function setupOpeningPauseSettings() {
    setupWebsitesImportMenu({
        importBtnId: 'opening-pause-lists',
        menuId: 'opening-pause-lists-menu',
        addDomainsToModal: (domains) => addWebsites(processWebsiteInput(domains.join(' ')).toAdd),
    });
    byId('opening-pause-back').addEventListener('click', () => void leaveOpeningPauseSettings());
    byId('opening-pause-save').addEventListener('click', () => void save());
    byId('opening-pause-discard').addEventListener('click', discardOpeningPauseEdits);
    byId('opening-pause-add-website').addEventListener('click', addTypedWebsites);
    const website = byId('opening-pause-website');
    website.addEventListener('input', () => {
        byId('opening-pause-website-error').classList.add('hidden');
        syncSaveButton();
    });
    website.addEventListener('keydown', (event) => {
        if (event.key !== 'Enter' && event.key !== ',') return;
        event.preventDefault();
        addTypedWebsites();
    });
    byId('opening-pause-add-apps').addEventListener('click', () => {
        const { apps } = edited();
        void openInstalledAppsPicker({
            title: tSettings('appPickerTitlePause'),
            chosen: apps,
            onAdd: (added) => change({ apps: [...apps, ...added] }),
        });
    });
    byId('opening-pause-drag-allow').addEventListener('click', () => void requestAccessibilityGrant().then(syncDragNote));
    const wait = byId('opening-pause-wait');
    wait.addEventListener('input', () => showWait(Number(wait.value)));
    wait.addEventListener('change', () => change({ seconds: Number(wait.value) }));
    const message = byId('opening-pause-message');
    message.addEventListener('input', () => change({ message: message.value.trim() }));
    message.addEventListener('keydown', (event) => { if (event.key === 'Enter') message.blur(); });
    const again = byId('opening-pause-again');
    again.addEventListener('change', () => change({ pauseAgainMinutes: Number(again.value) }));
    enhanceSelect(again);
}

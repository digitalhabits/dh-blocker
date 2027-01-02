// Installed-apps picker modal for desktop.
// Extracted verbatim from app.js.
import { state } from './state.js';
import { tauriAPI } from './tauri-api.js';
import { escapeHtml } from './utils.js';
import { pushModalUndo } from './app.js';
import { ensureInstalledAppsCache } from './blocking-platform.js';
import { isProtectedApp } from './blocklist-utils.js';
import { tSettings } from './i18n.js';
import { getSelectedBlocklistModalMode } from './list-mode.js';

/** Should the picker offer to add `filter` as a typed name? Only when the search
 *  found nothing, and never for the blocker itself — blocking it would take
 *  enforcement down with it. Separate from the DOM so it can be tested. */
export function canOfferTypedAppName(filter, installedApps = []) {
    const name = String(filter || '').trim();
    if (!name) return false;
    if (isProtectedApp(name)) return false;
    const lower = name.toLocaleLowerCase();
    return !installedApps.some((a) => (
        String(a?.display_name || '').toLocaleLowerCase() === lower
        || String(a?.process_name || '').toLocaleLowerCase() === lower
    ));
}

/** What to save beside a space's apps: what each calls itself inside its .exe,
 *  which renaming does not change. Empty for an app that does not say, and left
 *  out when unknown: typed names, and every app on other platforms. An app
 *  picked since launch replaces what `saved` (the space so far) has. Exported
 *  files leave these out: an app on another computer may call itself something
 *  else. */
export function appOwnNamesToSave(apps, saved = {}) {
    const names = {};
    for (const app of apps) {
        const picked = state.pickedAppOwnNames[app.toLowerCase()];
        const name = picked === undefined ? saved?.[app] : picked;
        if (typeof name === 'string') names[app] = name;
    }
    return Object.keys(names).length > 0 ? names : undefined;
}

// The blocklist modal's selected-apps array lives inside setupModalListeners
// (app.js) and is shared with this picker via `window.modalApps`. Keep a
// fallback to `window.getModalApps()` so the picker still works if only the
// getter bridge exists during a refactor.
export async function openInstalledAppsPicker() {
    const modal = document.getElementById('app-picker-modal');
    const listEl = document.getElementById('app-picker-list');
    const searchInput = document.getElementById('app-picker-search');
    const addBtn = document.getElementById('app-picker-add-btn');
    const cancelBtn = document.getElementById('app-picker-cancel-btn');
    const browseBtn = document.getElementById('app-picker-browse-btn');

    if (!modal || !listEl) return;

    // The picker serves both kinds of focus space, so its title says which.
    const title = document.getElementById('app-picker-title');
    if (title) {
        title.textContent = tSettings(
            getSelectedBlocklistModalMode() === 'allowlist' ? 'appPickerTitleAllow' : 'appPickerTitleBlock',
        );
    }

    // Show modal with loading state
    modal.classList.remove('hidden');
    searchInput.value = '';
    listEl.innerHTML = '<div class="app-picker-loading">Scanning installed apps...</div>';

    const hadList = !!state.installedAppsCache;
    await ensureInstalledAppsCache();
    if (!state.installedAppsCache) {
        listEl.innerHTML = '<div class="app-picker-empty">Could not scan installed apps. Use "Browse manually..." below.</div>';
    }

    let apps = state.installedAppsCache || [];
    const getModalApps = () => {
        if (Array.isArray(window.modalApps)) return window.modalApps;
        if (typeof window.getModalApps === 'function') {
            const sharedApps = window.getModalApps();
            if (Array.isArray(sharedApps)) return sharedApps;
        }
        return [];
    };
    const selectedProcessNames = new Set();
    // Desktop only: an app the scan missed can still be named by hand. On iOS and
    // Android the list comes from the OS and a typed name would match nothing.
    const canTypeNames = !state.isAndroid && !state.isIOS;
    const isWindows = document.body.classList.contains('windows');
    // Apps chosen through browsing or typing that the scan did not list.
    const browsedApps = [];

    function normaliseTypedName(value) {
        const name = String(value || '').trim();
        return isWindows ? name.replace(/\.exe$/i, '') : name;
    }

    function sameAppPickerName(displayName, processName) {
        const normalize = (value) => String(value || '').trim().toLocaleLowerCase();
        return normalize(displayName) === normalize(processName);
    }

    // One line for the app pointed at, or reached with Tab. A path on every row
    // made the list hard to read.
    function showPath(path) {
        const pathEl = document.getElementById('app-picker-path');
        if (pathEl) pathEl.textContent = path || tSettings('appPickerPathHint');
    }

    function renderAppList(filter = '') {
        showPath();
        const typed = normaliseTypedName(filter);
        const lowerFilter = (isWindows ? typed : filter).toLowerCase();
        const source = browsedApps.length > 0 ? [...browsedApps, ...apps] : apps;
        const filtered = lowerFilter
            ? source.filter(a =>
                a.display_name.toLowerCase().includes(lowerFilter) ||
                a.process_name.toLowerCase().includes(lowerFilter))
            : source;

        if (filtered.length === 0) {
            if (filter && canTypeNames) {
                const safe = escapeHtml(filter.trim());
                const canOffer = canOfferTypedAppName(typed, apps);
                const hint = isWindows && canOffer ? '. Enter its executable name, such as app.exe.' : '';
                listEl.innerHTML = `<div class="app-picker-empty">No installed app called "${safe}"${hint}</div>`
                    + (canOffer
                        ? `<button type="button" class="modal-btn cancel-btn app-picker-add-typed">Add "${safe}" anyway</button>`
                        : '');
                listEl.querySelector('.app-picker-add-typed')
                    ?.addEventListener('click', () => addTypedName(filter));
                return;
            }
            listEl.innerHTML = filter
                ? '<div class="app-picker-empty">No apps match your search</div>'
                : '<div class="app-picker-empty">No installed apps found</div>';
            return;
        }

        listEl.innerHTML = filtered.map(app => {
            const alreadyAdded = getModalApps().some(a => a.toLowerCase() === app.process_name.toLowerCase());
            const isChecked = selectedProcessNames.has(app.process_name) || alreadyAdded;
            const checkedClass = isChecked ? ' checked' : '';
            const checkedAttr = isChecked ? ' checked' : '';
            const disabledAttr = alreadyAdded ? ' disabled' : '';
            const dimStyle = alreadyAdded ? ' style="opacity: 0.5;"' : '';

            return `<label class="app-picker-item${checkedClass}"${dimStyle}>
                <input type="checkbox" data-process="${escapeHtml(app.process_name)}"${checkedAttr}${disabledAttr}>
                <div class="app-picker-item-name">${escapeHtml(app.display_name)}</div>
            </label>`;
        }).join('');

        [...listEl.children].forEach((row, i) => {
            row.addEventListener('mouseenter', () => showPath(filtered[i].path));
            row.addEventListener('focusin', () => showPath(filtered[i].path));
        });

        // Attach checkbox handlers
        listEl.querySelectorAll('input[type="checkbox"]').forEach(cb => {
            if (cb.disabled) return;
            cb.addEventListener('change', () => {
                const proc = cb.dataset.process;
                if (cb.checked) {
                    selectedProcessNames.add(proc);
                } else {
                    selectedProcessNames.delete(proc);
                }
                cb.closest('.app-picker-item').classList.toggle('checked', cb.checked);
                updateAddButton();
            });
            // Browsers only toggle a checkbox on Space.
            cb.addEventListener('keydown', (e) => {
                if (e.key !== 'Enter' || e.repeat) return;
                e.preventDefault();
                cb.click();
            });
        });
    }

    /** Tick `name` in the list, adding a row for it when the scan never found it. */
    function selectAppName(rawName, ownName) {
        const name = String(rawName || '').trim();
        if (!name || isProtectedApp(name)) return;
        // The native dialog returns a bundle stem on macOS and an executable
        // stem on Windows. Windows shortcut labels may name different binaries.
        const onlyMatch = (field) => {
            const matches = apps.filter(a => sameAppPickerName(a[field], name));
            return matches.length === 1 ? matches[0] : null;
        };
        // On macOS the list shows names in the user's language, so Notes.app may
        // be listed as "Noter" and is then found by its executable.
        const known = (state.isMacOSDesktop && onlyMatch('display_name'))
            || onlyMatch('process_name')
            || browsedApps.find(a => sameAppPickerName(a.process_name, name));
        const processName = known?.process_name ?? name;
        if (isProtectedApp(processName)) return;
        if (!known) browsedApps.push({ display_name: name, process_name: name, own_name: ownName });
        selectedProcessNames.add(processName);
    }

    function addTypedName(rawName) {
        const name = normaliseTypedName(rawName);
        if (!canOfferTypedAppName(name, apps)) return;
        selectAppName(name);
        searchInput.value = '';
        renderAppList('');
        updateAddButton();
    }

    function updateAddButton() {
        const newCount = [...selectedProcessNames].filter(
            p => !getModalApps().some(a => a.toLowerCase() === p.toLowerCase())
        ).length;
        addBtn.textContent = newCount > 0 ? `Add Selected (${newCount})` : 'Add Selected';
        addBtn.disabled = newCount === 0;
    }

    renderAppList();
    updateAddButton();

    // Search filtering
    const onSearch = () => renderAppList(searchInput.value);
    searchInput.addEventListener('input', onSearch);

    // Enter adds the typed name, the same as the button.
    const onSearchKeydown = (e) => {
        if (e.key !== 'Enter' || !canTypeNames) return;
        e.preventDefault();
        if (listEl.querySelector('.app-picker-add-typed')) addTypedName(searchInput.value);
    };
    searchInput.addEventListener('keydown', onSearchKeydown);

    // Clean up and close
    let isOpen = true;
    function closePickerModal() {
        isOpen = false;
        modal.classList.add('hidden');
        searchInput.removeEventListener('input', onSearch);
        searchInput.removeEventListener('keydown', onSearchKeydown);
        modal.removeEventListener('click', onOverlayClick);
    }

    // Cancel
    const onCancel = () => closePickerModal();
    cancelBtn.onclick = onCancel;

    // Click overlay to close
    const onOverlayClick = (e) => {
        if (e.target === modal) closePickerModal();
    };
    modal.addEventListener('click', onOverlayClick);

    // Add Selected
    addBtn.onclick = () => {
        const toAdd = [...selectedProcessNames].filter(
            p => !getModalApps().some(a => a.toLowerCase() === p.toLowerCase())
        );
        if (toAdd.length > 0) {
            const modalApps = getModalApps();
            const toAddCopy = [...toAdd];
            pushModalUndo('app', () => {
                toAddCopy.forEach(a => {
                    const i = modalApps.indexOf(a);
                    if (i !== -1) modalApps.splice(i, 1);
                });
                window.renderModalTags();
            });
            for (const appName of toAdd) {
                const app = [...browsedApps, ...apps].find(a => a.process_name === appName);
                state.pickedAppOwnNames[appName.toLowerCase()] = app?.own_name ?? null;
                modalApps.push(appName);
            }
            window.renderModalTags();
        }
        closePickerModal();
    };

    // Browse manually — fall back to the OS file picker (desktop only)
    if (browseBtn) {
        browseBtn.classList.remove('hidden');
        browseBtn.onclick = async () => {
            // Stay in the picker: closing it first threw away everything the user
            // had already ticked, and wrote the browsed app past the selection
            // straight into the editor.
            const picked = await tauriAPI.openAppPicker();
            if (picked && picked.length > 0) {
                picked.forEach((app) => selectAppName(app.name, app.own_name));
                searchInput.value = '';
                renderAppList('');
                updateAddButton();
            }
        };
    }

    // The list may date from when Blocker started, days ago. Show it at once and
    // look again behind it, so an app installed since then turns up too.
    if (hadList) {
        void ensureInstalledAppsCache({ refresh: true }).then(() => {
            const latest = state.installedAppsCache || [];
            if (!isOpen || JSON.stringify(latest) === JSON.stringify(apps)) return;
            apps = latest;
            renderAppList(searchInput.value);
        });
    }

    // Focus search input
    requestAnimationFrame(() => searchInput.focus());
}

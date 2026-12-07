import { invoke } from '@tauri-apps/api/core';
import { LogicalSize, getCurrentWindow } from '@tauri-apps/api/window';
import { SETTINGS_TRANSLATIONS } from './i18n.js';

const WIDTH = 300;
const HEADER_HEIGHT = 40;
const MAX_HEIGHT = 360;
const NOTICE_DURATION_MS = 2600;

let latestSummary = '';
let latestTranslations = SETTINGS_TRANSLATIONS.en;
let noticeTimer = null;

// Size the expanded window to its list instead of a fixed height, so a short
// list leaves no blank space and a long one scrolls inside MAX_HEIGHT.
function expandedHeight() {
    const list = document.getElementById('list');
    return Math.min(MAX_HEIGHT, HEADER_HEIGHT + list.scrollHeight);
}

function renderIndicator(payload) {
    const preferred = payload.language || navigator.language;
    const lang = SETTINGS_TRANSLATIONS[preferred] ? preferred
        : preferred.startsWith('zh') ? 'zh-CN' : preferred.startsWith('da') ? 'da' : 'en';
    const t = SETTINGS_TRANSLATIONS[lang];
    document.documentElement.lang = lang;
    const theme = ['dark', 'light'].includes(payload.theme) ? payload.theme : null;
    document.documentElement.style.colorScheme = theme ?? 'light dark';
    if (theme) document.documentElement.dataset.theme = theme;
    else delete document.documentElement.dataset.theme;
    const title = payload.names.join(' · ') || t.allowIndicatorUnnamed;
    const toggle = document.getElementById('toggle');
    const sites = payload.websites === null ? t.allowIndicatorCountAllWebsites
        : payload.websites.length === 1 ? t.allowIndicatorCountWebsiteOne
            : t.allowIndicatorCountWebsites.replace('{n}', payload.websites.length);
    const apps = payload.apps === null ? t.allowIndicatorCountAllApps
        : payload.apps.length === 1 ? t.allowIndicatorCountAppOne
            : t.allowIndicatorCountApps.replace('{n}', payload.apps.length);
    const label = document.getElementById('toggle-label');
    latestTranslations = t;
    latestSummary = title + ' · ' + t.allowIndicatorSummary.replace('{websites}', sites).replace('{apps}', apps);
    if (!noticeTimer) {
        label.textContent = latestSummary;
        label.classList.remove('is-notice');
    }
    toggle.title = latestSummary;
    document.getElementById('dismiss').setAttribute('aria-label', t.allowIndicatorDismiss);
    const list = document.getElementById('list');
    list.replaceChildren();
    let excepted = false;
    for (const [items, icon, heading, all, blocked, empty, clickableApps] of [
        [payload.websites, ICON_WEBSITES, t.allowIndicatorWebsitesHeading, t.allowIndicatorAllWebsites, payload.blocked_sites, t.allowIndicatorNoWebsitesLeft, false],
        [payload.apps, ICON_APPS, t.allowIndicatorAppsHeading, t.allowIndicatorAllApps, payload.blocked_apps, t.allowIndicatorNoAppsLeft, true],
    ]) {
        const row = document.createElement('section');
        row.className = 'row';
        row.setAttribute('aria-label', heading);
        row.title = heading;
        row.insertAdjacentHTML('beforeend', icon);
        const chips = document.createElement('div');
        chips.className = 'chips';
        if (items === null) {
            chips.append(chip(all + (blocked ? '*' : ''), 'chip'));
            excepted ||= blocked;
        } else if (items.length === 0) {
            const none = document.createElement('p');
            none.className = 'empty';
            none.textContent = empty;
            chips.append(none);
        } else {
            chips.append(...items.map((item) => (
                clickableApps ? appChip(item, t) : chip(item, 'chip')
            )));
        }
        row.append(chips);
        list.append(row);
    }
    if (excepted) {
        const note = document.createElement('p');
        note.className = 'note';
        note.textContent = t.allowIndicatorExceptNote;
        list.append(note);
    }
}

function chip(text, className) {
    const el = document.createElement('span');
    el.className = className;
    el.textContent = text;
    return el;
}

function appChip(appName, t) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'chip';
    btn.textContent = appName;
    btn.title = t.allowIndicatorSwitchApp.replace('{app}', appName);
    btn.onclick = () => {
        void invoke('activate_allowed_app', { appLabel: appName }).catch(() => {});
    };
    return btn;
}

function showHiddenNotice(appName) {
    const name = String(appName || '').trim();
    if (!name) return;
    const label = document.getElementById('toggle-label');
    if (!label) return;
    label.textContent = latestTranslations.allowIndicatorHiddenNotice.replace('{app}', name);
    label.classList.add('is-notice');
    if (noticeTimer) clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => {
        noticeTimer = null;
        label.textContent = latestSummary;
        label.classList.remove('is-notice');
    }, NOTICE_DURATION_MS);
}

// Tabler "world" and "apps" outline icons, inlined so the window needs no font.
const ICON_WEBSITES = '<svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M3 12a9 9 0 1 0 18 0a9 9 0 0 0-18 0M3.6 9h16.8M3.6 15h16.8M11.5 3a17 17 0 0 0 0 18M12.5 3a17 17 0 0 1 0 18"/></svg>';
const ICON_APPS = '<svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1zM4 15a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1zM14 15a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1h-4a1 1 0 0 1-1-1zM14 7h6M17 4v6"/></svg>';

async function init() {
    const win = getCurrentWindow();
    const toggle = document.getElementById('toggle');
    const list = document.getElementById('list');
    toggle.onclick = async () => {
        toggle.disabled = true;
        try {
            const expand = list.hidden;
            list.hidden = !expand;
            await win.setSize(new LogicalSize(WIDTH, expand ? expandedHeight() : HEADER_HEIGHT));
            toggle.setAttribute('aria-expanded', String(expand));
        } finally {
            toggle.disabled = false;
        }
    };
    document.getElementById('dismiss').onclick = () => win.destroy();
    let previous;
    await win.listen('allow-indicator', async ({ payload }) => {
        const key = JSON.stringify(payload);
        if (key === previous) return;
        renderIndicator(payload);
        if (!list.hidden) await win.setSize(new LogicalSize(WIDTH, expandedHeight()));
        if (previous === undefined) await win.show();
        previous = key;
    });
    await win.listen('allow-indicator-notice', ({ payload }) => {
        showHiddenNotice(payload);
    });
}

if (window.__TAURI_INTERNALS__) void init();

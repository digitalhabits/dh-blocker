import { LogicalSize, PhysicalPosition, currentMonitor, getCurrentWindow } from '@tauri-apps/api/window';
import { invoke } from '@tauri-apps/api/core';
import { formatSpaceTitleLabel, uniqueBlockedAppDisplayNames } from './blocklist-utils.js';
import { SETTINGS_TRANSLATIONS } from './i18n.js';
import { state } from './state.js';

const MAX_WIDTH = 300;
const HEADER_HEIGHT = 40;
const MAX_HEIGHT = 360;
const NOTICE_DURATION_MS = 2600;

let latestSummary = '';
// Until the first snapshot arrives, go by the system language.
let latestTranslations = SETTINGS_TRANSLATIONS[
    navigator.language.startsWith('zh') ? 'zh-CN' : navigator.language.startsWith('da') ? 'da' : 'en'
];
let noticeTimer = null;

// Size the expanded window to its list instead of a fixed height, so a short
// list leaves no blank space and a long one scrolls inside MAX_HEIGHT.
function expandedHeight() {
    const list = document.getElementById('list');
    // Scroll only a list that is too long. The window is still as tall as the bar
    // here, so any list would get a scrollbar; on Windows that takes up width,
    // which can wrap a line and so keep the scrollbar once the window has grown.
    list.style.overflow = 'hidden';
    const height = HEADER_HEIGHT + list.scrollHeight;
    if (height > MAX_HEIGHT) list.style.overflow = '';
    return Math.min(MAX_HEIGHT, height);
}

// As wide as the header's text needs; a longer one is cut off at MAX_WIDTH.
function fittingWidth() {
    const label = document.getElementById('toggle-label');
    const text = document.createRange();
    text.selectNodeContents(label);
    const rest = document.querySelector('header').offsetWidth - label.clientWidth;
    return Math.min(MAX_WIDTH, Math.ceil(rest + text.getBoundingClientRect().width) + 1);
}

// Where the window goes, in physical pixels. The bar and its right edge stay
// put; the list opens above the bar only where it would not fit below.
export function place({ position, size, wasUp, width, height, bar, work }) {
    const barTop = wasUp ? position.y + size.height - bar : position.y;
    const top = work.position.y;
    const up = barTop + height > top + work.size.height && barTop + bar - height >= top;
    return {
        up: up && height > bar,
        x: position.x + size.width - width,
        y: up ? barTop + bar - height : barTop,
    };
}

async function fit(win) {
    const width = fittingWidth();
    const { classList, style } = document.body;
    // Lay out at the new width now, so the list's height is measured at it.
    style.width = `${width}px`;
    const expanded = !document.getElementById('list').hidden;
    const height = expanded ? expandedHeight() : HEADER_HEIGHT;
    // The inner size, as that is what setSize sets: on Windows the outer one adds
    // invisible borders, which would push the window sideways on every call.
    const [scale, position, size, monitor] = await Promise.all([
        win.scaleFactor(), win.outerPosition(), win.innerSize(), currentMonitor(),
    ]);
    const px = (points) => Math.round(points * scale);
    const work = monitor?.workArea ?? { position, size: { height: Infinity } };
    const next = place({
        position, size, wasUp: classList.contains('up'), width: px(width), height: px(height), bar: px(HEADER_HEIGHT), work,
    });
    // Together, so the chevron turns straight to where it will point.
    classList.toggle('up', next.up);
    document.getElementById('toggle').setAttribute('aria-expanded', String(expanded));
    await Promise.all([
        win.setSize(new LogicalSize(width, height)),
        win.setPosition(new PhysicalPosition(next.x, next.y)),
        win.emit('allow-indicator-up', next.up),
    ]);
}

// The asterisk points to the exception in the list, so that the heading does not
// promise too much when the list is closed.
const starred = (all, blockedBy) => all + (blockedBy.length > 0 ? '*' : '');

// One item goes by its name, several by their number. The check mark beside it
// says "allowed".
export function summary({ websites, apps, websites_blocked_by, apps_blocked_by }, t) {
    const part = (items, all, blockedBy, none, many) => items === null ? starred(all, blockedBy)
        : items.length === 0 ? none
            : items.length === 1 ? items[0]
                : many.replace('{n}', items.length);
    return t.allowIndicatorSummary
        .replace('{websites}', () => part(websites, t.allowIndicatorAllWebsites, websites_blocked_by, t.allowIndicatorNoWebsites, t.allowIndicatorCountWebsites))
        .replace('{apps}', () => part(apps, t.allowIndicatorEveryApp, apps_blocked_by, t.allowIndicatorNoApps, t.allowIndicatorCountApps));
}

// The header drags the window, except from the close button. A plain click still
// opens the list.
function makeDraggable(win, header) {
    let start = null;
    let dragged = false;
    header.addEventListener('pointerdown', (event) => {
        dragged = false;
        start = event.button === 0 && !event.target.closest('#dismiss') ? event : null;
    });
    header.addEventListener('pointermove', (event) => {
        if (!start || !(event.buttons & 1)) return;
        if (Math.hypot(event.clientX - start.clientX, event.clientY - start.clientY) < 4) return;
        start = null;
        dragged = true;
        void win.startDragging();
    });
    header.addEventListener('click', (event) => {
        // Keyboard clicks have no pointer behind them (detail 0).
        if (dragged && event.detail) event.stopPropagation();
        dragged = false;
    }, true);
}

export function renderIndicator({ apps: appNames, ...payload }) {
    // By the names used in the editor, not those of the executables.
    const apps = appNames && uniqueBlockedAppDisplayNames(appNames).sort((a, b) => a.localeCompare(b));
    const preferred = payload.language || navigator.language;
    const lang = SETTINGS_TRANSLATIONS[preferred] ? preferred
        : preferred.startsWith('zh') ? 'zh-CN' : preferred.startsWith('da') ? 'da' : 'en';
    const t = SETTINGS_TRANSLATIONS[lang];
    document.documentElement.lang = lang;
    const theme = ['dark', 'light'].includes(payload.theme) ? payload.theme : null;
    document.documentElement.style.colorScheme = theme ?? 'light dark';
    if (theme) document.documentElement.dataset.theme = theme;
    else delete document.documentElement.dataset.theme;
    const label = summary({ ...payload, apps }, t);
    const details = [payload.names.join(' · '), label].filter(Boolean).join(': ');
    latestTranslations = t;
    // A classroom shows the teacher's line in the bar; the rest stays in the tooltip and the list.
    latestSummary = payload.line || label;
    if (!noticeTimer) document.getElementById('toggle-label').textContent = latestSummary;
    document.getElementById('toggle').title = payload.line ? `${payload.line}\n${details}` : details;
    document.getElementById('dismiss').setAttribute('aria-label', t.allowIndicatorDismiss);
    const list = document.getElementById('list');
    list.replaceChildren();
    for (const [items, icon, heading, all, blockedBy, empty] of [
        [payload.websites, ICON_WEBSITES, t.allowIndicatorWebsitesHeading, t.allowIndicatorAllWebsites, payload.websites_blocked_by, t.allowIndicatorNoWebsitesLeft],
        [apps, ICON_APPS, t.allowIndicatorAppsHeading, t.allowIndicatorAllApps, payload.apps_blocked_by, t.allowIndicatorNoAppsLeft],
    ]) {
        const row = document.createElement('section');
        row.className = 'row';
        row.setAttribute('aria-label', heading);
        row.title = heading;
        row.insertAdjacentHTML('beforeend', icon);
        const chips = document.createElement('div');
        chips.className = 'chips';
        if (items === null) {
            chips.append(chip(starred(all, blockedBy), 'chip'));
            if (blockedBy.length > 0) chips.append(exception(blockedBy, lang, t));
        } else if (items.length === 0) {
            const none = document.createElement('p');
            none.className = 'empty';
            none.textContent = empty;
            chips.append(none);
        } else {
            chips.append(...items.map((item) => chip(item, 'chip')));
        }
        row.append(chips);
        list.append(row);
    }
}

// "* except those blocked by 🎯 No Social Media", with the name in italics to mark
// it as a focus space.
function exception(spaces, lang, t) {
    const note = document.createElement('p');
    note.className = 'note';
    const [before, after] = t.allowIndicatorExcept.split('{spaces}');
    const labels = new Intl.ListFormat(lang).formatToParts(spaces.map(formatSpaceTitleLabel));
    note.append('* ', before, ...labels.map(({ type, value }) => {
        if (type === 'literal') return value;
        const name = document.createElement('i');
        name.textContent = value.replace(' ', '\u00a0'); // The emoji stays with the name.
        return name;
    }), after);
    return note;
}

function chip(text, className) {
    const el = document.createElement('span');
    el.className = className;
    el.textContent = text;
    return el;
}

function showHiddenNotice(appName, win) {
    const name = String(appName || '').trim();
    if (!name) return;
    const label = document.getElementById('toggle-label');
    if (!label) return;
    label.textContent = latestTranslations.allowIndicatorHiddenNotice.replace('{app}', name);
    label.classList.add('is-notice');
    if (noticeTimer) clearTimeout(noticeTimer);
    void fit(win);
    noticeTimer = setTimeout(() => {
        noticeTimer = null;
        label.textContent = latestSummary;
        label.classList.remove('is-notice');
        void fit(win);
    }, NOTICE_DURATION_MS);
}

// Tabler "world" and "apps" outline icons, inlined so the window needs no font.
const ICON_WEBSITES = '<svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M3 12a9 9 0 1 0 18 0a9 9 0 0 0-18 0M3.6 9h16.8M3.6 15h16.8M11.5 3a17 17 0 0 0 0 18M12.5 3a17 17 0 0 1 0 18"/></svg>';
const ICON_APPS = '<svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1zM4 15a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1zM14 15a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1h-4a1 1 0 0 1-1-1zM14 7h6M17 4v6"/></svg>';

async function init() {
    const win = getCurrentWindow();
    const toggle = document.getElementById('toggle');
    const list = document.getElementById('list');
    makeDraggable(win, document.querySelector('header'));
    toggle.onclick = async () => {
        toggle.disabled = true;
        try {
            list.hidden = !list.hidden;
            await fit(win);
        } finally {
            toggle.disabled = false;
        }
    };
    document.getElementById('dismiss').onclick = () => win.destroy();
    // Without this list the names of the executables have to do.
    state.installedAppsCache = await invoke('list_installed_apps').catch(() => null);
    let previous;
    await win.listen('allow-indicator', async ({ payload }) => {
        const key = JSON.stringify(payload);
        if (key === previous) return;
        renderIndicator(payload);
        await fit(win);
        if (previous === undefined) await win.show();
        previous = key;
    });
    await win.listen('allow-indicator-notice', ({ payload }) => {
        showHiddenNotice(payload, win);
    });
}

if (window.__TAURI_INTERNALS__) void init();

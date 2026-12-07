import { LogicalSize, getCurrentWindow } from '@tauri-apps/api/window';
import { SETTINGS_TRANSLATIONS } from './i18n.js';

function renderIndicator(payload) {
    const preferred = payload.language || navigator.language;
    const lang = SETTINGS_TRANSLATIONS[preferred] ? preferred
        : preferred.startsWith('zh') ? 'zh-CN' : preferred.startsWith('da') ? 'da' : 'en';
    const t = SETTINGS_TRANSLATIONS[lang];
    document.documentElement.lang = lang;
    document.documentElement.style.colorScheme = ['dark', 'light'].includes(payload.theme)
        ? payload.theme : 'light dark';
    const title = payload.names.join(' · ') || t.allowIndicatorUnnamed;
    const toggle = document.getElementById('toggle');
    const sites = payload.websites === null ? t.allowIndicatorCountAllWebsites
        : payload.websites.length === 1 ? t.allowIndicatorCountWebsiteOne
            : t.allowIndicatorCountWebsites.replace('{n}', payload.websites.length);
    const apps = payload.apps === null ? t.allowIndicatorCountAllApps
        : payload.apps.length === 1 ? t.allowIndicatorCountAppOne
            : t.allowIndicatorCountApps.replace('{n}', payload.apps.length);
    toggle.textContent = title + ' · ' + t.allowIndicatorSummary.replace('{websites}', sites).replace('{apps}', apps);
    toggle.title = toggle.textContent;
    document.getElementById('dismiss').setAttribute('aria-label', t.allowIndicatorDismiss);
    const list = document.getElementById('list');
    list.replaceChildren();
    for (const [items, heading, unrestricted, empty] of [
        [payload.websites, t.allowIndicatorWebsitesHeading, payload.blocked_sites ? t.allowIndicatorAllWebsitesExcept : t.allowIndicatorAllWebsites, t.allowIndicatorNoWebsitesLeft],
        [payload.apps, t.allowIndicatorAppsHeading, payload.blocked_apps ? t.allowIndicatorAllAppsExcept : t.allowIndicatorAllApps, t.allowIndicatorNoAppsLeft],
    ]) {
        const label = document.createElement('h2');
        label.textContent = heading;
        const contents = document.createElement('p');
        contents.textContent = items === null ? unrestricted : items.join('\n') || empty;
        list.append(label, contents);
    }
}

async function init() {
    const win = getCurrentWindow();
    const toggle = document.getElementById('toggle');
    const list = document.getElementById('list');
    toggle.onclick = async () => {
        toggle.disabled = true;
        try {
            const expand = list.hidden;
            await win.setSize(new LogicalSize(300, expand ? 230 : 40));
            list.hidden = !expand;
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
        if (previous === undefined) await win.show();
        previous = key;
    });
}

if (window.__TAURI_INTERNALS__) void init();

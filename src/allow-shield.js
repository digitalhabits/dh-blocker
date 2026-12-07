import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { SETTINGS_TRANSLATIONS } from './i18n.js';

function resolveTranslations(language) {
    const preferred = language || navigator.language || 'en';
    const lang = SETTINGS_TRANSLATIONS[preferred] ? preferred
        : preferred.startsWith('zh') ? 'zh-CN' : preferred.startsWith('da') ? 'da' : 'en';
    return { lang, t: SETTINGS_TRANSLATIONS[lang] };
}

function renderShield(payload) {
    const { lang, t } = resolveTranslations(payload.language);
    document.documentElement.lang = lang;
    const space = (payload.space_names || []).join(' · ') || t.allowIndicatorUnnamed;
    document.getElementById('heading').textContent = t.allowShieldHeading
        .replace('{app}', payload.app_name || '');
    document.getElementById('body').textContent = t.allowShieldBody
        .replace('{space}', space);

    const appsLabel = document.getElementById('apps-label');
    const appsEl = document.getElementById('apps');
    const allowedApps = Array.isArray(payload.allowed_apps) ? payload.allowed_apps : [];
    appsEl.replaceChildren();
    if (allowedApps.length > 0) {
        appsLabel.hidden = false;
        appsEl.hidden = false;
        appsLabel.textContent = t.allowShieldAppsLabel;
        for (const appName of allowedApps) {
            const btn = document.createElement('button');
            btn.type = 'button';
            btn.className = 'chip';
            btn.textContent = appName;
            btn.title = t.allowIndicatorSwitchApp.replace('{app}', appName);
            btn.onclick = () => {
                void invoke('activate_allowed_app', { appLabel: appName }).catch(() => {});
            };
            appsEl.append(btn);
        }
    } else {
        appsLabel.hidden = true;
        appsEl.hidden = true;
    }

    const desktopBtn = document.getElementById('desktop-btn');
    desktopBtn.textContent = t.allowShieldReturnToDesktop;
}

async function init() {
    const win = getCurrentWindow();
    document.getElementById('desktop-btn').onclick = () => {
        void invoke('return_to_desktop_from_shield').catch(() => {});
    };

    let shown = false;
    let previous;
    const apply = async (payload) => {
        if (!payload) return;
        const key = JSON.stringify(payload);
        if (key === previous) return;
        renderShield(payload);
        previous = key;
        if (!shown) {
            shown = true;
            await win.show();
        }
    };

    await win.listen('allow-shield', async ({ payload }) => {
        await apply(payload);
    });
    const initial = await invoke('get_allow_shield_state').catch(() => null);
    await apply(initial);
}

if (window.__TAURI_INTERNALS__) void init();

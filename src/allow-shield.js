import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { renderEditionShield } from '@app-edition-shield';
import { SETTINGS_TRANSLATIONS } from './i18n.js';

function resolveTranslations(language) {
    const preferred = language || navigator.language || 'en';
    const lang = SETTINGS_TRANSLATIONS[preferred] ? preferred
        : preferred.startsWith('zh') ? 'zh-CN' : preferred.startsWith('da') ? 'da' : 'en';
    return { lang, t: SETTINGS_TRANSLATIONS[lang] };
}

function appInitial(name) {
    const first = String(name || '').trim().charAt(0);
    return first ? first.toLocaleUpperCase() : '?';
}

function renderShield(payload) {
    const { lang, t } = resolveTranslations(payload.language);
    document.documentElement.lang = lang;
    const theme = ['dark', 'light'].includes(payload.theme) ? payload.theme : null;
    document.documentElement.style.colorScheme = theme ?? 'light dark';
    if (theme) document.documentElement.dataset.theme = theme;
    else delete document.documentElement.dataset.theme;

    document.getElementById('desktop-btn').textContent = t.allowShieldReturnToDesktop;
    if (renderEditionShield(payload, lang)) return;

    const emojiEl = document.getElementById('emoji');
    const emoji = String(payload.emoji || '').trim();
    if (emoji) {
        emojiEl.textContent = emoji;
        emojiEl.hidden = false;
    } else {
        emojiEl.hidden = true;
    }

    const space = (payload.space_names || []).join(' · ') || t.allowIndicatorUnnamed;
    document.getElementById('heading').textContent = t.allowShieldHeading
        .replace('{app}', payload.app_name || '');
    document.getElementById('body').textContent = t.allowShieldBody
        .replace('{space}', space);

    const appsEl = document.getElementById('apps');
    const allowedApps = Array.isArray(payload.allowed_apps) ? payload.allowed_apps : [];
    appsEl.replaceChildren();
    if (allowedApps.length > 0) {
        appsEl.hidden = false;
        appsEl.setAttribute('aria-label', t.allowShieldAppsLabel);
        for (const displayName of allowedApps) {
            const pill = document.createElement('span');
            pill.className = 'pill';
            const icon = document.createElement('span');
            icon.className = 'pill-icon';
            icon.setAttribute('aria-hidden', 'true');
            icon.textContent = appInitial(displayName);
            const text = document.createElement('span');
            text.textContent = displayName;
            pill.append(icon, text);
            appsEl.append(pill);
        }
    } else {
        appsEl.hidden = true;
    }
}

async function init() {
    const win = getCurrentWindow();
    document.getElementById('desktop-btn').onclick = () => {
        void invoke('return_to_desktop_from_shield').catch(() => {});
    };

    let previous;
    const apply = (payload) => {
        if (!payload) return;
        const key = JSON.stringify(payload);
        if (key === previous) return;
        renderShield(payload);
        previous = key;
    };

    await win.listen('allow-shield', ({ payload }) => {
        apply(payload);
    });
    const initial = await invoke('get_allow_shield_state').catch(() => null);
    apply(initial);
}

if (window.__TAURI_INTERNALS__) void init();

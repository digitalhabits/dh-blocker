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

function renderShield(payload) {
    const { lang, t } = resolveTranslations(payload.language);
    document.documentElement.lang = lang;
    const theme = ['dark', 'light'].includes(payload.theme) ? payload.theme : null;
    document.documentElement.style.colorScheme = theme ?? 'light dark';
    if (theme) document.documentElement.dataset.theme = theme;
    else delete document.documentElement.dataset.theme;

    document.getElementById('heading').textContent = t.allowShieldHeading;
    document.getElementById('body').textContent = t.allowShieldBody
        .replace('{app}', payload.app_name || '');

    // The pill names the allow space behind the block. Without a name the
    // cover simply goes without it; it must never wait on optional detail.
    const space = (payload.space_names || []).join(' · ');
    document.getElementById('pill-wrap').hidden = !space;
    document.getElementById('pill-name').textContent = space;
    const emoji = String(payload.emoji || '').trim();
    const emojiEl = document.getElementById('pill-emoji');
    emojiEl.textContent = emoji;
    emojiEl.hidden = !emoji;

    document.getElementById('desktop-btn').textContent = t.allowShieldReturnToDesktop;

    // The Classroom edition rewords the cover when a classroom is the reason.
    renderEditionShield(payload, lang);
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
    // An event that arrived while this was in flight is newer; keep it.
    if (previous === undefined) apply(initial);
}

if (window.__TAURI_INTERNALS__) void init();

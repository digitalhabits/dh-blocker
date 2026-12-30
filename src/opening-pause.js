// "Pause before opening": the row on the front page that says what is covered and
// opens the settings. On iPhone and iPad those are native (OpeningPause*.swift in
// the Screen Time plugin); on macOS and Windows they are opening-pause-settings.js.
import { state } from './state.js';
import { tauriAPI } from './tauri-api.js';
import { tSettings, tSettingsFmt } from './i18n.js';
import { formatEditorItemCounts } from './list-presentation.js';
import { getOpeningPause, openOpeningPauseSettings, renderOpeningPauseSettings, setupOpeningPauseSettings } from './opening-pause-settings.js';

/** iOS only: `{ supported, appCount, seconds }`, or null before the first answer. */
let status = null;

export function syncOpeningPause() {
    const row = document.getElementById('opening-pause-row');
    if (!row) return;
    if (!state.isIOS) {
        syncDesktopRow(row);
        return;
    }
    row.classList.toggle('hidden', !status?.supported);
    if (!status?.supported) return;
    const { appCount: count, seconds } = status;
    document.getElementById('opening-pause-title').textContent = tSettings('openingPauseTitle');
    document.getElementById('opening-pause-detail').textContent = count === 0
        ? tSettings('openingPauseOff')
        : tSettingsFmt(count === 1 ? 'openingPauseOneAppFmt' : 'openingPauseAppsFmt', { count, seconds });
}

function syncDesktopRow(row) {
    const { websites, apps, seconds } = getOpeningPause();
    row.classList.remove('hidden');
    document.getElementById('opening-pause-title').textContent = tSettings('openingPauseTitle');
    document.getElementById('opening-pause-detail').textContent = websites.length + apps.length === 0
        ? tSettings('openingPauseOff')
        : tSettingsFmt('openingPauseItemsFmt', { items: formatEditorItemCounts({ websites: websites.length, apps: apps.length }), seconds });
    renderOpeningPauseSettings();
}

/** With `open`, shows the settings and gets the answer once they are closed. */
async function refresh(open) {
    try {
        status = await tauriAPI.screentimeOpeningPause(open);
    } catch (error) {
        console.warn('[opening-pause] no answer:', error);
    }
    syncOpeningPause();
}

export async function setupOpeningPause() {
    if (!state.isIOS) {
        document.getElementById('opening-pause-row')?.addEventListener('click', () => { void openOpeningPauseSettings(); });
        setupOpeningPauseSettings();
        syncOpeningPause();
        return;
    }
    document.getElementById('opening-pause-row')?.addEventListener('click', () => { void refresh(true); });
    await refresh(false);
}

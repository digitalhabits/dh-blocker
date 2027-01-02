// "Pause before opening" on iPhone and iPad. Its screens are native
// (OpeningPause*.swift in the Screen Time plugin); this is the row on the front
// page that opens them.
import { state } from './state.js';
import { tauriAPI } from './tauri-api.js';
import { tSettings, tSettingsFmt } from './i18n.js';

/** `{ supported, appCount, seconds }`, or null before the first answer. */
let status = null;

export function syncOpeningPause() {
    const row = document.getElementById('opening-pause-row');
    if (!row) return;
    row.classList.toggle('hidden', !status?.supported);
    if (!status?.supported) return;
    const { appCount: count, seconds } = status;
    document.getElementById('opening-pause-title').textContent = tSettings('openingPauseTitle');
    document.getElementById('opening-pause-detail').textContent = count === 0
        ? tSettings('openingPauseOff')
        : tSettingsFmt(count === 1 ? 'openingPauseOneAppFmt' : 'openingPauseAppsFmt', { count, seconds });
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
    if (!state.isIOS) return;
    document.getElementById('opening-pause-row')?.addEventListener('click', () => { void refresh(true); });
    await refresh(false);
}

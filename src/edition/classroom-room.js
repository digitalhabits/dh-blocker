export const ROOM_CODE_LENGTH = 6;
export const ROOM_NAME_LIMIT = 60;
const ROOM_MAX_MS = 4 * 60 * 60_000;
const MAX_CHALLENGE_WORDS = 150;

// Same format the room service makes (classroom/rooms.mjs): three letters, three digits, shown as KLM-482.
export const ROOM_CODE_PATTERN = /^[A-HJ-NP-Z]{3}[2-9]{3}$/;

export function normaliseRoomCode(input) {
    return input.toUpperCase().replace(/[\s-]/g, '');
}

export function formatRoomCode(input) {
    const code = normaliseRoomCode(input).replace(/[^A-Z0-9]/g, '').slice(0, ROOM_CODE_LENGTH);
    return code.length > 3 ? `${code.slice(0, 3)}-${code.slice(3)}` : code;
}

export function normaliseName(input) {
    return Array.from(input.trim().replace(/\s+/g, ' ')).slice(0, ROOM_NAME_LIMIT).join('');
}

function validLeave(leave) {
    if (leave?.type === 'challenge') {
        return Number.isInteger(leave.words) && leave.words >= 1 && leave.words <= MAX_CHALLENGE_WORDS;
    }
    // The teacher's code always leaves; `words` adds a typing exit beside it.
    return leave?.type === 'code'
        && (leave.words === undefined || (Number.isInteger(leave.words) && leave.words >= 1 && leave.words <= MAX_CHALLENGE_WORDS))
        && typeof leave.salt === 'string' && /^[0-9a-f]{16,64}$/.test(leave.salt)
        && typeof leave.codeHash === 'string' && /^[0-9a-f]{64}$/.test(leave.codeHash);
}

function validList(value) {
    return Array.isArray(value) && value.every((entry) => typeof entry === 'string' && entry.trim().length > 0);
}

export function validatePreview(room, now = Date.now()) {
    if (!room || !Number.isSafeInteger(room.endsAt) || room.endsAt <= now || room.endsAt - now > ROOM_MAX_MS) return null;
    if (typeof room.roomId !== 'string' || !/^[a-zA-Z0-9_-]{1,80}$/.test(room.roomId)) return null;
    if (typeof room.name !== 'string' || !normaliseName(room.name)) return null;
    if (room.mode !== 'allowlist' && room.mode !== 'blocklist') return null;
    if (!validList(room.websites) || !validList(room.apps) || (!room.websites.length && !room.apps.length)) return null;
    if (!validLeave(room.leave)) return null;
    const { roomId, mode, websites, apps, endsAt, leave } = room;
    // Names that are not lists of text are dropped whole, leaving the built-in
    // ones: a blocked app may then go unmatched on this computer, and an
    // allowed one stays closed and is reported as not found.
    const appAliases = Array.isArray(room.appAliases) && room.appAliases.every(validList) ? room.appAliases : [];
    const line = typeof room.line === 'string' ? room.line.trim().slice(0, 120) : '';
    const teacher = typeof room.teacher === 'string' ? room.teacher.trim().slice(0, ROOM_NAME_LIMIT) : '';
    const version = Number.isSafeInteger(room.version) && room.version > 0 ? room.version : 0;
    // Parts of allowed sites that Focus hides. A malformed one is dropped, which
    // leaves that part showing on a site the class allows anyway.
    const text = (value) => typeof value === 'string' && value.length > 0;
    const hide = (Array.isArray(room.hide) ? room.hide : [])
        .filter((part) => text(part?.site) && text(part.name) && (text(part.item) || text(part.selector)))
        .map(({ site, item, selector, name }) => ({ site, ...(text(item) ? { item } : { selector }), name: name.slice(0, 60) }));
    return { roomId, name: normaliseName(room.name), mode, websites, apps, appAliases, endsAt, leave, line, teacher, version, hide };
}

// macOS matches bundle names, Windows matches executable names. Expand only
// the named application, alongside the teacher's original entry. A classroom
// can send further names for its apps (appAliases); these are the fallback.
const APP_ALIASES = [
    ['Google Chrome', 'chrome'], ['Microsoft Edge', 'msedge'], ['Brave Browser', 'brave'],
    ['Microsoft Word', 'WINWORD'], ['Microsoft Excel', 'EXCEL'], ['Microsoft PowerPoint', 'POWERPNT'],
    ['Microsoft Outlook', 'OUTLOOK', 'olk'], ['Microsoft OneNote', 'ONENOTE'], ['Microsoft Teams', 'ms-teams'],
    ['Visual Studio Code', 'Code'], ['zoom.us', 'Zoom'], ['Adobe Acrobat Reader', 'AcroRd32'],
];

export function appMatches(app, sent = []) {
    const original = app.trim();
    const key = original.replace(/\.exe$/i, '').toLowerCase();
    const aliases = [...sent, ...APP_ALIASES].filter((names) => names.some((name) => name.trim().toLowerCase() === key));
    return [original, ...aliases.flat().map((name) => name.trim())];
}

export function expandAppAliases(apps, sent = []) {
    return [...new Map(apps.flatMap((app) => appMatches(app, sent)).map((app) => [app.toLowerCase(), app])).values()];
}

const BROWSERS = ['google chrome', 'safari', 'microsoft edge', 'firefox', 'brave', 'opera', 'arc'];

/** Allowed apps this computer does not have. A classroom usually allows every
 *  common browser, so missing ones are only worth a warning when none is here. */
export function missingAllowedApps(apps, installed, sent = []) {
    if (!installed.length) return [];
    const names = new Set(installed.map((name) => name.toLowerCase().replace(/\.exe$/i, '')));
    const missing = apps.filter((app) => !appMatches(app, sent).some((name) => names.has(name.toLowerCase().replace(/\.exe$/i, ''))));
    const isBrowser = (app) => BROWSERS.includes(app.trim().toLowerCase());
    return apps.some((app) => isBrowser(app) && !missing.includes(app)) ? missing.filter((app) => !isBrowser(app)) : missing;
}

function hex(bytes) {
    return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
}

export function newJoinEpoch(crypto = globalThis.crypto) {
    if (typeof crypto.randomUUID === 'function') return crypto.randomUUID();
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    const value = hex(bytes);
    return `${value.slice(0, 8)}-${value.slice(8, 12)}-${value.slice(12, 16)}-${value.slice(16, 20)}-${value.slice(20)}`;
}

let installId;
export function getInstallId() {
    if (installId) return installId;
    const key = 'classroomInstallId';
    try { installId = globalThis.localStorage.getItem(key); } catch { /* This run only. */ }
    if (installId && /^[0-9a-f-]{36}$/.test(installId)) return installId;
    installId = newJoinEpoch();
    try { globalThis.localStorage.setItem(key, installId); } catch { /* This run only. */ }
    return installId;
}

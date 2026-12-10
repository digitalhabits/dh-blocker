import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { createChallengeController } from '../challenge-controller.js';
import { render } from '../render.js';
import { state } from '../state.js';
import { tauriAPI } from '../tauri-api.js';
import { escapeHtml } from '../utils.js';
import {
    expandAppAliases, getInstallId, missingAllowedApps, newJoinEpoch, normaliseName,
    normaliseRoomCode, ROOM_CODE_LENGTH, ROOM_NAME_LIMIT, validatePreview,
} from './classroom-room.js';
import './classroom.css';

let bar;
let modal;
let joined;
let session;
let expiryTimer;
let notice = '';
let lastBarHtml;
let returnFocus;

const PRIVACY_LEAD = {
    en: 'When you join a classroom room, the service shares the name you confirm and your check-in status with your teacher. Your teacher cannot see which websites or apps you use.',
    da: 'Når du deltager i et klasserum, deler tjenesten det navn, du bekræfter, og din status i rummet med din lærer. Din lærer kan ikke se, hvilke hjemmesider eller apps du bruger.',
    'zh-CN': '加入课堂房间时，服务会向老师提供你确认的姓名和签到状态。老师无法看到你使用了哪些网站或应用。',
};

export function editionPrivacyLead(language) {
    return PRIVACY_LEAD[language] ?? PRIVACY_LEAD.en;
}

function endTime(timestamp) {
    return new Date(timestamp).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

function activeRoom(now = Date.now()) {
    return joined && joined.startedAt <= now && now < joined.endsAt ? joined : null;
}

export function editionWarningSpace(now) {
    const room = activeRoom(now);
    if (!room?.apps.length) return null;
    const { roomId, name, mode, apps } = room;
    return { blocklist: { id: `classroom:${roomId}`, name, mode, apps }, source: 'classroom' };
}

export function renderEdition() {
    if (!bar) return;
    const room = activeRoom();
    const controls = room
        ? `<div><strong>${escapeHtml(room.name)}</strong><div class="classroom-meta">Checked in as ${escapeHtml(room.studentName)} · Ends at ${escapeHtml(endTime(room.endsAt))}</div></div>
           <button type="button" class="modal-btn cancel-btn" data-room-action="leave">Leave room</button>`
        : '<button type="button" class="modal-btn cancel-btn" data-room-action="join">Join classroom room</button>';
    const html = `<div class="classroom-room-summary">${controls}</div>${notice ? `<p role="status" class="classroom-meta">${escapeHtml(notice)}</p>` : ''}`;
    if (html === lastBarHtml) return;
    bar.innerHTML = html;
    lastBarHtml = html;
}

function ruleRows(label, items) {
    return `<div class="classroom-rules-row"><strong>${label}</strong><span>${items.length ? items.map(escapeHtml).join(', ') : 'None'}</span></div>`;
}

function previewHtml({ room, missingApps }) {
    const allow = room.mode === 'allowlist';
    const leave = room.leave.type === 'code'
        ? 'To leave early, enter the code from your teacher.'
        : `To leave early, complete a ${room.leave.words}-word typing challenge.`;
    const closing = room.apps.length ? '<p>Open apps that the room blocks may close. Save your work before joining.</p>' : '';
    const dim = [room.websites.length ? 'sites' : '', room.apps.length ? 'apps' : ''].filter(Boolean).join(' and ');
    const unchanged = room.websites.length && room.apps.length ? '' : room.websites.length ? ' Your personal app rules still apply.' : ' Your personal website rules still apply.';
    const browser = allow && room.apps.length && room.websites.length ? '<p>To visit an allowed site, use a browser that the room also allows.</p>' : '';
    const matching = room.apps.length ? '<p>Common apps are matched by name on macOS and Windows. Other apps may use a different name on this device.</p>' : '';
    return `<h3 id="classroom-dialog-title" tabindex="-1" data-room-focus>${escapeHtml(room.name)}</h3>
        <p><strong>Ends at ${escapeHtml(endTime(room.endsAt))}</strong></p>
        <p>${allow ? `Only the listed ${dim} will be allowed while the room is active.${unchanged}` : `The room adds the listed ${dim} to your personal blocks.`}</p>
        <div class="classroom-rules">${room.websites.length ? ruleRows(allow ? 'Allowed sites' : 'Blocked sites', room.websites) : ''}${room.apps.length ? ruleRows(allow ? 'Allowed apps' : 'Blocked apps', room.apps) : ''}</div>${browser}${matching}
        ${missingApps.length ? `<p class="form-hint warning">Some allowed apps could not be found on this device: ${escapeHtml(missingApps.join(', '))}.</p>` : ''}
        ${closing}<p>${leave}</p>
        <p>Your teacher sees the name you confirm, whether you edited it and whether your blocking is on. They never see which websites or apps you use.</p>
        <label for="classroom-student-name">Your name</label>
        <input id="classroom-student-name" class="classroom-input" name="name" maxlength="${ROOM_NAME_LIMIT}" autocomplete="off">`;
}

function leaveHtml(room) {
    const code = room.leave.type === 'code';
    return `<h3 id="classroom-dialog-title">Leave ${escapeHtml(room.name)}?</h3>
        <p>${code ? 'Enter the leave code from your teacher.' : 'Type the passage below to leave early.'}</p>
        ${code ? `<label for="classroom-leave-code">Teacher’s code</label>
            <input id="classroom-leave-code" class="classroom-input" name="code" inputmode="numeric" maxlength="4" autocomplete="off" data-room-focus>` : `
            <div id="classroom-challenge-text" class="challenge-text"></div>
            <textarea id="classroom-challenge-input" class="challenge-input" aria-label="Type the passage" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" data-room-focus></textarea>
            <div class="challenge-progress"><div id="classroom-progress-bar" class="challenge-progress-bar"></div></div>`}`;
}

function showSession(current) {
    session = current;
    modal.classList.remove('hidden');
    const content = current.view === 'find'
        ? `<h3 id="classroom-dialog-title">Join a classroom room</h3>
           <label for="classroom-room-code">Room code</label>
           <input id="classroom-room-code" class="classroom-input" name="code" placeholder="ABC 234" maxlength="12" autocomplete="off" autocapitalize="characters" spellcheck="false" data-room-focus>`
        : current.view === 'preview' ? previewHtml(current) : leaveHtml(current.room);
    const submit = current.view === 'find' ? 'Find room' : current.view === 'preview' ? 'Join room' : 'Leave room';
    modal.firstElementChild.innerHTML = `${content}
        <p class="form-hint warning hidden" data-room-error role="alert"></p>
        <div class="modal-buttons">
            <button type="button" class="modal-btn cancel-btn" data-room-action="close">${current.view === 'leave' ? 'Stay in room' : 'Cancel'}</button>
            <button type="submit" class="modal-btn black-btn">${submit}</button>
        </div>`;
    if (current.view === 'leave' && current.room.leave.type === 'challenge') {
        current.challenge = createChallengeController({
            textEl: document.getElementById('classroom-challenge-text'),
            inputEl: document.getElementById('classroom-challenge-input'),
            progressBarEl: document.getElementById('classroom-progress-bar'),
            confirmBtnEl: modal.querySelector('[type="submit"]'),
            modalContentEl: modal.firstElementChild,
        });
        current.challenge.open({ difficulty: { type: 'random-words', count: current.room.leave.words } });
    }
    if (current.view === 'preview') modal.querySelector('#classroom-student-name').value = current.suggestedName;
    modal.firstElementChild.scrollTop = 0;
    modal.querySelector('[data-room-focus]')?.focus({ preventScroll: true });
}

function closeSession() {
    if (!session) return;
    session.challenge?.reset();
    session = null;
    modal.classList.add('hidden');
    modal.firstElementChild.replaceChildren();
    if (returnFocus?.isConnected) returnFocus.focus();
    else bar.querySelector('button')?.focus();
    returnFocus = null;
}

function showError(message) {
    const error = modal.querySelector('[data-room-error]');
    error.textContent = message;
    error.classList.toggle('hidden', !message);
}

async function requestRoom(request) {
    try {
        return await invoke('classroom_request', { request });
    } catch {
        return { status: 0 };
    }
}

function requestError(status) {
    if (status === 404) return 'No room found. Check the code with your teacher.';
    if (status === 410) return 'This room has ended.';
    if (status === 409) return 'This room cannot accept more students.';
    if (!status) return 'Could not reach the classroom service. Check your connection and try again.';
    return 'The classroom service could not complete the request. Try again.';
}

async function inspectRoom(current, codeInput) {
    const code = normaliseRoomCode(codeInput);
    if (code.length !== ROOM_CODE_LENGTH || !/^[A-Z0-9]+$/.test(code)) {
        showError('Enter the six-character room code.');
        return;
    }
    const result = await requestRoom({ action: 'lookup', code });
    if (session !== current) return;
    if (result?.status !== 200) {
        showError(requestError(result?.status));
        return;
    }
    const room = validatePreview(result.body);
    if (!room) {
        showError('This room’s rules or end time could not be verified. Ask your teacher for a new room code.');
        return;
    }
    const allowed = room.mode === 'allowlist' && room.apps.length > 0;
    const [suggestion, apps] = await Promise.all([
        invoke('classroom_suggested_name').catch(() => ''),
        allowed ? tauriAPI.listInstalledApps().catch(() => []) : [],
    ]);
    if (session !== current) return;
    const suggestedName = normaliseName(suggestion || '');
    const installed = (apps || []).flatMap((app) => [app.display_name, app.process_name]).filter(Boolean);
    showSession({ view: 'preview', room, suggestedName, missingApps: missingAllowedApps(room.apps, installed) });
}

function reportLeft({ roomId, installId, token }) {
    void requestRoom({ action: 'depart', roomId, installId, token });
}

async function joinRoom(current, nameInput) {
    const name = normaliseName(nameInput);
    if (!name) {
        showError('Enter the name your teacher should see.');
        return;
    }
    if (!validatePreview(current.room)) {
        showError('This room has ended.');
        return;
    }
    const installId = getInstallId();
    const result = await requestRoom({
        action: 'join', roomId: current.room.roomId,
        installId, name, nameEdited: name !== current.suggestedName,
    });
    if (result?.status !== 200 || typeof result.body?.token !== 'string' || !result.body.token) {
        showError(requestError(result?.status));
        return;
    }
    const room = {
        ...current.room, apps: expandAppAliases(current.room.apps), installId, token: result.body.token,
        joinEpoch: newJoinEpoch(), startedAt: Date.now(), studentName: result.body.name || name,
    };
    try {
        // Cache the room for warning attribution while the native app watcher
        // applies it. The Rust side commits before reporting success.
        joined = room;
        await invoke('classroom_save_room', { room });
    } catch {
        joined = null;
        reportLeft(room);
        showError('The room could not be saved on this device. Try joining again.');
        return;
    }
    notice = '';
    scheduleExpiry();
    render();
    closeSession();
}

function finishRoom(room, message) {
    if (joined?.joinEpoch !== room.joinEpoch) return;
    joined = null;
    notice = message;
    clearTimeout(expiryTimer);
    render();
    if (session?.view === 'leave') closeSession();
}

// The teacher changed the rules; the stored room is already rewritten.
async function reloadRoom(room) {
    const stored = await invoke('classroom_load_room').catch(() => null);
    if (joined?.joinEpoch !== room.joinEpoch || stored?.joinEpoch !== room.joinEpoch) return;
    joined = stored;
    render();
}

function scheduleExpiry() {
    clearTimeout(expiryTimer);
    const room = joined;
    if (!room) return;
    expiryTimer = setTimeout(() => {
        if (joined?.joinEpoch !== room.joinEpoch) return;
        if (Date.now() < room.endsAt) {
            scheduleExpiry();
            return;
        }
        finishRoom(room, `${room.name} has ended.`);
        void invoke('classroom_leave_room', { joinEpoch: room.joinEpoch }).catch(() => {});
    }, Math.max(0, room.endsAt - Date.now()));
}

async function leaveRoom(current, codeInput) {
    const room = current.room;
    if (room.joinEpoch !== activeRoom()?.joinEpoch) return;
    if (current.challenge) {
        if (current.challenge.handleConfirm().status !== 'ok') return;
    }
    const result = await invoke('classroom_leave_room', { joinEpoch: room.joinEpoch, code: codeInput });
    if (session !== current) return;
    if (result === 'wrongCode') {
        showError('That code did not match.');
        modal.querySelector('[name="code"]').select();
        return;
    }
    if (result === 'left') reportLeft(room);
    finishRoom(room, result === 'left' ? `You left ${room.name}.` : `${room.name} has ended.`);
}

async function submit(event) {
    event.preventDefault();
    const current = session;
    if (!current || current.busy) return;
    const fields = new FormData(event.currentTarget);
    current.busy = true;
    modal.querySelector('[type="submit"]').disabled = true;
    showError('');
    try {
        if (current.view === 'find') await inspectRoom(current, String(fields.get('code') || ''));
        else if (current.view === 'preview') await joinRoom(current, String(fields.get('name') || ''));
        else await leaveRoom(current, String(fields.get('code') || ''));
    } catch {
        if (session === current) showError('This device could not complete the room change. Try again.');
    } finally {
        if (session === current) {
            current.busy = false;
            modal.querySelector('[type="submit"]').disabled = false;
        }
    }
}

function handleModalKey(event) {
    if (event.key === 'Escape' && !session?.busy) {
        event.preventDefault();
        event.stopPropagation();
        closeSession();
    }
    if (event.key !== 'Tab') return;
    const targets = [...modal.querySelectorAll('button:not([disabled]), input, textarea')];
    const first = targets[0];
    const last = targets[targets.length - 1];
    if (event.shiftKey && (document.activeElement === first || document.activeElement?.id === 'classroom-dialog-title')) {
        event.preventDefault();
        last?.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first?.focus();
    }
}

export async function setupEdition() {
    if (state.isIOS || bar) return;
    const list = document.getElementById('blocklists-container');
    bar = document.createElement('section');
    bar.className = 'classroom-room-bar';
    list.before(bar);

    modal = document.createElement('div');
    modal.className = 'modal-overlay classroom-room-modal hidden';
    modal.setAttribute('role', 'dialog');
    modal.setAttribute('aria-modal', 'true');
    modal.setAttribute('aria-labelledby', 'classroom-dialog-title');
    modal.innerHTML = '<form class="modal-content classroom-dialog"></form>';
    list.closest('.container')?.append(modal);
    if (!modal.isConnected) document.body.append(modal);
    bar.addEventListener('click', (event) => {
        const button = event.target.closest('[data-room-action]');
        if (!button) return;
        returnFocus = button;
        if (button.dataset.roomAction === 'join') showSession({ view: 'find' });
        else if (activeRoom()) showSession({ view: 'leave', room: activeRoom() });
    });
    modal.addEventListener('click', (event) => {
        if (!session?.busy && (event.target === modal || event.target.closest('[data-room-action="close"]'))) closeSession();
    });
    modal.addEventListener('keydown', handleModalKey);
    modal.firstElementChild.addEventListener('submit', (event) => void submit(event));
    await listen('classroom://room-status', ({ payload }) => {
        const room = joined;
        if (!room || payload?.roomId !== room.roomId || payload.joinEpoch !== room.joinEpoch) return;
        if (payload.status === 'released') finishRoom(room, `Your teacher released you from ${room.name}.`);
        else if (payload.status === 'ended') finishRoom(room, `${room.name} has ended.`);
        else if (payload.status === 'updated') void reloadRoom(room);
    }).catch(() => {});
    joined = await invoke('classroom_load_room').catch(() => null);
    scheduleExpiry();
    renderEdition();
}
export const UPDATE_MANIFEST_URL = 'https://digitalhabits.github.io/dh-blocker/latest-classroom-versions.json';
// Classroom was never released as ReDD Blocker, so the rename notice does not apply.
export const SHOWS_REBRAND_NOTICE = false;
// Every browser starts on Automation; mirrors src-tauri/src/blocking_method.rs.
export const AUTOMATION_DEFAULT = true;

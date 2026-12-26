import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { createChallengeController } from '../challenge-controller.js';
import { getSettingsLanguage } from '../i18n.js';
import { render } from '../render.js';
import { isScheduleSegmentActiveNow } from '../schedule-editor.js';
import { state } from '../state.js';
import { tauriAPI } from '../tauri-api.js';
import { escapeHtml } from '../utils.js';
import {
    expandAppAliases, getInstallId, missingAllowedApps, newJoinEpoch, normaliseName,
    formatRoomCode, normaliseRoomCode, ROOM_CODE_PATTERN, ROOM_NAME_LIMIT, validatePreview,
} from './classroom-room.js';
import { appIconUrl } from './classroom-icons.js';
import './classroom.css';

// The Classroom tab: join with a code, check the rules, see the running lesson, leave early.
// "For myself" is the normal Blocker, shown by hiding this panel.
let tabs;
let panel;
let status;
let joinForm;
let modal;
let joined;
let session;
let leaveSession = null;
let expiryTimer;
let notice = null;
let lastStatusHtml;
let tab = 'classroom';

const COPY = {
    en: {
        tabClassroom: 'Classroom', tabSelf: 'For myself',
        joinTitle: 'Join your class', joinLead: 'Type the code your teacher shows you.',
        codeLabel: 'Classroom code', find: 'Find classroom',
        nextCode: 'Next lesson? Enter a classroom code', join: 'Join',
        previewCode: (code) => `Classroom ${code}`, until: (time, teacher) => teacher ? `Until ${time} with ${teacher}` : `Until ${time}`,
        onlyThese: 'Only these will work', theseBlocked: 'These will be blocked', none: 'None',
        hidden: (site) => `Hidden on ${site}`, hiddenNote: (sites) => `To open ${sites}, you need our browser extension, Focus.`,
        browserTip: 'To visit an allowed website, use a browser the classroom also allows.',
        missing: (apps) => `Not found on this computer: ${apps}.`,
        leaveRule: (code, words) => `If you need to leave early, you can ${!code ? `type ${words} words` : words ? `enter a code from your teacher or type ${words} words` : 'enter a code from your teacher'} (your teacher will see that you left).`,
        privacy: 'Your teacher sees whether blocking is on. Nothing else.',
        nameLabel: 'Your name', nameHint: 'Your teacher sees this name.',
        cancel: 'Cancel', joinClassroom: 'Join classroom',
        roomWhen: (teacher, time, left) => `${teacher ? `With ${teacher} · ends` : 'Ends'} ${time} · ${left}`,
        checkedIn: (name) => `Checked in as ${name}`,
        minutesLeft: (n) => n === 1 ? '1 minute left' : `${n} minutes left`,
        leave: 'Leave', worksNow: 'What works right now', blockedNow: 'What’s blocked right now',
        websites: 'Websites', apps: 'Apps', allWebsites: 'All websites', allApps: 'All apps',
        ownKeepRunning: 'Your own focus spaces keep running during the lesson.', seeThem: 'See them',
        ended: (name) => `${name} has ended`, excused: (name) => `Your teacher excused you from ${name}`,
        left: (name) => `You left ${name}`, dismiss: 'Close',
        leaveTitle: (name) => `Leave ${name}?`, leaveLead: 'If you need something, you could ask your teacher instead.',
        typeThis: 'To leave, type the following:', typeHere: 'Type it here',
        enterCode: 'Enter the leave code from your teacher.', codeFromTeacher: 'Teacher’s code',
        stay: 'Stay in the classroom', leaveClassroom: 'Leave classroom',
        errCode: 'Enter a code like KLM-482.', errNotFound: 'No classroom found. Check the code with your teacher.',
        errEnded: 'This classroom has ended.', errFull: 'This classroom can’t take more students.',
        errOffline: 'Couldn’t reach the classroom service. Check your connection and try again.',
        errService: 'The classroom service couldn’t finish that. Try again.',
        errRules: 'This classroom’s rules couldn’t be checked. Ask your teacher for a new code.',
        errName: 'Enter the name your teacher should see.', errSave: 'The classroom couldn’t be saved on this computer. Try joining again.',
        errWrongCode: 'That code didn’t match.', errTooManyCodes: 'Too many wrong codes. Wait 30 seconds, then try again.', orCode: 'Or type the leave code from your teacher:', errDevice: 'This computer couldn’t finish that. Try again.',
    },
    da: {
        tabClassroom: 'Klasseværelse', tabSelf: 'For mig selv',
        joinTitle: 'Deltag i din klasse', joinLead: 'Skriv den kode, din lærer viser dig.',
        codeLabel: 'Klasseværelsets kode', find: 'Find klasseværelse',
        nextCode: 'Næste lektion? Skriv en kode', join: 'Deltag',
        previewCode: (code) => `Klasseværelse ${code}`, until: (time, teacher) => teacher ? `Indtil ${time} med ${teacher}` : `Indtil ${time}`,
        onlyThese: 'Kun disse virker', theseBlocked: 'Disse blokeres', none: 'Ingen',
        hidden: (site) => `Skjult på ${site}`, hiddenNote: (sites) => `For at åbne ${sites} skal du bruge vores browserudvidelse, Focus.`,
        browserTip: 'Brug en browser, som klasseværelset også tillader, for at besøge en tilladt hjemmeside.',
        missing: (apps) => `Findes ikke på denne computer: ${apps}.`,
        leaveRule: (code, words) => `Hvis du har brug for at gå før tid, kan du ${!code ? `skrive ${words} ord` : words ? `indtaste en kode fra din lærer eller skrive ${words} ord` : 'indtaste en kode fra din lærer'} (din lærer kan se, at du er gået).`,
        privacy: 'Din lærer kan se, om blokeringen er slået til. Intet andet.',
        nameLabel: 'Dit navn', nameHint: 'Din lærer ser dette navn.',
        cancel: 'Annullér', joinClassroom: 'Deltag i klasseværelset',
        roomWhen: (teacher, time, left) => `${teacher ? `Med ${teacher} · slutter` : 'Slutter'} ${time} · ${left}`,
        checkedIn: (name) => `Deltager som ${name}`,
        minutesLeft: (n) => n === 1 ? '1 minut tilbage' : `${n} minutter tilbage`,
        leave: 'Forlad', worksNow: 'Det virker lige nu', blockedNow: 'Det er blokeret lige nu',
        websites: 'Hjemmesider', apps: 'Apps', allWebsites: 'Alle hjemmesider', allApps: 'Alle apps',
        ownKeepRunning: 'Dine egne fokusrum kører videre under lektionen.', seeThem: 'Se dem',
        ended: (name) => `${name} er slut`, excused: (name) => `Din lærer har fritaget dig fra ${name}`,
        left: (name) => `Du forlod ${name}`, dismiss: 'Luk',
        leaveTitle: (name) => `Forlad ${name}?`, leaveLead: 'Hvis du har brug for noget, kan du spørge din lærer i stedet.',
        typeThis: 'Skriv følgende for at gå:', typeHere: 'Skriv det her',
        enterCode: 'Skriv koden fra din lærer.', codeFromTeacher: 'Lærerens kode',
        stay: 'Bliv i klasseværelset', leaveClassroom: 'Forlad klasseværelset',
        errCode: 'Skriv en kode som KLM-482.', errNotFound: 'Intet klasseværelse fundet. Tjek koden med din lærer.',
        errEnded: 'Dette klasseværelse er slut.', errFull: 'Dette klasseværelse kan ikke tage flere elever.',
        errOffline: 'Kunne ikke nå klasseværelsestjenesten. Tjek din forbindelse, og prøv igen.',
        errService: 'Klasseværelsestjenesten kunne ikke gøre det færdigt. Prøv igen.',
        errRules: 'Klasseværelsets regler kunne ikke tjekkes. Bed din lærer om en ny kode.',
        errName: 'Skriv det navn, din lærer skal se.', errSave: 'Klasseværelset kunne ikke gemmes på denne computer. Prøv at deltage igen.',
        errWrongCode: 'Koden passede ikke.', errTooManyCodes: 'For mange forkerte koder. Vent 30 sekunder, og prøv igen.', orCode: 'Eller skriv koden fra din lærer:', errDevice: 'Denne computer kunne ikke gøre det færdigt. Prøv igen.',
    },
};

const PRIVACY_LEAD = {
    en: 'When you join a classroom, your teacher sees the name you confirm and whether blocking is on. Your teacher never sees which websites or apps you use.',
    da: 'Når du deltager i et klasseværelse, ser din lærer det navn, du bekræfter, og om blokeringen er slået til. Din lærer ser aldrig, hvilke hjemmesider eller apps du bruger.',
    'zh-CN': '加入课堂时，老师会看到你确认的姓名以及拦截是否开启。老师永远看不到你使用了哪些网站或应用。',
};

function t(key, ...args) {
    const value = (COPY[getSettingsLanguage()] ?? COPY.en)[key] ?? COPY.en[key];
    return typeof value === 'function' ? value(...args) : value;
}

export function editionPrivacyLead(language) {
    return PRIVACY_LEAD[language] ?? PRIVACY_LEAD.en;
}

function endTime(timestamp) {
    return new Date(timestamp).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

function activeRoom(now = Date.now()) {
    return joined && joined.startedAt <= now && now < joined.endsAt ? joined : null;
}

// A joined room counts as a running block for the Uninstall button: leaving
// has a rule the teacher set, and uninstalling must not be a way around it.
export function editionHoldsUninstall(now = Date.now()) {
    return !!activeRoom(now);
}

export function editionWarningSpace(now) {
    const room = activeRoom(now);
    if (!room?.apps.length) return null;
    const { roomId, name, mode, apps } = room;
    // Past the first minute the card follows a rule change or restart, not the join.
    const updated = now - room.startedAt > 60_000;
    return { blocklist: { id: `classroom:${roomId}`, name, mode, apps, classroomUpdated: updated }, source: 'classroom' };
}

// --- Tabs and the status card ---------------------------------------------

function showTab(next) {
    tab = next;
    renderEdition();
    // The normal layout measures itself while visible, so redraw it on return.
    if (tab === 'self') render();
}

// The "no" sign for what is blocked, a tick for what still works.
function ruleIcon(allow) {
    return `<svg class="classroom-rules-icon" viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/>${allow ? '<path d="M8.5 12.2l2.5 2.5 4.5-5"/>' : '<path d="M5.7 5.7l12.6 12.6"/>'}</svg>`;
}

/** What the class hides, as [site, names] pairs. Same rule as classroom_focus.rs. */
function hiddenParts(room) {
    const bySite = new Map();
    if (room.mode !== 'allowlist') return [];
    for (const { site, name } of room.hide || []) {
        if (!room.websites.some((allowed) => site === allowed || site.endsWith(`.${allowed}`))) continue;
        bySite.set(site, [...(bySite.get(site) || []), name]);
    }
    return [...bySite];
}

/** The rules as chips, like the ones the teacher picked. The same before and
 *  after joining, so students recognise what they said yes to. */
function rulesHtml(room, title, before = false) {
    const allow = room.mode === 'allowlist';
    const chip = (item, icon = '') => `<li class="classroom-chip">${icon && `<img class="classroom-chip-icon" src="${escapeHtml(icon)}" alt="">`}${escapeHtml(item)}</li>`;
    const group = (kind, chips, empty) => `<div><p class="classroom-rules-kind">${kind}</p>${chips.length ? `<ul class="classroom-chips">${chips.join('')}</ul>` : `<p class="classroom-muted">${empty}</p>`}</div>`;
    const apps = room.appLabels?.length ? room.appLabels : room.apps;
    const hidden = hiddenParts(room);
    // An allow list naming only one kind of thing leaves the other kind alone.
    return `<p class="classroom-rules-title">${ruleIcon(allow)}${t(title)}</p>
            <div class="classroom-rules-cols">
                ${group(t('websites'), room.websites.map((site) => chip(site)), t(allow ? 'allWebsites' : 'none'))}
                ${group(t('apps'), apps.map((app) => chip(app, appIconUrl(app))), t(allow ? 'allApps' : 'none'))}
            </div>
            ${hidden.length ? `<div class="classroom-hidden">${hidden.map(([site, names]) => group(escapeHtml(t('hidden', site)), names.map((name) => chip(name)))).join('')}${before ? `<p class="classroom-muted">${escapeHtml(t('hiddenNote', new Intl.ListFormat(getSettingsLanguage()).format(hidden.map(([site]) => site))))}</p>` : ''}</div>` : ''}`;
}

// The student's own spaces that are on now, or whose schedule starts before the lesson ends.
function ownSpacesDuring(room) {
    const now = Date.now();
    const { activeBlocks = [], schedules = [] } = state.appData ?? {};
    if (activeBlocks.some((block) => !block.endTime || block.endTime > now)) return true;
    for (let at = now; at < room.endsAt; at += 5 * 60_000) {
        if (schedules.some((schedule) => isScheduleSegmentActiveNow(schedule, new Date(at)))) return true;
    }
    return false;
}

function roomCard(room) {
    const allow = room.mode === 'allowlist';
    const left = Math.max(1, Math.ceil((room.endsAt - Date.now()) / 60_000));
    return `<div class="classroom-card">
        <div class="classroom-card-head">
            <div>
                <h2 class="classroom-title">${escapeHtml(room.name)}</h2>
                <p class="classroom-muted">${escapeHtml(t('roomWhen', room.teacher, endTime(room.endsAt), t('minutesLeft', left)))}</p>
                <p class="classroom-muted classroom-checked-in">${escapeHtml(t('checkedIn', room.studentName))}</p>
                ${room.line ? `<p class="classroom-line">${escapeHtml(room.line)}</p>` : ''}
            </div>
            <button type="button" class="modal-btn cancel-btn classroom-leave-btn" data-room-action="leave">${t('leave')}</button>
        </div>
        <div class="classroom-rules">
            ${rulesHtml(room, allow ? 'worksNow' : 'blockedNow')}
        </div>
    </div>
    ${ownSpacesDuring(room) ? `<div class="classroom-strip"><span>${t('ownKeepRunning')}</span><button type="button" class="classroom-link" data-room-action="self">${t('seeThem')}</button></div>` : ''}`;
}

export function renderEdition() {
    if (!panel) return;
    tabs.querySelectorAll('[data-tab]').forEach((button) => {
        const active = button.dataset.tab === tab;
        button.classList.toggle('active', active);
        button.setAttribute('aria-selected', String(active));
        button.textContent = t(button.dataset.tab === 'classroom' ? 'tabClassroom' : 'tabSelf');
    });
    document.getElementById('main-content')?.classList.toggle('classroom-tab-open', tab === 'classroom');
    const room = activeRoom();
    const html = room ? roomCard(room) : notice
        ? `<div class="classroom-card classroom-notice"><button type="button" class="classroom-dismiss" data-room-action="dismiss" aria-label="${t('dismiss')}"><svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/></svg></button><h2 class="classroom-title">${escapeHtml(t(notice.kind, notice.name))}</h2></div>`
        : '';
    if (html !== lastStatusHtml) {
        status.innerHTML = html;
        lastStatusHtml = html;
    }
    joinForm.hidden = Boolean(room);
    if (!room && !session) showJoin();
}

// --- Join: find, then preview ------------------------------------------------

function showJoin() {
    session = { view: 'find' };
    joinForm.className = 'classroom-join';
    joinForm.innerHTML = `${notice ? '' : `<div class="classroom-join-intro">
            <h2 class="classroom-join-title">${t('joinTitle')}</h2>
            <p class="classroom-muted">${t('joinLead')}</p>
        </div>`}
        ${notice ? `<label for="classroom-room-code" class="classroom-label">${t('nextCode')}</label>` : ''}
        <div class="classroom-code-row">
            <label class="classroom-code-box">
                <span class="classroom-code-slots">
                <span class="classroom-code-sizer" aria-hidden="true">KLM-482</span>
                <span class="classroom-code-dash" aria-hidden="true" hidden><i>KLM</i>-</span>
                <input id="classroom-room-code" class="classroom-code" name="code" aria-label="${t('codeLabel')}" placeholder="KLM-482" maxlength="7" autocomplete="off" autocapitalize="characters" spellcheck="false">
                </span>
            </label>
            <button type="submit" class="classroom-primary">${t(notice ? 'join' : 'find')}</button>
        </div>
        <p class="form-hint warning hidden" data-room-error role="alert"></p>`;
}

function previewHtml({ room, code, missingApps }) {
    const allow = room.mode === 'allowlist';
    const notes = [
        t('privacy'),
        t('leaveRule', room.leave.type === 'code', room.leave.words),
        allow && room.apps.length && room.websites.length && t('browserTip'),
    ].filter(Boolean);
    return `<div class="classroom-preview-head">
            <h2 class="classroom-title" tabindex="-1" data-room-focus>${escapeHtml(room.name)}</h2>
            <span class="classroom-preview-code" aria-label="${escapeHtml(t('previewCode', formatRoomCode(code)))}">${escapeHtml(formatRoomCode(code))}</span>
        </div>
        <p class="classroom-muted">${escapeHtml(t('until', endTime(room.endsAt), room.teacher))}</p>
        ${room.line ? `<p class="classroom-line">${escapeHtml(room.line)}</p>` : ''}
        <div class="classroom-card classroom-chips-card">
            ${rulesHtml(room, allow ? 'onlyThese' : 'theseBlocked', true)}
        </div>
        <ul class="classroom-notes">${notes.map((note) => `<li>${note}</li>`).join('')}</ul>
        ${missingApps.length ? `<p class="form-hint warning">${escapeHtml(t('missing', missingApps.join(', ')))}</p>` : ''}
        <label for="classroom-student-name" class="classroom-label">${t('nameLabel')}</label>
        <input id="classroom-student-name" class="form-input" name="name" maxlength="${ROOM_NAME_LIMIT}" autocomplete="off">
        <p class="classroom-muted classroom-hint">${t('nameHint')}</p>
        <p class="form-hint warning hidden" data-room-error role="alert"></p>
        <div class="modal-buttons start-confirm-actions">
            <button type="button" class="modal-btn cancel-btn" data-room-action="close">${t('cancel')}</button>
            <button type="submit" class="modal-btn black-btn start-confirm-primary-btn">${t('joinClassroom')}</button>
        </div>`;
}

function showPreview(current) {
    session = current;
    // A new classroom is on screen; the note about the last one has done its job.
    notice = null;
    renderEdition();
    joinForm.className = 'classroom-join classroom-preview';
    joinForm.innerHTML = previewHtml(current);
    joinForm.querySelector('#classroom-student-name').value = current.suggestedName;
    joinForm.querySelector('[data-room-focus]')?.focus({ preventScroll: true });
}

// --- Leave: a dialog styled like the normal override challenge --------------

function leaveHtml(room) {
    // A classroom's code always leaves; some also let a student type their way out.
    const code = room.leave.type === 'code';
    const words = room.leave.words;
    const codeField = (focus) => `<input id="classroom-leave-code" class="form-input" name="code" inputmode="numeric" maxlength="4" autocomplete="off" aria-label="${t('codeFromTeacher')}"${focus ? ' data-room-focus' : ''}>`;
    return `<div class="start-confirm-header-room"><h3 id="classroom-dialog-title">${escapeHtml(t('leaveTitle', room.name))}</h3></div>
        <p class="classroom-muted">${t('leaveLead')}</p>
        ${words ? `
            <p class="override-challenge-instruction challenge-char-instruction">${t('typeThis')}</p>
            <div id="classroom-challenge-text" class="challenge-text"></div>
            <textarea id="classroom-challenge-input" class="challenge-input" aria-label="${t('typeHere')}" placeholder="${t('typeHere')}" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" data-room-focus></textarea>
            <div class="challenge-progress"><div id="classroom-progress-bar" class="challenge-progress-bar"></div></div>` : ''}
        ${code && words ? `<div class="classroom-leave-code-row">
                <label for="classroom-leave-code" class="classroom-muted">${t('orCode')}</label>${codeField(false)}</div>` : ''}
        ${code && !words ? `<p class="override-challenge-instruction challenge-char-instruction">${t('enterCode')}</p>
            <label for="classroom-leave-code" class="classroom-label">${t('codeFromTeacher')}</label>${codeField(true)}` : ''}
        <p class="form-hint warning hidden" data-room-error role="alert"></p>
        <div class="modal-buttons start-confirm-actions">
            <button type="button" class="modal-btn black-btn start-confirm-primary-btn" data-room-action="close">${t('stay')}</button>
            <button type="submit" class="modal-btn cancel-btn" data-leave-confirm>${t('leaveClassroom')}</button>
        </div>`;
}

function showLeave(room) {
    const current = { view: 'leave', room };
    leaveSession = current;
    modal.classList.remove('hidden');
    modal.firstElementChild.innerHTML = leaveHtml(room);
    if (room.leave.words) {
        current.challenge = createChallengeController({
            textEl: document.getElementById('classroom-challenge-text'),
            inputEl: document.getElementById('classroom-challenge-input'),
            progressBarEl: document.getElementById('classroom-progress-bar'),
            confirmBtnEl: modal.querySelector('[data-leave-confirm]'),
            modalContentEl: modal.firstElementChild,
        });
        current.challenge.open({ difficulty: { type: 'random-words', count: room.leave.words } });
    }
    modal.firstElementChild.scrollTop = 0;
    modal.querySelector('[data-room-focus]')?.focus({ preventScroll: true });
}

function closeLeave() {
    if (!leaveSession) return;
    leaveSession.challenge?.reset();
    leaveSession = null;
    modal.classList.add('hidden');
    modal.firstElementChild.replaceChildren();
    status.querySelector('[data-room-action="leave"]')?.focus();
}

// --- Shared --------------------------------------------------------------------

function showError(current, message) {
    const form = current?.view === 'leave' ? modal.firstElementChild : joinForm;
    const error = form.querySelector('[data-room-error]');
    if (!error) return;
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

function requestError(code) {
    if (code === 404) return t('errNotFound');
    if (code === 410) return t('errEnded');
    if (code === 409) return t('errFull');
    if (!code) return t('errOffline');
    return t('errService');
}

async function inspectRoom(current, codeInput) {
    const code = normaliseRoomCode(codeInput);
    if (!ROOM_CODE_PATTERN.test(code)) return showError(current, t('errCode'));
    const result = await requestRoom({ action: 'lookup', code });
    if (session !== current) return;
    if (result?.status !== 200) return showError(current, requestError(result?.status));
    const room = validatePreview(result.body);
    if (!room) return showError(current, t('errRules'));
    const allowed = room.mode === 'allowlist' && room.apps.length > 0;
    const [suggestion, apps] = await Promise.all([
        invoke('classroom_suggested_name').catch(() => ''),
        allowed ? tauriAPI.listInstalledApps().catch(() => []) : [],
    ]);
    if (session !== current) return;
    const installed = (apps || []).flatMap((app) => [app.display_name, app.process_name]).filter(Boolean);
    showPreview({
        view: 'preview', room, code, suggestedName: normaliseName(suggestion || ''),
        missingApps: missingAllowedApps(room.apps, installed, room.appAliases),
    });
}

// The student was told the teacher will see it, so keep trying while offline.
async function reportLeft(room) {
    const { roomId, installId, token, endsAt } = room;
    const result = await requestRoom({ action: 'depart', roomId, installId, token });
    const unsent = !result?.status || result.status >= 500;
    if (unsent && Date.now() < endsAt) setTimeout(reportLeft, 15_000, room);
}

async function joinRoom(current, nameInput) {
    const name = normaliseName(nameInput);
    if (!name) return showError(current, t('errName'));
    if (!validatePreview(current.room)) return showError(current, t('errEnded'));
    const installId = getInstallId();
    const result = await requestRoom({
        action: 'join', roomId: current.room.roomId,
        installId, name, nameEdited: name !== current.suggestedName,
    });
    if (result?.status !== 200 || typeof result.body?.token !== 'string' || !result.body.token) {
        return showError(current, requestError(result?.status));
    }
    const { appAliases, ...rules } = current.room;
    const room = {
        // apps is for matching and carries every name an app runs under;
        // appLabels is what the student is shown.
        ...rules, apps: expandAppAliases(rules.apps, appAliases), appLabels: rules.apps,
        installId, token: result.body.token,
        joinEpoch: newJoinEpoch(), startedAt: Date.now(), studentName: result.body.name || name,
    };
    try {
        // Cache the room for warning attribution while the native app watcher
        // applies it. The Rust side commits before reporting success.
        joined = room;
        await invoke('classroom_save_room', { room });
    } catch {
        joined = null;
        void reportLeft(room);
        return showError(current, t('errSave'));
    }
    notice = null;
    session = null;
    scheduleExpiry();
    render();
}

function finishRoom(room, kind) {
    if (joined?.joinEpoch !== room.joinEpoch) return;
    joined = null;
    notice = { kind, name: room.name };
    session = null;
    clearTimeout(expiryTimer);
    closeLeave();
    render();
}

// The teacher changed the rules; the stored room is already rewritten.
async function reloadRoom(room) {
    const stored = await invoke('classroom_load_room').catch(() => null);
    if (joined?.joinEpoch !== room.joinEpoch || stored?.joinEpoch !== room.joinEpoch) return;
    joined = stored;
    scheduleExpiry();
    render();
    redrawWarning();
}

// A warning shown before the room loaded fell back to "this block".
function redrawWarning() {
    import('../blocking-platform.js')
        .then(({ appBlockingWarningRows, renderAppBlockingWarningOverlay }) => {
            if (appBlockingWarningRows.size) renderAppBlockingWarningOverlay();
        })
        .catch(() => {});
}

function scheduleExpiry() {
    clearTimeout(expiryTimer);
    const room = joined;
    if (!room) return;
    expiryTimer = setTimeout(() => {
        if (joined?.joinEpoch !== room.joinEpoch) return;
        if (Date.now() < room.endsAt) return scheduleExpiry();
        finishRoom(room, 'ended');
        void invoke('classroom_leave_room', { joinEpoch: room.joinEpoch }).catch(() => {});
    }, Math.max(0, room.endsAt - Date.now()));
}

async function leaveRoom(current, codeInput) {
    const room = current.room;
    if (room.joinEpoch !== activeRoom()?.joinEpoch) return;
    // A typed code is its own way out and does not wait for the typing challenge.
    const code = codeInput.trim();
    if (!code && current.challenge && current.challenge.handleConfirm().status !== 'ok') return;
    const result = await invoke('classroom_leave_room', { joinEpoch: room.joinEpoch, code });
    if (leaveSession !== current) return;
    if (result === 'wrongCode' || result === 'tooManyCodes') {
        showError(current, t(result === 'wrongCode' ? 'errWrongCode' : 'errTooManyCodes'));
        modal.querySelector('[name="code"]')?.select();
        return;
    }
    if (result === 'left') void reportLeft(room);
    finishRoom(room, result === 'left' ? 'left' : 'ended');
}

async function submit(event, current) {
    event.preventDefault();
    if (!current || current.busy) return;
    const form = event.currentTarget;
    const fields = new FormData(form);
    // In the leave dialog the typing challenge owns the last button, so only the pressed one is held.
    const button = event.submitter ?? form.querySelector('[type="submit"]');
    // The typing challenge keeps "Leave" off until the passage is typed; a code sent on its own must not switch it on.
    const wasDisabled = button.disabled;
    current.busy = true;
    button.disabled = true;
    showError(current, '');
    try {
        if (current.view === 'find') await inspectRoom(current, String(fields.get('code') || ''));
        else if (current.view === 'preview') await joinRoom(current, String(fields.get('name') || ''));
        else await leaveRoom(current, String(fields.get('code') || ''));
    } catch {
        showError(current, t('errDevice'));
    } finally {
        current.busy = false;
        if (button.isConnected) button.disabled = wasDisabled;
    }
}

function handleModalKey(event) {
    if (event.key === 'Escape' && !leaveSession?.busy) {
        event.preventDefault();
        event.stopPropagation();
        closeLeave();
    }
    if (event.key !== 'Tab') return;
    const targets = [...modal.querySelectorAll('button:not([disabled]), input, textarea')];
    const first = targets[0];
    const last = targets[targets.length - 1];
    if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last?.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first?.focus();
    }
}

export async function setupEdition() {
    if (state.isIOS || panel) return;
    const main = document.getElementById('main-content');
    const header = document.createElement('div');
    header.className = 'classroom-header';
    tabs = document.createElement('div');
    tabs.className = 'classroom-tabs';
    tabs.setAttribute('role', 'tablist');
    tabs.innerHTML = ['classroom', 'self'].map((key) => `<button type="button" role="tab" class="classroom-tab" data-tab="${key}"></button>`).join('');
    panel = document.createElement('section');
    panel.className = 'classroom-panel';
    status = document.createElement('div');
    joinForm = document.createElement('form');
    joinForm.className = 'classroom-join';
    panel.append(status, joinForm);
    // The normal Settings, reachable from both tabs.
    const settings = document.getElementById('settings-btn').cloneNode(true);
    settings.id = 'classroom-settings-btn';
    settings.addEventListener('click', () => document.getElementById('settings-btn').click());
    header.append(tabs, settings);
    main.prepend(header, panel);

    modal = document.createElement('div');
    modal.className = 'modal-overlay classroom-room-modal hidden';
    modal.setAttribute('role', 'dialog');
    modal.setAttribute('aria-modal', 'true');
    modal.setAttribute('aria-labelledby', 'classroom-dialog-title');
    modal.innerHTML = '<form class="modal-content start-confirm-modal override-challenge classroom-dialog"></form>';
    document.body.append(modal);

    tabs.addEventListener('click', (event) => {
        const button = event.target.closest('[data-tab]');
        if (button) showTab(button.dataset.tab);
    });
    panel.addEventListener('click', (event) => {
        const action = event.target.closest('[data-room-action]')?.dataset.roomAction;
        if (action === 'self') showTab('self');
        else if (action === 'dismiss') {
            notice = null;
            session = null;
            renderEdition();
        }
        else if (action === 'leave' && activeRoom()) showLeave(activeRoom());
        else if (action === 'close' && !session?.busy) {
            session = null;
            renderEdition();
        }
    });
    panel.addEventListener('input', ({ target }) => {
        if (target.id !== 'classroom-room-code') return;
        target.value = formatRoomCode(target.value);
        // The dash stands in its place from the first letter, so nobody types it.
        target.previousElementSibling.hidden = !target.value || target.value.includes('-');
    });
    joinForm.addEventListener('submit', (event) => void submit(event, session));
    modal.addEventListener('click', (event) => {
        if (!leaveSession?.busy && (event.target === modal || event.target.closest('[data-room-action="close"]'))) closeLeave();
    });
    modal.addEventListener('keydown', handleModalKey);
    // A full four-digit code switches "Leave classroom" on without the typing; the
    // student still presses it. The typing challenge keeps its own say otherwise.
    modal.addEventListener('input', ({ target }) => {
        const code = modal.querySelector('#classroom-leave-code');
        const leave = modal.querySelector('[data-leave-confirm]');
        if (!code || !leave || !leaveSession) return;
        if (target === code) code.value = code.value.replace(/\D/g, '').slice(0, 4);
        const full = code.value.length === 4;
        // What the challenge last decided, so clearing the code hands the button back to it.
        if (target !== code || !leaveSession.codeHolds) leaveSession.typedOff = leave.disabled;
        leaveSession.codeHolds = full;
        leave.disabled = full ? false : leaveSession.typedOff;
    });
    modal.firstElementChild.addEventListener('submit', (event) => void submit(event, leaveSession));
    await listen('classroom://room-status', ({ payload }) => {
        const room = joined;
        if (!room || payload?.roomId !== room.roomId || payload.joinEpoch !== room.joinEpoch) return;
        if (payload.status === 'released') finishRoom(room, 'excused');
        else if (payload.status === 'ended') finishRoom(room, 'ended');
        else if (payload.status === 'updated') void reloadRoom(room);
    }).catch(() => {});
    joined = await invoke('classroom_load_room').catch(() => null);
    scheduleExpiry();
    renderEdition();
    redrawWarning();
}
export const UPDATE_MANIFEST_URL = 'https://digitalhabits.github.io/dh-blocker/latest-classroom-versions.json';
// Classroom was never released as ReDD Blocker, so the rename notice does not apply.
export const SHOWS_REBRAND_NOTICE = false;
// Classroom blocks through Automation and Accessibility only, never the
// extension: both editions would otherwise compete for the one browser
// connection. Mirrors src-tauri/src/blocking_method.rs.
export const AUTOMATION_ONLY = true;
// No visual week calendar; schedules still work.
export const WEEK_CALENDAR = false;

// What the full-screen cover says when a classroom, not the student's own
// focus space, is why an app is hidden. It speaks about the lesson, like the
// blocked page for websites: which classroom, which apps work, when it ends.
import { appIconUrl } from './classroom-icons.js';

const COPY = {
    en: {
        heading: 'Blocked during class',
        body: (app, room) => `${app} isn't one of the apps that work in ${room}.`,
        apps: 'Apps that work in this classroom',
        ends: (time, n) => `Classroom ends ${time}${n > 0 ? ` · ${n === 1 ? '1 minute' : `${n} minutes`} left` : ''}`,
    },
    da: {
        heading: 'Blokeret i timen',
        body: (app, room) => `${app} er ikke en af de apps, der virker i ${room}.`,
        apps: 'Apps, der virker i klasserummet',
        ends: (time, n) => `Klasserummet slutter ${time}${n > 0 ? ` · ${n === 1 ? '1 minut' : `${n} minutter`} tilbage` : ''}`,
    },
};

let endsTimer = null;

function appPill(name) {
    const pill = document.createElement('span');
    pill.className = 'pill';
    const url = appIconUrl(name);
    if (url) {
        const logo = document.createElement('img');
        logo.className = 'pill-logo';
        logo.src = url;
        logo.alt = '';
        pill.append(logo);
    }
    const text = document.createElement('span');
    text.textContent = name;
    pill.append(text);
    return pill;
}

/** Fill the cover for a classroom. Returns false when no classroom is the reason, leaving the cover to the caller. */
export function renderEditionShield(payload, lang) {
    const endsEl = document.getElementById('ends');
    clearInterval(endsTimer);
    const room = payload.classroom;
    if (!room) {
        endsEl.hidden = true;
        return false;
    }
    const copy = COPY[lang === 'da' ? 'da' : 'en'];
    document.getElementById('emoji').hidden = true;
    document.getElementById('heading').textContent = copy.heading;
    document.getElementById('body').textContent = copy.body(payload.app_name || '', room.name);

    const appsEl = document.getElementById('apps');
    const apps = Array.isArray(payload.allowed_apps) ? payload.allowed_apps : [];
    appsEl.replaceChildren(...apps.map(appPill));
    appsEl.setAttribute('aria-label', copy.apps);
    appsEl.hidden = apps.length === 0;

    const time = new Date(room.ends_at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const showEnds = () => {
        endsEl.textContent = copy.ends(time, Math.ceil((room.ends_at - Date.now()) / 60_000));
    };
    showEnds();
    endsEl.hidden = false;
    endsTimer = setInterval(showEnds, 15_000);
    return true;
}

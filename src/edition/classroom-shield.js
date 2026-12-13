// What the full-screen cover says when a classroom, not the student's own
// focus space, is why an app is hidden. It speaks about the lesson, like the
// blocked page for websites: which classroom, and when it ends.

const COPY = {
    en: {
        heading: 'Blocked during class',
        notAllowed: (app, room) => `${app} isn't one of the apps that work in ${room}.`,
        blocked: (app, room) => `${app} is blocked in ${room}.`,
        ends: (time, n) => `Classroom ends ${time}${n > 0 ? ` · ${n === 1 ? '1 minute' : `${n} minutes`} left` : ''}`,
    },
    da: {
        heading: 'Blokeret i timen',
        notAllowed: (app, room) => `${app} er ikke en af de apps, der virker i ${room}.`,
        blocked: (app, room) => `${app} er blokeret i ${room}.`,
        ends: (time, n) => `Klasserummet slutter ${time}${n > 0 ? ` · ${n === 1 ? '1 minut' : `${n} minutter`} tilbage` : ''}`,
    },
};

let endsTimer = null;

/** Reword the cover for a classroom. Returns false when no classroom is the reason, leaving the cover as it is. */
export function renderEditionShield(payload, lang) {
    const endsEl = document.getElementById('ends');
    clearInterval(endsTimer);
    const room = payload.classroom;
    if (!room) {
        endsEl.hidden = true;
        return false;
    }
    const copy = COPY[lang === 'da' ? 'da' : 'en'];
    const sentence = room.blocks_app ? copy.blocked : copy.notAllowed;
    document.getElementById('heading').textContent = copy.heading;
    document.getElementById('body').textContent = sentence(payload.app_name || '', room.name);
    document.getElementById('pill-wrap').hidden = true;

    const time = new Date(room.ends_at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const showEnds = () => {
        endsEl.textContent = copy.ends(time, Math.ceil((room.ends_at - Date.now()) / 60_000));
    };
    showEnds();
    endsEl.hidden = false;
    endsTimer = setInterval(showEnds, 15_000);
    return true;
}

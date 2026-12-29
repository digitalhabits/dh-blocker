// The week schedule under the focus spaces: folded away unless the user opens
// it. Which of the two they chose is kept on this device.

const OPEN_KEY = 'weekScheduleOpen';

function readOpen() {
    try { return localStorage.getItem(OPEN_KEY) === '1'; } catch { return false; }
}

function saveOpen(open) {
    try { localStorage.setItem(OPEN_KEY, open ? '1' : '0'); } catch { /* Folded again next time. */ }
}

export function setupWeekScheduleToggle() {
    const section = document.querySelector('.week-calendar-section');
    const toggle = document.getElementById('week-schedule-toggle');
    if (!section || !toggle) return;
    const show = (open) => {
        section.classList.toggle('collapsed', !open);
        toggle.setAttribute('aria-expanded', String(open));
    };
    show(readOpen());
    toggle.addEventListener('click', () => {
        const open = section.classList.contains('collapsed');
        show(open);
        saveOpen(open);
        // It opens below the fold when there are many focus spaces.
        if (open) section.scrollIntoView({ block: 'nearest' });
    });
}

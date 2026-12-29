import { afterEach, beforeEach, describe, expect, test } from 'vitest';
import { setupWeekScheduleToggle } from '../../src/week-schedule-toggle.js';

let section;
let toggle;

function openApp() {
    document.body.innerHTML = `<div class="week-calendar-section collapsed">
        <button id="week-schedule-toggle" aria-expanded="false"></button></div>`;
    section = document.querySelector('.week-calendar-section');
    section.scrollIntoView = () => {};
    toggle = document.getElementById('week-schedule-toggle');
    setupWeekScheduleToggle();
}

const isOpen = () => {
    const open = !section.classList.contains('collapsed');
    expect(toggle.getAttribute('aria-expanded')).toBe(String(open));
    return open;
};

beforeEach(() => localStorage.clear());
afterEach(() => { document.body.innerHTML = ''; });

describe('week schedule', () => {
    test('is folded away until opened, and stays as it was left', () => {
        openApp();
        expect(isOpen()).toBe(false);
        toggle.click();
        expect(isOpen()).toBe(true);
        openApp();
        expect(isOpen()).toBe(true);
        toggle.click();
        openApp();
        expect(isOpen()).toBe(false);
    });
});

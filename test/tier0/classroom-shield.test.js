import { beforeEach, expect, it } from 'vitest';
import { renderEditionShield } from '../../src/edition/classroom-shield.js';

beforeEach(() => {
    document.body.innerHTML = '<div id="emoji"></div><h1 id="heading"></h1><p id="body"></p><div id="apps" hidden></div><p id="ends" hidden></p>';
});

it('speaks about the lesson when a classroom hides an app', () => {
    const payload = {
        app_name: 'Google Chrome',
        allowed_apps: ['Messages', 'Lesson Tool'],
        classroom: { name: 'Maths', ends_at: Date.now() + 12 * 60_000 - 5_000 },
    };
    expect(renderEditionShield(payload, 'en')).toBe(true);
    expect(document.getElementById('heading').textContent).toBe('Blocked during class');
    expect(document.getElementById('body').textContent).toBe("Google Chrome isn't one of the apps that work in Maths.");
    const pills = [...document.querySelectorAll('#apps .pill')];
    expect(pills.map((pill) => pill.textContent)).toEqual(['Messages', 'Lesson Tool']);
    // A known app carries its logo; an unknown one is its name alone.
    expect(pills.map((pill) => Boolean(pill.querySelector('img')))).toEqual([true, false]);
    expect(document.getElementById('ends').textContent).toMatch(/^Classroom ends \S.* · 12 minutes left$/);
    expect(document.getElementById('ends').hidden).toBe(false);
});

it('leaves the cover alone when the student\'s own focus space is the reason', () => {
    document.getElementById('ends').hidden = false;
    expect(renderEditionShield({ app_name: 'Slack', allowed_apps: ['Notes'], classroom: null }, 'en')).toBe(false);
    expect(document.getElementById('ends').hidden).toBe(true);
    expect(document.getElementById('heading').textContent).toBe('');
});

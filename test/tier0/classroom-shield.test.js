import { beforeEach, expect, it } from 'vitest';
import { renderEditionShield } from '../../src/edition/classroom-shield.js';

beforeEach(() => {
    document.body.innerHTML = '<h1 id="heading">Blocked</h1><p id="body"></p><div id="pill-wrap"></div><p id="ends" hidden></p>';
});

it('speaks about the lesson when a classroom allows only some apps', () => {
    const payload = {
        app_name: 'Google Chrome',
        classroom: { name: 'Maths', ends_at: Date.now() + 12 * 60_000 - 5_000, blocks_app: false },
    };
    expect(renderEditionShield(payload, 'en')).toBe(true);
    expect(document.getElementById('heading').textContent).toBe('Blocked during class');
    expect(document.getElementById('body').textContent).toBe("Google Chrome isn't one of the apps that work in Maths.");
    expect(document.getElementById('pill-wrap').hidden).toBe(true);
    expect(document.getElementById('ends').textContent).toMatch(/^Classroom ends \S.* · 12 minutes left$/);
    expect(document.getElementById('ends').hidden).toBe(false);
});

it('says the app is blocked when the classroom names it', () => {
    const payload = {
        app_name: 'Messages',
        classroom: { name: 'Maths', ends_at: Date.now() + 60_000, blocks_app: true },
    };
    expect(renderEditionShield(payload, 'en')).toBe(true);
    expect(document.getElementById('body').textContent).toBe('Messages is blocked in Maths.');
});

it('leaves the cover alone when the student\'s own focus space is the reason', () => {
    document.getElementById('ends').hidden = false;
    expect(renderEditionShield({ app_name: 'Slack', classroom: null }, 'en')).toBe(false);
    expect(document.getElementById('ends').hidden).toBe(true);
    expect(document.getElementById('heading').textContent).toBe('Blocked');
});

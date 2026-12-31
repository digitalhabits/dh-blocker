import { expect, test } from 'vitest';
import { formatAllowSummary } from '../../src/list-presentation.js';

test.each([
    [{ websites: 0, apps: 2, appNames: ['Google Chrome', 'Claude'] }, 'All websites · 2 apps'],
    [{ websites: 0, apps: 1, appNames: ['msedge'] }, 'All websites · 1 app'],
    [{ websites: 0, apps: 2, appNames: ['Notes', 'Claude'] }, '2 apps, no browser'],
    [{ websites: 1, apps: 1, appNames: ['Notes'] }, '1 website · 1 app, no browser'],
    [{ websites: 3, apps: 0 }, '3 websites · all apps'],
    [{ websites: 0, apps: 0 }, 'All websites · all apps'],
    // iOS: chosen in Apple's list, which gives us no names.
    [{ websites: 0, apps: 3, appNames: [] }, 'All websites · 3 apps'],
])('an allow-only space with %j reads "%s"', (counts, text) => {
    expect(formatAllowSummary(counts)).toBe(text);
});

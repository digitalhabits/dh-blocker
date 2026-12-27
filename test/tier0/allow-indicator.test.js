import { describe, expect, it } from 'vitest';
import { place, summary } from '../../src/allow-indicator.js';
import { SETTINGS_TRANSLATIONS } from '../../src/i18n.js';

const { en, da } = SETTINGS_TRANSLATIONS;

describe('allow window summary', () => {
    it.each([
        [null, ['Claude'], 'All websites and Claude'],
        [null, ['Claude.exe'], 'All websites and Claude'],
        [null, ['Claude', 'Notes'], 'All websites and 2 apps'],
        [['work.org'], null, 'work.org and all apps'],
        [['a.org', 'b.org'], ['Notes'], '2 websites and Notes'],
        // Every listed entry lost to another focus space's block.
        [[], ['Notes'], 'No websites and Notes'],
        [['work.org'], [], 'work.org and no apps'],
    ])('%j + %j', (websites, apps, text) => {
        expect(summary({ websites, apps }, en)).toBe(text);
    });

    it('reads naturally in Danish', () => {
        expect(summary({ websites: null, apps: ['Claude'] }, da)).toBe('Alle hjemmesider og Claude');
    });
});

describe('allow window placement', () => {
    const work = { position: { x: 0, y: 50 }, size: { width: 2000, height: 950 } }; // y 50–1000
    const closed = { size: { width: 500, height: 80 }, wasUp: false, width: 500, bar: 80, work };

    it('opens below the bar, or above it at the bottom of the screen', () => {
        expect(place({ ...closed, position: { x: 10, y: 100 }, height: 220 })).toEqual({ up: false, x: 10, y: 100 });
        expect(place({ ...closed, position: { x: 10, y: 900 }, height: 220 })).toEqual({ up: true, x: 10, y: 760 });
    });

    it('puts the bar back where it was when closed again', () => {
        expect(place({ ...closed, position: { x: 10, y: 760 }, size: { width: 500, height: 220 }, wasUp: true, height: 80 }))
            .toEqual({ up: false, x: 10, y: 900 });
    });

    it('keeps the right edge when the width changes', () => {
        expect(place({ ...closed, position: { x: 1000, y: 100 }, width: 400, height: 80 }).x).toBe(1100);
    });

    it('opens downwards when neither side has room, and leaves a closed bar alone', () => {
        const short = { position: { x: 0, y: 0 }, size: { width: 2000, height: 200 } };
        expect(place({ ...closed, work: short, position: { x: 10, y: 100 }, height: 220 })).toMatchObject({ up: false, y: 100 });
        expect(place({ ...closed, position: { x: 10, y: 960 }, height: 80 })).toEqual({ up: false, x: 10, y: 960 });
    });
});

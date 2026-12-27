import { describe, expect, it } from 'vitest';
import { summary } from '../../src/allow-indicator.js';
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

import { expect, test } from 'vitest';
import { SETTINGS_TRANSLATIONS as T } from '../../src/i18n.js';

// Only Windows shows the start warning, because an app that will not minimise
// is closed there. The card must say so: people save their work on it.
test.each(Object.keys(T))('%s has every line of the start warning', (lang) => {
    const keys = Object.keys(T.en).filter((key) => /^appBlocking(Warning(Heading|Summary)|Closedown)/.test(key));
    expect(keys).toHaveLength(9);
    expect(keys.filter((key) => !T[lang][key])).toEqual([]);
});

test('the start warning says the app may be closed', () => {
    expect(T.en.appBlockingWarningSummarySingleHtml).toContain('then we’ll minimise it. If that doesn’t work, we’ll close it.');
});

// The screen list for the UI screenshot harness (scripts/ui/shoot.mjs).
//
// One entry per screenshot. Adding a screen should mean adding an object here,
// not editing the driver.
//
// `platform` is required, and it is not cosmetic. detectPlatform() has no Linux
// branch and falls through to `body.windows`, so an unstamped screenshot taken
// in a container or CI silently claims to be a Windows one. It also decides
// whether a screen exists at all: `handset-device` hides whole sections, so
// asking for a week calendar on `iphone` is asking for a screen the
// app never renders. The driver fails such a screen rather than emitting a blank
// PNG.
//
// Omit `clip` to capture the whole app; set it to zoom in on one component.
// Both are worth having: the full shots are the only place layout problems
// *between* sections show up, and the clipped ones are the only place a 9px
// band is big enough to judge.

import { fixtures } from './fixtures.js';

/**
 * @typedef {object} Screen
 * @property {string}   name      output filename stem
 * @property {object}   fixture   appData to boot with
 * @property {string}   platform  'windows' | 'mac' | 'ipad' | 'iphone'
 * @property {string}  [theme]    'light' | 'dark'
 * @property {object}  [viewport] { width, height } — device size, not a crop
 * @property {string}  [clip]     selector to screenshot instead of the whole page
 * @property {Function} [prepare] async (page) => {} run after render, before the shot
 */

// Real device sizes. A phone rendered at desktop width is not a phone
// screenshot — the handset layout rules are width-dependent as well as
// class-dependent.
const IPHONE = { width: 390, height: 844 };

const IPAD = { width: 1024, height: 768 };
const DESKTOP = { width: 1100, height: 900 };

// The week schedule starts folded away.
const openWeekSchedule = (page) => page.click('#week-schedule-toggle');

/** @type {Screen[]} */
export const screens = [
    {
        name: 'pause-main-screen',
        fixture: { ...fixtures.manualRunning, activeBlocks: fixtures.manualRunning.activeBlocks.map(b => ({ ...b, isPaused: true, pauseEndTime: Date.now() + 600000 })) },
        platform: 'windows', viewport: DESKTOP,
    },
    {
        name: 'pause-allow-expiry', platform: 'windows', viewport: DESKTOP,
        fixture: {
            ...fixtures.manualRunning,
            blocklists: [{ ...fixtures.manualRunning.blocklists[0], mode: 'allowlist', name: 'Writing' }],
            activeBlocks: [{ ...fixtures.manualRunning.activeBlocks[0], isAlwaysOn: false, endTime: Date.now() + 1800000 }],
        },
        clip: '#override-modal .modal-content',
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            await page.locator('#unlock-duration-select').selectOption('120');
            await page.locator('#confirm-override-btn').getByText('End session').waitFor();
        },
    },
    {
        name: 'pause-flow-verified', fixture: fixtures.manualRunning, platform: 'windows', viewport: DESKTOP,
        clip: '#override-modal .modal-content',
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            const select = page.locator('#unlock-duration-select');
            if (await select.inputValue() !== '10') throw new Error('Pause must initially select 10 minutes');
            if (await select.locator('option[value="15"]').count()) throw new Error('15 minutes must not be offered');
            const words = await page.locator('#challenge-text').innerText();
            await page.locator('#challenge-input').fill(words);
            await select.selectOption('5');
            if (await page.locator('#challenge-input').inputValue() !== words) throw new Error('Duration erased typing');
            await page.click('#confirm-override-btn');
            await page.waitForSelector('#override-modal.hidden', { state: 'attached' });
            await page.waitForFunction(() => window.__REDDBLOCK_INTERNALS__.appData.settings.lastBreakMinutes === 5);
            // Re-rendering rechecks onboarding against the intentionally incomplete
            // native stub; uncover the same preview surface as openScreen does.
            const uncover = () => {
                document.querySelectorAll('[id$="-onboarding"]').forEach(el => el.classList.add('hidden'));
                document.getElementById('main-content').classList.remove('hidden');
            };
            await page.evaluate(uncover);
            await page.click('.blocklist-resume-btn');
            await page.waitForFunction(() => !window.__REDDBLOCK_INTERNALS__.appData.activeBlocks[0].isPaused);
            await page.evaluate(uncover);
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            if (await select.inputValue() !== '5') throw new Error('Confirmed duration was not remembered');
            await select.selectOption('0');
            if (!await page.locator('#confirm-override-btn').innerText().then(t => t.includes('Turn off'))) throw new Error('Never did not switch the button to Turn off');
            // The duration sits right under the title, before the summary card.
            if (await page.locator('#override-modal .start-confirm-header-room + #unlock-duration-row + .start-confirm-summary-card').count() !== 1) throw new Error('Pause duration is not directly under the title');
            // The progress bar lies on the typing box's bottom edge, and the
            // scrolling text area stops above it, so typed text never runs under it.
            const geometry = await page.evaluate(() => {
                const box = document.querySelector('#override-modal .challenge-input-wrap').getBoundingClientRect();
                const text = document.getElementById('challenge-input').getBoundingClientRect();
                const bar = document.getElementById('challenge-progress-bar').getBoundingClientRect();
                return { barOnEdge: Math.abs(bar.bottom - box.bottom) < 0.5, gap: bar.top - text.bottom };
            });
            if (!geometry.barOnEdge) throw new Error('Challenge progress is not on the typing box edge');
            if (geometry.gap < 2) throw new Error(`Typed text can run under the progress bar (gap ${geometry.gap}px)`);
            const nextWords = await page.locator('#challenge-text').innerText();
            await page.locator('#challenge-input').fill(nextWords);
            await page.click('#confirm-override-btn');
            await page.waitForSelector('#override-modal.hidden', { state: 'attached' });
            const result = await page.evaluate(() => {
                const data = window.__REDDBLOCK_INTERNALS__.appData;
                return { remembered: data.settings.lastBreakMinutes, blocks: data.activeBlocks.length };
            });
            if (result.remembered !== 5 || result.blocks !== 0) throw new Error('Never changed the preference or failed to turn off');
            // Restore a running fixture to preview the next pause's remembered selection.
            await page.evaluate(() => {
                const i = window.__REDDBLOCK_INTERNALS__;
                i.appData.activeBlocks.push({ id: 'b-next', blocklistId: 'bl-manual', startTime: Date.now() - 1000, endTime: 253402300799999, isAlwaysOn: true });
                i.render();
            });
            await page.evaluate(uncover);
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            if (await select.inputValue() !== '5') throw new Error('Never replaced the remembered timed choice');
        },
    },
    {
        name: 'pause-dialog-iphone', fixture: fixtures.manualRunning, platform: 'iphone', viewport: IPHONE,
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            await assertCompactPhonePause(page);
        },
    },
    {
        name: 'pause-dialog-iphone-small-never', fixture: fixtures.manualRunning, platform: 'iphone', viewport: { width: 320, height: 568 },
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            await page.locator('#unlock-duration-select').selectOption('0');
            await assertCompactPhonePause(page);
        },
    },
    {
        name: 'pause-editor-active', fixture: fixtures.manualRunning, platform: 'windows', viewport: DESKTOP,
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-title-text');
            await page.click('#editor-section-stop-header');
            const slider = page.locator('#override-count');
            if (await slider.isDisabled()) throw new Error('Active word count must remain editable');
            if (await page.locator('#focus-space-editor #unlock-duration-select').count()) throw new Error('Duration still in editor');
            await slider.fill('100');
            await slider.dispatchEvent('input');
            await page.click('#editor-save-btn');
            await page.waitForFunction(() => window.__REDDBLOCK_INTERNALS__.appData.blocklists[0].overrideDifficulty.count === 100);
            if (await slider.getAttribute('min') !== '100') throw new Error('Saved word count did not become the new minimum');
        },
    },
    // ---- What to block or allow ---------------------------------------------
    ...[
        { name: 'editor-what-block', space: { websites: ['facebook.com', 'reddit.com'], apps: ['Slack'] } },
        { name: 'editor-what-allow', space: { mode: 'allowlist', websites: ['wikipedia.org'], apps: ['Google Chrome', 'Notes'] } },
        // Nothing listed means everything is allowed.
        { name: 'editor-what-allow-all-websites', space: { mode: 'allowlist', websites: [], apps: ['Google Chrome', 'Notes'] } },
        { name: 'editor-what-allow-danish', space: { mode: 'allowlist', websites: ['wikipedia.org'], apps: ['Google Chrome', 'Notes'] }, settings: { language: 'da' } },
        { name: 'editor-what-allow-dark', theme: 'dark', space: { mode: 'allowlist', websites: [], apps: ['Google Chrome', 'Notes'] } },
        // Apps come first, and each part keeps its own line below it.
        { name: 'editor-what-allow-iphone', platform: 'iphone', viewport: IPHONE, space: { mode: 'allowlist', websites: ['wikipedia.org', 'dr.dk'], apps: [] } },
        { name: 'editor-what-allow-ipad', platform: 'ipad', viewport: { width: 820, height: 1180 }, space: { mode: 'allowlist', websites: ['wikipedia.org'], apps: [] } },
        // The plus replaces Lists as soon as something is typed.
        { name: 'editor-what-typing', space: { websites: ['reddit.com'], apps: [] }, then: (page) => page.fill('#modal-website-input', 'facebook.com') },
        { name: 'editor-what-lists', space: { websites: ['reddit.com'], apps: [] }, clip: null, then: (page) => page.click('#modal-import-websites-btn') },
    ].map(({ space, settings = {}, then, ...screen }) => ({
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#editor-section-what',
        ...screen,
        fixture: {
            ...fixtures.singleSchedule,
            schedules: [],
            settings: { ...fixtures.singleSchedule.settings, ...settings },
            blocklists: [{ ...fixtures.singleSchedule.blocklists[0], color: '#EBDCB6', ...space }],
        },
        prepare: async (page) => {
            if (screen.platform) await page.click('.blocklist-card .blocklist-title-text');
            await page.click('#editor-section-what-header');
            await then?.(page);
            await page.waitForTimeout(400);
        },
    })),
    // The sheet's title row: back, title and actions share a middle line. With a
    // long title on a phone, that is the middle of its first line.
    ...[
        { name: 'editor-title-iphone', platform: 'iphone', viewport: IPHONE, title: 'Only reading' },
        { name: 'editor-title-iphone-long', platform: 'iphone', viewport: IPHONE, title: 'Reading and writing in the morning' },
        { name: 'editor-title-ipad-narrow', platform: 'ipad', viewport: { width: 600, height: 900 }, title: 'Only reading' },
    ].map(({ title, ...screen }) => ({
        ...screen,
        fixture: { ...fixtures.singleSchedule, blocklists: [{ ...fixtures.singleSchedule.blocklists[0], name: title }] },
        prepare: async (page) => {
            await page.click('.blocklist-card .blocklist-title-text');
            await page.waitForTimeout(500);
            const middles = await page.evaluate(() => {
                const header = document.querySelector('#enter-scheduler-modal .mobile-modal-header');
                const middle = (box) => Math.round((box.top + box.height / 2) * 10) / 10;
                const titleEl = [...header.querySelectorAll('h2, h3, .mobile-modal-header-title, .mobile-modal-title-source')].find((el) => el.getClientRects().length);
                const line = parseFloat(getComputedStyle(titleEl).lineHeight);
                const top = titleEl.getBoundingClientRect().top + parseFloat(getComputedStyle(titleEl).paddingTop);
                return {
                    back: middle(header.querySelector('.mobile-modal-back-btn svg').getBoundingClientRect()),
                    title: Math.round((top + line / 2) * 10) / 10,
                    ...Object.fromEntries([...header.querySelectorAll('.editor-panel-actions svg')].map((el, n) => [`action${n + 1}`, middle(el.getBoundingClientRect())])),
                };
            });
            const values = Object.values(middles);
            if (Math.max(...values) - Math.min(...values) > 1) throw new Error(`Title row is not aligned: ${JSON.stringify(middles)}`);
        },
    })),
    // The last setting. Its explanation must fit above the end of the page.
    ...[['mac', DESKTOP], ['iphone', IPHONE]].map(([platform, viewport]) => ({
        name: `settings-bottom-${platform}`,
        fixture: fixtures.crowdedWeek,
        platform,
        viewport,
        prepare: async (page) => {
            await page.evaluate(() => document.getElementById('settings-btn').click());
            await page.locator('#settings-usage-ping-row').scrollIntoViewIfNeeded();
            await page.click('#settings-usage-ping-info-btn');
            await page.waitForTimeout(300);
        },
    })),
    {
        name: 'settings-start-warnings',
        fixture: fixtures.crowdedWeek,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '.settings-panel:has(#settings-start-warnings-row)',
        prepare: async (page) => {
            await page.click('#settings-btn');
            await page.waitForSelector('#settings-start-warnings-row', { state: 'attached' });
            await page.locator('#settings-start-warnings-row').scrollIntoViewIfNeeded();
        },
    },
    {
        name: 'settings-windows-blocking-methods',
        fixture: fixtures.crowdedWeek,
        platform: 'windows',
        viewport: DESKTOP,
        clip: '#settings-blocking-method-section',
        prepare: async (page) => {
            await page.click('#settings-btn');
            await page.waitForSelector('#settings-modal:not(.hidden)');
            await page.evaluate(async () => {
                const { state } = await import('/state.js');
                const ui = await import('/enforcement.js');
                state.isWindowsDesktop = true;
                state.isMacOSDesktop = false;
                state.appData.settings.blockingMethods = {};
                ui.syncBlockingMethodRowVisibility(Object.fromEntries(['chrome', 'edge', 'brave', 'firefox'].map(key => [key, { installed: true }])));
                ui.syncBlockingMethodSelects();
                ui.syncBlockingMethodLabelIcons();
            });
            if (await page.getAttribute('#settings-enforcement-section-toggle', 'aria-expanded') !== 'true') {
                await page.click('#settings-enforcement-section-toggle');
            }
            await page.click('#settings-blocking-method-toggle');
            await page.locator('#settings-blocking-method-section').scrollIntoViewIfNeeded();
            const dimensions = await page.locator('#settings-blocking-method-section').evaluate(el => {
                const rect = el.getBoundingClientRect();
                return { width: rect.width, height: rect.height };
            });
            if (dimensions.width < 300 || dimensions.height < 150) throw new Error('Blocking method settings are not visible');
            for (const key of ['chrome', 'edge', 'brave', 'firefox']) {
                if (!await page.locator(`#blocking-method-${key}`).isVisible()) throw new Error(`Missing ${key} selector`);
            }
            if (await page.locator('#blocking-method-safari').isVisible()) throw new Error('Safari must be hidden on Windows');
        },
    },
    // ---- Whole app, per platform -------------------------------------------
    // The mobile ones are the home screen as a phone actually gets it: no week
    // calendar (hidden by `handset-device`), no title bar, no window controls.
    {
        name: 'home-windows',
        fixture: fixtures.crowdedWeek,
        platform: 'windows',
        viewport: DESKTOP,
    },
    {
        name: 'home-mac',
        fixture: fixtures.crowdedWeek,
        platform: 'mac',
        viewport: DESKTOP,
    },
    {
        name: 'home-mac-week-open',
        fixture: fixtures.crowdedWeek,
        platform: 'mac',
        viewport: DESKTOP,
        prepare: openWeekSchedule,
    },
    {
        name: 'home-ipad',
        fixture: fixtures.crowdedWeek,
        platform: 'ipad',
        viewport: IPAD,
    },
    {
        name: 'home-iphone',
        fixture: fixtures.crowdedWeek,
        platform: 'iphone',
        viewport: IPHONE,
    },

    {
        name: 'home-windows-dark',
        fixture: fixtures.crowdedWeek,
        platform: 'windows',
        theme: 'dark',
        viewport: DESKTOP,
    },

    // "Pause before opening" on macOS and Windows: empty, filled in, and as a page of its own.
    ...[
        { name: 'pause-settings-empty', platform: 'mac', viewport: DESKTOP },
        { name: 'pause-settings', platform: 'mac', viewport: DESKTOP, filled: true },
        { name: 'pause-settings-dark', platform: 'windows', viewport: DESKTOP, theme: 'dark', filled: true },
        { name: 'pause-settings-unsaved', platform: 'mac', viewport: { width: 740, height: 760 }, filled: true, unsaved: true },
        { name: 'pause-settings-lists', platform: 'mac', viewport: DESKTOP, lists: true },
        { name: 'pause-settings-narrow', platform: 'mac', viewport: { width: 480, height: 780 }, filled: true },
        { name: 'pause-settings-danish', platform: 'mac', viewport: DESKTOP, filled: true, settings: { language: 'da' } },
    ].map(({ filled, settings, lists, unsaved, ...screen }) => ({
        ...screen,
        fixture: {
            ...fixtures.cardStates,
            blocklists: fixtures.cardStates.blocklists.slice(0, 2),
            settings: {
                ...fixtures.cardStates.settings, ...settings,
                ...(filled && { openingPause: { websites: ['instagram.com', 'reddit.com'], apps: ['WhatsApp'], seconds: 10, message: '', pauseAgainMinutes: 10 } }),
            },
        },
        prepare: async (page) => {
            await page.click('#opening-pause-row');
            if (unsaved) await page.fill('#opening-pause-message', 'Is this what I came for?');
            if (lists) await page.click('#opening-pause-lists');
            await page.waitForTimeout(400);
        },
    })),
    // Many focus spaces must not push "Pause before opening" out of the window.
    ...[
        { name: 'home-many-mac', platform: 'mac', viewport: DESKTOP },
        { name: 'home-many-mac-editing', platform: 'mac', viewport: DESKTOP, edit: true },
        { name: 'home-many-iphone', platform: 'iphone', viewport: IPHONE },
        { name: 'home-many-iphone-dark', platform: 'iphone', viewport: IPHONE, theme: 'dark' },
        { name: 'home-many-ipad', platform: 'ipad', viewport: IPAD },
        { name: 'home-many-ipad-portrait', platform: 'ipad', viewport: { width: 820, height: 1180 }, edit: true },
    ].map(({ edit, ...screen }) => ({
        ...screen,
        fixture: {
            ...fixtures.cardStates,
            blocklists: [...fixtures.cardStates.blocklists, ...Array.from({ length: 10 }, (_, n) => (
                { ...fixtures.cardStates.blocklists.at(-1), id: `many-${n}`, name: `Focus space ${n + 1}` }))],
        },
        prepare: async (page) => {
            await page.evaluate(() => {
                document.getElementById('opening-pause-row').classList.remove('hidden');
                document.getElementById('opening-pause-title').textContent = 'Pause before opening';
                document.getElementById('opening-pause-detail').textContent = '3 apps · 10 seconds';
            });
            if (edit) await page.locator('.blocklist-card .blocklist-title-text').first().click();
            await page.waitForTimeout(400);
            const row = await page.locator('#opening-pause-row').boundingBox();
            if (row.y + row.height > screen.viewport.height) throw new Error(`The pause row is out of sight: ${JSON.stringify(row)}`);
        },
    })),

    // ---- The week calendar on its own --------------------------------------
    {
        name: 'week-crowded',
        fixture: fixtures.crowdedWeek,
        platform: 'windows',
        viewport: DESKTOP,
        clip: '.week-calendar-section',
        prepare: openWeekSchedule,
    },
    {
        name: 'week-crowded-dark',
        fixture: fixtures.crowdedWeek,
        platform: 'windows',
        theme: 'dark',
        viewport: DESKTOP,
        clip: '.week-calendar-section',
        prepare: openWeekSchedule,
    },
    {
        // iPad is the *only* touch platform that shows this view, so it is the
        // one screen where the label-free bands' hover-only tooltip fallback is
        // genuinely unavailable to the user.
        name: 'week-crowded-ipad',
        fixture: fixtures.crowdedWeek,
        platform: 'ipad',
        viewport: IPAD,
        clip: '.week-calendar-section',
        prepare: openWeekSchedule,
    },
    {
        name: 'week-single',
        fixture: fixtures.singleSchedule,
        platform: 'windows',
        viewport: DESKTOP,
        clip: '.week-calendar-section',
        prepare: openWeekSchedule,
    },

    // ---- Home with nothing selected: the scheduler column is simply empty ----
    {
        name: 'home-idle-desktop',
        fixture: fixtures.cardStates,
        platform: 'mac',
        viewport: DESKTOP,
    },

    // ---- A fresh install: no default focus space ----------------------------
    {
        name: 'home-empty-desktop',
        fixture: fixtures.emptyInstall,
        platform: 'mac',
        viewport: DESKTOP,
    },
    {
        name: 'home-empty-iphone',
        fixture: fixtures.emptyInstall,
        platform: 'iphone',
        viewport: IPHONE,
    },

    // ---- Focus-space cards: switch on / off / paused --------------------------
    {
        name: 'cards-desktop',
        fixture: fixtures.cardStates,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#blocklists-container',
    },
    {
        // "Show what it blocks on the card" on: a lone item and a short list show
        // names, a long list shows counts; both lists expand.
        name: 'cards-names-shown',
        fixture: fixtures.cardNamesShown,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#blocklists-container',
    },
    {
        // …and off: counts only, with no dashed underline — nothing expands.
        name: 'cards-names-hidden',
        fixture: fixtures.cardNamesHidden,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#blocklists-container',
    },
    {
        // Full schedule when it fits ("09:00 – 12:00, 18:00 – 22:00"), "+N" when not.
        name: 'cards-schedule-ranges',
        fixture: fixtures.multiRangeSchedules,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#blocklists-container',
    },
    {
        name: 'cards-schedule-ranges-one-column',
        fixture: fixtures.multiRangeSchedules,
        platform: 'mac',
        viewport: { width: 700, height: 900 },
        clip: '#blocklists-container',
    },
    {
        name: 'cards-iphone',
        fixture: fixtures.cardStates,
        platform: 'iphone',
        viewport: IPHONE,
    },

    // ---- First run: the EULA screen, with "How we count" open --------------
    ...[
        { name: 'eula-mac', platform: 'mac', viewport: DESKTOP },
        { name: 'eula-mac-dark', platform: 'mac', viewport: DESKTOP, theme: 'dark' },
        { name: 'eula-iphone', platform: 'iphone', viewport: IPHONE },
    ].map((screen) => ({
        ...screen,
        fixture: fixtures.crowdedWeek,
        prepare: async (page) => {
            await page.evaluate(() => {
                document.getElementById('main-content')?.classList.add('hidden');
                document.getElementById('eula-onboarding')?.classList.remove('hidden');
                const details = document.getElementById('eula-how-we-count');
                if (details) details.open = true;
            });
        },
    })),

    // ---- Turning a space on: what will be blocked, the way out, the unlock ----
    {
        name: 'start-confirm-modal',
        fixture: fixtures.cardStates,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#start-block-confirm-modal .modal-content',
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-sched-off"] .blocklist-switch');
            await page.waitForSelector('#start-block-confirm-modal:not(.hidden)');
        },
    },
    {
        name: 'editor-edit-dirty',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.fill('#blocklist-name', 'Deep Work (renamed)');
            await page.dispatchEvent('#blocklist-name', 'input');
        },
    },
    {
        // The editor's own "Discard changes?" dialog (it used to be the OS one).
        name: 'editor-discard-dialog',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#editor-discard-modal .modal-content',
        prepare: async (page) => {
            await page.evaluate(() => { void window.__REDDBLOCK_INTERNALS__.showEditorDiscardConfirmModal(); });
            await page.waitForSelector('#editor-discard-modal:not(.hidden)');
        },
    },
    {
        name: 'editor-discard-dialog-dark',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        theme: 'dark',
        viewport: DESKTOP,
        clip: '#editor-discard-modal .modal-content',
        prepare: async (page) => {
            await page.evaluate(() => { void window.__REDDBLOCK_INTERNALS__.showEditorDiscardConfirmModal(); });
            await page.waitForSelector('#editor-discard-modal:not(.hidden)');
        },
    },

    // ---- Stopping a space: the challenge modal + unlock outcome line -------
    {
        name: 'stop-modal-manual',
        fixture: fixtures.manualRunning,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#override-modal .modal-content',
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            await page.waitForSelector('#override-modal:not(.hidden)');
        },
    },
    {
        // Whole window, not just the dialog: the point is how far the page
        // behind the stop challenge is dimmed.
        name: 'stop-modal-scrim',
        fixture: fixtures.manualRunning,
        platform: 'mac',
        viewport: DESKTOP,
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            await page.waitForSelector('#override-modal:not(.hidden)');
        },
    },
    {
        name: 'stop-modal-scrim-dark',
        fixture: fixtures.manualRunning,
        platform: 'mac',
        theme: 'dark',
        viewport: DESKTOP,
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            await page.waitForSelector('#override-modal:not(.hidden)');
        },
    },
    {
        // Phones type one word at a time: "N words remaining" heading, no passage.
        name: 'stop-modal-iphone',
        fixture: fixtures.manualRunning,
        platform: 'iphone',
        viewport: IPHONE,
        clip: '#override-modal .modal-content',
        prepare: async (page) => {
            await page.evaluate(() => { window.__REDDBLOCK_INTERNALS__.isIOS = true; });
            await page.click('.blocklist-card[data-id="bl-manual"] .blocklist-switch');
            await page.waitForSelector('#override-modal .challenge-word-mode');
        },
    },
    {
        name: 'stop-modal-flexible',
        fixture: fixtures.flexibleBetweenBlocks,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#override-modal .modal-content',
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-flex"] .blocklist-switch');
            await page.waitForSelector('#override-modal.override-frictionless:not(.hidden)');
        },
    },

    // ---- The focus-space editor -------------------------------------------
    // One form for create (modal) and edit (panel; sheet on phones). The sole
    // space in the fixture is auto-selected, so the panel shows its editor.
    {
        name: 'editor-edit-weekly',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-when-header');
        },
    },
    {
        // An allow-only space on desktop has no schedule, so this section is text.
        name: 'editor-allow-when',
        fixture: {
            ...fixtures.singleSchedule,
            schedules: [],
            blocklists: [{ ...fixtures.singleSchedule.blocklists[0], mode: 'allowlist' }],
        },
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-when-header');
        },
    },
    {
        // The expanded time row: start / end and the day circles (M T W T F S S).
        // weeklyOffPeak: one Weekly segment, not enforcing now, so the editor
        // renders it expanded and unlocked (a live schedule disables the row).
        name: 'editor-weekly-days',
        fixture: fixtures.weeklyOffPeak,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#editor-section-when',
        prepare: async (page) => {
            await page.click('#editor-section-when-header');
        },
    },
    {
        // Two ranges: each a compact card (HH:MM – HH:MM, ×, day circles),
        // then the "Add times" link — the Mail account-hours layout.
        name: 'editor-weekly-two-ranges',
        fixture: fixtures.weeklyOffPeak,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#editor-section-when',
        prepare: async (page) => {
            await page.click('#editor-section-when-header');
            await page.click('#add-segment-btn');
        },
    },
    {
        // Narrowest common phone: times, All day and × on one line, days on one line.
        name: 'editor-weekly-two-ranges-iphone',
        fixture: fixtures.weeklyOffPeak,
        platform: 'iphone',
        viewport: IPHONE,
        prepare: async (page) => {
            await page.click('.blocklist-card');
            await page.click('#editor-section-when-header');
            await page.click('#add-segment-btn');
        },
    },
    {
        // Clicking a time opens the hour and minute lists side by side.
        name: 'editor-time-list-open',
        fixture: fixtures.weeklyOffPeak,
        platform: 'mac',
        viewport: DESKTOP,
        prepare: async (page) => {
            await page.click('#editor-section-when-header');
            await page.click('.segment-time-field[data-edge="start"]');
            await page.waitForSelector('.schedule-time-popover');
        },
    },
    {
        // "All day" on the first range: times greyed out, switch on.
        name: 'editor-weekly-all-day',
        fixture: fixtures.weeklyOffPeak,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#editor-section-when',
        prepare: async (page) => {
            await page.click('#editor-section-when-header');
            await page.click('#add-segment-btn');
            await page.click('.schedule-segment .segment-all-day');
        },
    },
    {
        // Daily: one range, no day circles, no ×, no Add times.
        name: 'editor-daily-range',
        fixture: fixtures.weeklyOffPeak,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#editor-section-when',
        prepare: async (page) => {
            await page.click('#editor-section-when-header');
            await page.click('#when-kind-daily');
        },
    },
    {
        name: 'editor-weekly-days-iphone',
        fixture: fixtures.weeklyOffPeak,
        platform: 'iphone',
        viewport: IPHONE,
        prepare: async (page) => {
            await page.click('.blocklist-card');
            await page.click('#editor-section-when-header');
        },
    },
    {
        // A ≤718px desktop window opens the editor as a full-window sheet:
        // Duplicate / Delete belong in its title bar, not a row of their own.
        name: 'editor-edit-sheet-narrow',
        fixture: fixtures.weeklyOffPeak,
        platform: 'mac',
        viewport: { width: 520, height: 760 },
        prepare: async (page) => {
            await page.click('.blocklist-card');
        },
    },
    {
        name: 'editor-edit-sheet-iphone',
        fixture: fixtures.weeklyOffPeak,
        platform: 'iphone',
        viewport: IPHONE,
        prepare: async (page) => {
            await page.click('.blocklist-card');
        },
    },
    {
        // Custom Text: the field sits directly under Method, inside the panel.
        name: 'editor-stop-early-custom',
        fixture: fixtures.weeklyOffPeak,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#editor-section-stop',
        prepare: async (page) => {
            await page.click('#editor-section-stop-header');
            await page.selectOption('#override-type', 'custom');
            await page.dispatchEvent('#override-type', 'change');
        },
    },
    {
        name: 'editor-edit-stop-early',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-stop-header');
        },
    },
    {
        name: 'editor-create',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#blocklist-modal .modal-content',
        prepare: async (page) => {
            // A fresh space opens on What to block; type a website and pick nothing else.
            await page.click('#add-blocklist-btn');
            await page.fill('#modal-website-input', 'reddit.com');
            await page.keyboard.press('Enter');
        },
    },
    {
        name: 'editor-edit-weekly-dark',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        theme: 'dark',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-when-header');
        },
    },
    {
        name: 'editor-edit-what',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-what-header');
        },
    },
    {
        // App-styled dropdown menu (not the OS one), opened in the create form.
        // The create form, not the edit panel: singleSchedule's space is running
        // on weekday mornings, and a running space locks To stop early.
        name: 'dropdown-unlock-open',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        prepare: async (page) => {
            await page.click('#add-blocklist-btn');
            await page.click('#editor-section-stop-header');
            await page.click('#unlock-duration-select-trigger');
            await page.waitForSelector('#unlock-duration-select-menu:not(.hidden)');
        },
    },
    {
        name: 'dropdown-unlock-open-dark',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        theme: 'dark',
        viewport: DESKTOP,
        prepare: async (page) => {
            await page.click('#add-blocklist-btn');
            await page.click('#editor-section-stop-header');
            await page.click('#unlock-duration-select-trigger');
            await page.waitForSelector('#unlock-duration-select-menu:not(.hidden)');
        },
    },
    {
        name: 'dropdown-settings-theme-open',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#settings-modal .modal-content',
        prepare: async (page) => {
            await page.click('#settings-btn');
            await page.waitForSelector('#settings-modal:not(.hidden)');
            await page.click('#theme-select-trigger');
            await page.waitForSelector('#theme-select-menu:not(.hidden)');
        },
    },
    {
        // Settings → Enforcement: the "Maximum words to stop early" slider.
        name: 'settings-max-words',
        fixture: fixtures.highWordMaximum,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#settings-enforcement-panel',
        prepare: async (page) => {
            await page.click('#settings-btn');
            await page.waitForSelector('#settings-modal:not(.hidden)');
            if (await page.getAttribute('#settings-enforcement-section-toggle', 'aria-expanded') !== 'true') {
                await page.click('#settings-enforcement-section-toggle');
            }
            await page.locator('#settings-max-words-row').scrollIntoViewIfNeeded();
        },
    },
    {
        // Settings → Blocking mechanism, with Firefox on the Accessibility
        // method. Firefox's options differ from every other browser's
        // (extension / accessibility, never automation), and the grant row
        // below it only exists in this state.
        name: 'settings-blocking-method-firefox-accessibility',
        fixture: fixtures.firefoxAccessibility,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#settings-blocking-method-section',
        prepare: async (page) => {
            await page.click('#settings-btn');
            await page.waitForSelector('#settings-modal:not(.hidden)');
            if (await page.getAttribute('#settings-enforcement-section-toggle', 'aria-expanded') !== 'true') {
                await page.click('#settings-enforcement-section-toggle');
            }
            if (await page.getAttribute('#settings-blocking-method-toggle', 'aria-expanded') !== 'true') {
                await page.click('#settings-blocking-method-toggle');
            }
            await page.waitForSelector('#settings-firefox-ax-row:not(.hidden)');
            await page.locator('#settings-blocking-method-section').scrollIntoViewIfNeeded();
        },
    },
    {
        // Browser setup with Firefox on Accessibility and the grant missing:
        // the Firefox row asks for Accessibility, never for the extension.
        name: 'setup-firefox-accessibility',
        fixture: fixtures.firefoxAccessibility,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#migration-onboarding',
        prepare: async (page) => {
            // Settings → Help → Setup: the banner's own entry point only
            // shows once a background compliance poll has run.
            await page.click('#settings-btn');
            await page.waitForSelector('#settings-modal:not(.hidden)');
            await page.locator('#settings-setup-btn').click();
            await page.waitForSelector('#migration-onboarding:not(.hidden) #migration-browser-buttons .migration-browser-row');
        },
    },
    {
        // The setting was lowered to 50 after this space was set to 800 words:
        // the slider stretches to 800 rather than cutting the challenge.
        name: 'editor-stop-early-above-maximum',
        fixture: fixtures.loweredWordMaximum,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-stop-header');
        },
    },
    {
        name: 'editor-edit-advanced',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-advanced-header');
        },
    },
    {
        // "Editing" dropdown open on a block space: stricter means adding.
        name: 'editor-editing-options-block',
        fixture: fixtures.blockScheduleOff,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-advanced-header');
            await page.click('#schedule-strictness-dropdown-btn');
            await page.waitForSelector('#schedule-strictness-dropdown-menu:not(.hidden)');
        },
    },
    {
        // A legacy allow schedule opens as a manual space after migration.
        name: 'editor-allow-manual',
        fixture: fixtures.allowScheduleOff,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-when-header');
            await page.waitForSelector('#when-manual-hint:visible');
        },
    },
    {
        // Dark mode: the tick and + must read against their pale swatches.
        name: 'editor-advanced-dark',
        fixture: fixtures.weeklyOffPeak,
        platform: 'mac',
        theme: 'dark',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-advanced-header');
        },
    },
    {
        // A long Start alert name must truncate, keeping the pencil in the panel.
        name: 'editor-advanced-long-alert',
        fixture: fixtures.longStartAlertName,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            await page.click('#editor-section-advanced-header');
        },
    },
    {
        name: 'editor-create-daily',
        fixture: fixtures.singleSchedule,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#blocklist-modal .modal-content',
        prepare: async (page) => {
            await page.click('#add-blocklist-btn');
            await page.click('#editor-section-when-header');
            await page.click('#when-kind-daily');
            await page.click('#until-date');
        },
    },
    {
        name: 'editor-edit-manual',
        fixture: fixtures.manualRunning,
        platform: 'mac',
        viewport: DESKTOP,
        clip: '#time-picker-container',
        prepare: async (page) => {
            // Locked space with websites and an app: chips render as locked.
            await page.click('#editor-section-what-header');
        },
    },
    {
        // Desktop single-column (≤718px): the editor opens as a sheet, and its
        // title row should match the two-column panel's, back chevron in front.
        name: 'editor-edit-narrow-desktop',
        fixture: fixtures.cardStates,
        platform: 'mac',
        viewport: { width: 600, height: 900 },
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-on"]', { position: { x: 30, y: 20 } });
            await page.waitForSelector('body.enter-scheduler-modal-open');
        },
    },
    // The line below the list shows the path of the app pointed at; a long one wraps.
    ...[null, 'Notes', 'ms-teams'].map((pointAt, i) => ({
        name: ['app-picker', 'app-picker-path', 'app-picker-path-long'][i],
        fixture: fixtures.cardStates,
        platform: 'mac',
        prepare: async (page) => {
            await page.evaluate(async () => {
                const { tauriAPI } = await import('/tauri-api.js');
                const { state } = await import('/state.js');
                state.installedAppsCache = null;
                tauriAPI.listInstalledApps = async () => [
                    { display_name: 'Notes', process_name: 'Notes', path: '/System/Applications/Notes.app' },
                    { display_name: 'Teams', process_name: 'ms-teams', path: 'C:\\Program Files\\WindowsApps\\MSTeams_24000.1.100.0_x64__8wekyb3d8bbwe\\ms-teams.exe' },
                    { display_name: 'Voice Memos', process_name: 'VoiceMemos', path: '/System/Applications/VoiceMemos.app' },
                ];
            });
            await page.click('.blocklist-card[data-id="bl-on"]', { position: { x: 30, y: 20 } });
            await page.click('#editor-section-what-header');
            await page.click('#modal-browse-apps-btn');
            await page.waitForSelector('.app-picker-item');
            if (pointAt) await page.hover(`#app-picker-list label:has([data-process="${pointAt}"])`);
        },
        clip: '#app-picker-modal .modal-content',
    })),
    {
        // Desktop only: a name the installed-apps scan missed can be typed in.
        name: 'app-picker-typed-name',
        fixture: fixtures.cardStates,
        platform: 'mac',
        prepare: async (page) => {
            await page.click('.blocklist-card[data-id="bl-on"]', { position: { x: 30, y: 20 } });
            await page.click('#editor-section-what-header');
            await page.click('#modal-browse-apps-btn');
            await page.waitForSelector('#app-picker-modal:not(.hidden)');
            await page.fill('#app-picker-search', 'Photoshop');
            await page.waitForSelector('.app-picker-add-typed');
        },
        clip: '#app-picker-modal .modal-content',
    },
    {
        name: 'editor-edit-iphone',
        fixture: fixtures.singleSchedule,
        platform: 'iphone',
        viewport: IPHONE,
        prepare: async (page) => {
            await page.click('.blocklist-card');
            await page.click('#editor-section-when-header');
        },
    },
];

async function assertCompactPhonePause(page) {
    const labelFits = await page.locator('#unlock-duration-label').evaluate(el =>
        el.getBoundingClientRect().height <= parseFloat(getComputedStyle(el).lineHeight) * 2 + 1);
    if (!labelFits) throw new Error('Pause duration label wraps into more than two lines');
    for (const selector of ['.start-confirm-summary-card', '.challenge-word-instruction', '.challenge-progress']) {
        if (await page.locator(`#override-modal ${selector}`).isVisible()) throw new Error(`Redundant phone pause content: ${selector}`);
    }
    for (const selector of ['#unlock-duration-select', '#challenge-word-progress', '#challenge-current-word', '#challenge-word-input', '#confirm-override-btn']) {
        const box = await page.locator(selector).boundingBox();
        const viewport = page.viewportSize();
        if (!box || box.x < 0 || box.x + box.width > viewport.width + 1 || box.y + box.height > viewport.height + 1) {
            throw new Error(`Phone pause control does not fit: ${selector}`);
        }
    }
}

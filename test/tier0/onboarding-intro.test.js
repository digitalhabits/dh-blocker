import { readFileSync } from 'node:fs';
import { beforeEach, describe, expect, test, vi } from 'vitest';

// Agreement → "What Blocker can do" → permissions. The intro must wait for the
// agreement, come before anything asks for access, and never return for someone
// who has seen it.

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }));
vi.mock('@tauri-apps/api/window', () => ({
    getCurrentWindow: () => ({ onFocusChanged: async () => () => {} }),
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: vi.fn() }));

const html = readFileSync('src/index.html', 'utf8').replace(/<script[\s\S]*?<\/script>/g, '');
const visible = (id) => !document.getElementById(id).classList.contains('hidden');
const next = () => document.getElementById('welcome-onboarding-continue-btn').click();
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const load = async (settings = {}, { pause = false } = {}) => {
    document.documentElement.innerHTML = html;
    if (pause) document.body.insertAdjacentHTML('beforeend', '<button id="opening-pause-row"></button>');
    const { state } = await import('../../src/state.js');
    state.isMacOSDesktop = true;
    state.appData = { blocklists: [], activeBlocks: [], schedules: [], settings };
    return { state, onboarding: await import('../../src/onboarding.js'), intro: await import('../../src/onboarding-intro.js') };
};

describe('the intro after the agreement', () => {
    beforeEach(() => vi.resetModules());

    test('shows once, and is remembered only when people continue', async () => {
        const { state, onboarding } = await load();
        const done = onboarding.presentIntroOnce();
        await settle();
        expect(visible('welcome-onboarding')).toBe(true);
        expect(state.appData.settings.welcomeOnboardingShown).toBeUndefined();
        next();
        await done;
        expect(state.appData.settings.welcomeOnboardingShown).toBe(true);
    });

    test('never shows for someone who has seen it', async () => {
        const { onboarding } = await load({ welcomeOnboardingShown: true });
        await onboarding.presentIntroOnce();
        expect(visible('welcome-onboarding')).toBe(false);
    });

    test('comes after the agreement is saved and before setup starts', async () => {
        const { state } = await load({ onboardingComplete: true });
        const { acceptEula } = await import('../../src/blocking-platform.js');
        let acceptedFirst;
        const stop = new Error('stop before startup');
        await expect(acceptEula({
            beforeSetup: () => { acceptedFirst = state.appData.settings.eulaAcceptedRevision; throw stop; },
        })).rejects.toBe(stop);
        expect(acceptedFirst).toBe(1);
        expect(state.startupInitializationComplete).toBeFalsy();
    });

    test('has the pause side only where the pause exists, and stops there first', async () => {
        const without = await load();
        void without.intro.presentIntro();
        expect(visible('intro-tabs')).toBe(false);

        vi.resetModules();
        const { intro } = await load({}, { pause: true });
        let finished = false;
        void intro.presentIntro().then(() => { finished = true; });
        expect(visible('intro-tabs')).toBe(true);
        next();
        await settle();
        expect(finished).toBe(false);
        expect(document.getElementById('intro-tab-pause').classList.contains('on')).toBe(true);
        next();
        await settle();
        expect(finished).toBe(true);
    });
});

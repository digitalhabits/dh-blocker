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
const finish = () => document.querySelectorAll('#intro-dots i').forEach(next);
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const load = async (settings = {}, { pause = false } = {}) => {
    document.documentElement.innerHTML = html;
    if (pause) document.body.insertAdjacentHTML('beforeend', '<button id="opening-pause-row"><svg></svg><span id="opening-pause-title">Pause</span></button>');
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
        finish();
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

    test('has the pause step only where the pause exists', async () => {
        const dots = () => document.querySelectorAll('#intro-dots i').length;
        void (await load()).intro.presentIntro();
        expect(dots()).toBe(4);
        vi.resetModules();
        void (await load({}, { pause: true })).intro.presentIntro();
        expect(dots()).toBe(5);
    });

    test('goes back step by step, and from the first step to the agreement and here again', async () => {
        const { intro } = await load();
        const back = () => document.getElementById('intro-back-btn').click();
        const step = () => [...document.querySelectorAll('#intro-dots i')].findIndex((dot) => dot.classList.contains('on'));
        void intro.presentIntro();
        next();
        next();
        expect(step()).toBe(2);
        back();
        expect(step()).toBe(1);
        back();
        back();
        expect(visible('eula-onboarding')).toBe(true);
        expect(document.getElementById('eula-continue-btn').disabled).toBe(false);
        expect(intro.returnToIntro()).toBe(true);
        expect(visible('welcome-onboarding')).toBe(true);
        // Only once: after this, Continue on the agreement means accepting it.
        expect(intro.returnToIntro()).toBe(false);
    });

    test('replays from Settings on iOS without asking for access or changing anything', async () => {
        const settings = { welcomeOnboardingShown: true, eulaAcceptedRevision: 1 };
        const { state } = await load(settings);
        state.isMacOSDesktop = false;
        state.isIOS = true;
        state.screentimeAuthorized = true;
        state.appData.activeBlocks = [{ id: 'running' }];
        const before = JSON.stringify(state.appData);
        const { invoke } = await import('@tauri-apps/api/core');
        invoke.mockClear();
        const { restartOnboardingFromSettings } = await import('../../src/enforcement.js');

        // Through to the end, then again and straight out with Back.
        for (const leave of [finish, () => document.getElementById('intro-back-btn').click()]) {
            document.getElementById('settings-modal').classList.remove('hidden');
            const done = restartOnboardingFromSettings();
            await settle();
            expect(visible('welcome-onboarding')).toBe(true);
            expect(visible('settings-modal')).toBe(false);
            leave();
            await done;
            expect(visible('welcome-onboarding')).toBe(false);
            expect(visible('main-content')).toBe(true);
            expect(visible('eula-onboarding')).toBe(false);
            expect(visible('ios-screentime-onboarding')).toBe(false);
        }
        expect(invoke).not.toHaveBeenCalled();
        expect(JSON.stringify(state.appData)).toBe(before);
    });
});

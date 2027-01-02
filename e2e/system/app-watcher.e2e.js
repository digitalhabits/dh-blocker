import {
    isFixtureAlive,
    killFixture,
    launchFixture,
    isFixtureHidden,
    waitForFixtureExit,
    waitForFixtureReady,
} from './app-watcher-harness.js';
import { mkdirSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const TARGET_NAME = 'Digital Habits Test Target';
const SYSTEM_APP_ENABLED = process.platform === 'darwin'
    && Boolean(process.env.SYSTEM_TEST_APP || process.env.E2E_SYSTEM_APP);

const suite = SYSTEM_APP_ENABLED ? describe : describe.skip;

async function callTauri(method, ...args) {
    return browser.executeAsync((name, params, done) => {
        const api = window.__REDDBLOCK_INTERNALS__?.tauriAPI;
        if (!api || typeof api[name] !== 'function') {
            done({ error: `tauriAPI.${name} is unavailable` });
            return;
        }
        Promise.resolve(api[name](...params))
            .then((value) => done({ value }))
            .catch((error) => done({ error: String(error?.message || error) }));
    }, method, args).then((result) => {
        if (result?.error) throw new Error(result.error);
        return result?.value;
    });
}

async function warningRows() {
    return browser.execute(() => {
        const rows = window.__REDDBLOCK_INTERNALS__?.appBlockingWarningRows;
        if (!(rows instanceof Map)) return [];
        return [...rows.entries()].map(([pid, row]) => ({
            pid,
            name: row?.name,
            ackedDeadlineMs: row?.ackedDeadlineMs ?? null,
        }));
    });
}

async function waitForHidden(expected = true) {
    await browser.waitUntil(
        async () => isFixtureHidden() === expected,
        { timeout: 12_000, interval: 500, timeoutMsg: `fixture was not ${expected ? 'hidden' : 'back in view'}` },
    );
}

async function setBlockedApps(apps, newlyAdded = apps) {
    await callTauri('setBlockedApps', apps, newlyAdded);
}

async function clearBlockedApps() {
    await setBlockedApps([], []);
}

suite('macOS app watcher — real fixture', function () {
    this.timeout(75_000);

    let fixture;

    afterEach(async function () {
        const failed = this.currentTest?.state === 'failed';
        if (failed) {
            const artifactDir = process.env.SYSTEM_TEST_ARTIFACTS_DIR
                || path.join(os.tmpdir(), 'redd-block-system-test');
            mkdirSync(artifactDir, { recursive: true });
            await browser.saveScreenshot(path.join(
                artifactDir,
                `app-watcher-${Date.now()}.png`,
            )).catch((error) => console.error(`[app-watcher] screenshot failed: ${error.message}`));
            writeFileSync(path.join(artifactDir, 'app-watcher-warning-rows.json'), JSON.stringify(
                await warningRows().catch(() => []),
                null,
                2,
            ));
        }
        try {
            await clearBlockedApps();
        } finally {
            await killFixture(fixture).catch((error) => {
                console.error(`[app-watcher] exact-PID cleanup failed: ${error.message}`);
            });
            fixture = undefined;
        }
    });

    it('hides an app as soon as its block starts and never quits it', async () => {
        fixture = launchFixture({ mode: 'normal' });
        await waitForFixtureReady(fixture);
        await setBlockedApps([TARGET_NAME], [TARGET_NAME]);
        await waitForHidden();
        if ((await warningRows()).length) throw new Error('macOS warned about a blocked app');
        // Quitting used to follow a countdown of 30 seconds, then ten more.
        if (await waitForFixtureExit(fixture, 45_000)) throw new Error('blocked fixture was quit');

        await clearBlockedApps();
        await waitForHidden(false);
    });

    it('hides an app launched in the middle of an active block', async () => {
        await setBlockedApps([TARGET_NAME], []);
        fixture = launchFixture({ mode: 'normal' });
        await waitForFixtureReady(fixture);
        await waitForHidden();
    });

    it('brings the app back on pause and expiry, and hides it on resume', async () => {
        fixture = launchFixture({ mode: 'normal' });
        await waitForFixtureReady(fixture);
        // Pause and expiry look the same here: the next effective policy no
        // longer names the app.
        for (let round = 0; round < 2; round += 1) {
            await setBlockedApps([TARGET_NAME], [TARGET_NAME]);
            await waitForHidden();
            await clearBlockedApps();
            await waitForHidden(false);
        }
        if (!isFixtureAlive(fixture)) throw new Error('fixture was quit');
    });
});

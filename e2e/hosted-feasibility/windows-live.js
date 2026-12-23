import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { requireHosted, until } from './helpers.js';
import { alive, heartbeat, launchFixture, ready, savedMarker } from './native.js';
import { testEdge } from './edge.js';

// This short PR scenario tests the native watchers. The separate recovery
// matrix covers creating rules through the editor and typing the challenge.
export async function testWindows(driver, { report, root, artifacts, event, handles, recordInteraction, warningRows }) {
    requireHosted();
    assert.equal(process.platform, 'win32');
    const launch = (entry, generation, options) => {
        const handle = launchFixture(entry, root, generation, options);
        handles.push(handle);
        return handle;
    };
    // Blocker closes an app only if it can't minimise it. The relaunched target
    // below minimises normally, because the allow-mode test reuses it.
    const target = launch(report.fixtures.target, 'target', { resistMinimize: true });
    const control = launch(report.fixtures.control, 'control');
    await Promise.all([ready(target), ready(control)]);
    await recordInteraction(target, 'baseline-target');
    await recordInteraction(control, 'baseline-control');
    const marker = savedMarker(target);
    assert(marker, 'Target GUI did not save its marker');

    // Use real persistence and app-watcher synchronisation. Only the exact
    // run-owned target is blocked during this first phase.
    const expiry = Date.now() + 60_000;
    await driver.execute((name, endTime) => {
        const app = window.__REDDBLOCK_INTERNALS__;
        window.__fixtureStatus = null;
        app.appData.blocklists.push({ id: name, name, mode: 'blocklist', apps: [name], websites: [] });
        app.appData.activeBlocks.push({ id: name, blocklistId: name, startTime: Date.now(), endTime });
        app.saveData().then(() => app.updateBlockedApps())
            .then(() => { window.__fixtureStatus = 'ready'; })
            .catch(error => { window.__fixtureStatus = String(error); });
    }, target.name, expiry);
    await driver.waitUntil(() => driver.execute(() => window.__fixtureStatus !== null), { timeout: 10_000 });
    assert.equal(await driver.execute(() => window.__fixtureStatus), 'ready');
    await until(async () => (await warningRows()).some(row => Number(row.pid) === target.pid && !row.ackedDeadlineMs),
        15_000, 'No warning for the owned target PID');
    await heartbeat(target);
    await driver.saveScreenshot(path.join(artifacts, 'app-warning.png'));
    const acknowledgedAt = Date.now();
    assert(await driver.execute(() => {
        const button = document.querySelector('#app-blocking-lets-go-btn');
        if (!button?.getClientRects().length || button.disabled) return false;
        button.click();
        return true;
    }), 'Warning acknowledgement unavailable');
    event('warning-acknowledged', { target: target.pid, control: control.pid, expiry });
    await until(async () => {
        await heartbeat(control);
        return !alive(target);
    }, 45_000, 'Target survived enforcement');
    const exited = target.exitObservation.wallTime;
    assert(exited - acknowledgedAt >= 29_000 && exited < expiry, 'Target exited outside the enforcement window');
    assert(existsSync(path.join(target.directory, 'polite-quit')), 'Expected a normal close');
    event('target-terminated', { elapsedMs: exited - acknowledgedAt });
    await recordInteraction(control, 'control-during-block');

    // Exercise Edge while waiting for the ordinary rule to expire.
    await testEdge(driver, report.profile, artifacts, event);
    await delay(Math.max(0, expiry - Date.now() + 2500));
    const reopened = launch(report.fixtures.target, 'after-expiry');
    await ready(reopened);
    assert.equal(savedMarker(reopened), marker, 'Saved state lost across relaunch');
    for (let i = 0; i < 10; i++) {
        await Promise.all([heartbeat(reopened), heartbeat(control)]);
        await delay(1000);
    }
    await recordInteraction(reopened, 'reopened');
    await recordInteraction(control, 'control-after-release');
    event('app-recovered', { pid: reopened.pid, control: control.pid });
    console.log('Windows target closed after acknowledgement and reopened after expiry. Control stayed usable.');
    return { target: reopened, control };
}

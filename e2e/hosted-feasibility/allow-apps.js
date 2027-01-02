import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { requireHosted, until } from './helpers.js';
import { alive, launchFixture, ready, windowState } from './native.js';

// Both the policy and the application use the normal wall clock. Only the
// initial start is backdated. No fixture is allowed to outlive the runner.
async function changePolicy(driver, action, allowedNames, deadline, freshName) {
    await driver.execute((step, apps, endTime, fresh) => {
        const app = window.__REDDBLOCK_INTERNALS__;
        window.__allowResult = null;
        (async () => {
            const id = 'hosted-allow';
            if (step === 'start') {
                const data = app.appData;
                // The preceding Edge probe deliberately submitted an overlong
                // interval. Only the persisted copy has Rust's corrected end.
                const saved = await app.tauriAPI.loadData();
                if (saved.activeBlocks.some(b => b.endTime > Date.now())) {
                    throw new Error('Previous test policy is still active');
                }
                data.activeBlocks = saved.activeBlocks;
                data.blocklists.push(
                    { id, name: 'Allowed apps', mode: 'allowlist', apps, websites: [] },
                    { id: 'deny', name: 'Explicit block', mode: 'blocklist', apps: [apps[1]], websites: [] },
                );
                data.activeBlocks.push(
                    { id, blocklistId: id, startTime: endTime - 86400000, endTime },
                    { id: 'deny', blocklistId: 'deny', startTime: Date.now(), endTime },
                );
                await app.saveData();
                await app.updateBlockedApps();
            } else if (step === 'add-second') {
                app.appData.blocklists.push({ id: 'second', name: 'Second space', mode: 'allowlist', apps: [fresh], websites: [] });
                if (!await app.turnFocusSpaceOn('second')) throw new Error('Second space failed to start');
            } else if (step === 'stop-second') {
                const block = app.appData.activeBlocks.find(b => b.blocklistId === 'second');
                const result = await app.stopFocusSpaceTarget({ block, minutes: 0 });
                if (result?.kind !== 'removed') throw new Error('Second space failed to stop');
            } else if (step === 'pause') {
                const block = app.appData.activeBlocks.find(b => b.id === id);
                if (!await app.stopFocusSpaceTarget({ block, minutes: 5 })) throw new Error('Pause failed');
            } else if (!await app.turnFocusSpaceOn(id)) throw new Error('Resume failed');
            window.__allowResult = 'done';
        })().catch(error => { window.__allowResult = String(error); });
    }, action, allowedNames, deadline, freshName);
    await driver.waitUntil(() => driver.execute(() => window.__allowResult !== null), { timeout: 10_000 });
    assert.equal(await driver.execute(() => window.__allowResult), 'done');
}

export async function testAllowApps(driver, context, existing) {
    requireHosted();
    const { report, root, artifacts, event, handles, recordInteraction, warningRows } = context;
    const launch = (entry, options) => {
        const handle = launchFixture(entry, root, 'allow', options);
        handles.push(handle);
        return handle;
    };
    const control = existing?.control ?? launch(report.fixtures.control);
    // On Windows only an app that won't stay minimised is closed.
    const overlap = launch(report.fixtures.secondary, { resistMinimize: true });
    const target = existing?.target ?? launch(report.fixtures.target);
    await Promise.all([control, overlap, target].map(ready));
    const hidden = process.platform === 'win32' ? 'minimised' : 'hidden';
    // Hide an otherwise eligible window ourselves before any allow rule exists.
    // Only the first request can hide it. All later observations are read-only.
    const parked = launch(report.fixtures.parked);
    await ready(parked);
    const before = await windowState(parked);
    assert.equal(before.state, 'visible');
    await windowState(parked, 'hide');
    const parkedState = { state: hidden, draft: before.draft };
    await until(async () => (await windowState(parked)).state === hidden, 5000, 'Could not park the fixture');
    const initial = await windowState(target);
    assert.equal(initial.state, 'visible');
    assert.equal((await windowState(overlap)).state, 'visible');
    const allowed = await windowState(control);
    assert.equal(allowed.state, 'visible');
    const check = async (label, expected) => {
        await until(async () => {
            const [observed, kept] = await Promise.all([windowState(target), windowState(control)]);
            assert.deepEqual(kept, allowed, 'Allowed app lost visibility or draft');
            assert.equal(observed.draft, initial.draft, 'Unsaved text changed');
            return observed.state === expected;
        }, 12_000, label + ': expected ' + expected);
        assert.deepEqual(await windowState(parked), parkedState, 'Blocker restored an app hidden by the user');
        event(label, { target: target.pid, control: control.pid, parked: parked.pid, expected });
    };
    const deadline = Date.now() + 90_000;
    const policy = action => changePolicy(driver, action, [control.name, overlap.name], deadline, report.fixtures.fresh.name);
    await policy('start');
    const saved = JSON.parse(readFileSync(report.profile.file, 'utf8'));
    assert.equal(saved.activeBlocks.find(b => b.id === 'hosted-allow')?.endTime, deadline);
    event('allow-policy-persisted', { deadline, target: target.name, allowed: [control.name, overlap.name] });
    await check('allow-start', hidden);
    const mac = process.platform === 'darwin';
    let acknowledgedAt;
    if (mac) {
        // Hidden at once, without a warning, even though the allow list names it.
        await until(async () => (await windowState(overlap)).state === hidden, 10_000, 'Explicit block did not win over allow mode');
        assert.equal((await warningRows()).length, 0, 'macOS warned about a blocked app');
    } else {
        await until(async () => {
            const rows = await warningRows();
            assert(!rows.some(r => [target.pid, control.pid].includes(Number(r.pid))), 'Allow mode queued a quit');
            return rows.some(r => Number(r.pid) === overlap.pid && !r.ackedDeadlineMs);
        }, 10_000, 'Explicit block did not win over allow mode');
        assert.equal((await windowState(overlap)).state, 'visible');
        await driver.saveScreenshot(path.join(artifacts, 'allow-overlap.png'));
        acknowledgedAt = Date.now();
        assert(await driver.execute(() => {
            const button = document.querySelector('#app-blocking-lets-go-btn');
            if (!button?.getClientRects().length || button.disabled) return false;
            button.click();
            return true;
        }), 'Overlap acknowledgement unavailable');
    }
    await recordInteraction(control, 'allowed-during-enforcement');
    assert.deepEqual(await windowState(target, 'show'), initial, 'Owned app could not show its window');
    await check('allow-reenforced', hidden);
    // Exercise launch and union behaviour, on Windows during the countdown.
    const fresh = launch(report.fixtures.fresh);
    await ready(fresh);
    const draft = (await windowState(fresh)).draft;
    const expectFresh = async (label, expected) => {
        await until(async () => {
            const observed = await windowState(fresh);
            assert.equal(observed.draft, draft, 'Newly launched app lost its draft');
            return observed.state === expected;
        }, 10_000, label + ': expected ' + expected);
        event(label, { pid: fresh.pid, expected });
    };
    await expectFresh('fresh-launch-restricted', hidden);
    await policy('add-second');
    const readBlocks = () => JSON.parse(readFileSync(report.profile.file, 'utf8')).activeBlocks;
    assert.equal(readBlocks().find(b => b.blocklistId === 'second')?.endTime, deadline);
    // The first space is still active, so bring the newly allowed window
    // back as a user would. A single visible frame is insufficient.
    if ((await windowState(fresh)).state === hidden) await windowState(fresh, 'show');
    await expectFresh('second-space-visible', 'visible');
    await recordInteraction(fresh, 'allowed-by-second-space');
    await recordInteraction(control, 'allowed-by-first-space');
    await check('union-still-excludes-target', hidden);
    assert.deepEqual(await windowState(fresh), { state: 'visible', draft });
    await policy('stop-second');
    const remaining = readBlocks();
    assert(!remaining.some(b => b.blocklistId === 'second'));
    assert.equal(remaining.find(b => b.blocklistId === 'hosted-allow')?.endTime, deadline);
    await expectFresh('second-space-stopped', hidden);
    await check('first-space-still-active', hidden);
    if (mac) {
        // Quitting used to follow within ten seconds.
        await delay(12_000);
        assert.equal((await windowState(overlap)).state, hidden);
        assert(alive(overlap) && !existsSync(path.join(overlap.directory, 'polite-quit')), 'Blocked app was asked to quit');
    } else {
        await until(() => !alive(overlap), 45_000, 'Explicitly blocked app stayed open');
        assert(overlap.exitObservation.wallTime - acknowledgedAt >= 29_000, 'Overlap quit before countdown');
        assert(existsSync(path.join(overlap.directory, 'polite-quit')), 'Overlap never received a polite close');
    }
    await check('allow-survived-explicit-block', hidden);
    await policy('pause');
    await check('allow-pause-restored', 'visible');
    await expectFresh('fresh-pause-restored', 'visible');
    await recordInteraction(target, 'usable-while-paused');
    await policy('resume');
    await check('allow-resumed', hidden);
    await expectFresh('fresh-resumed', hidden);
    assert(Date.now() < deadline, 'Resume missed the original deadline');
    await delay(deadline - Date.now());
    await check('allow-expiry-restored', 'visible');
    await expectFresh('fresh-expiry-restored', 'visible');
    await recordInteraction(fresh, 'fresh-after-allow-expiry');
    await recordInteraction(target, 'usable-after-allow-expiry');
    await recordInteraction(control, 'allowed-after-expiry');
    assert.deepEqual(await windowState(parked), parkedState);
    console.log('Fresh launch restricted, both allowlists usable together, first stayed active after stopping second, pre-hidden app stayed put');
    console.log('Allow-only PASS: target ' + hidden + ' twice, draft and allowed app preserved, explicit block won, pause and expiry restored access');
}

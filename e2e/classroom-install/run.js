import assert from 'node:assert/strict';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { requireHosted, until } from '../hosted-feasibility/helpers.js';
import { assertPolicyPreserved, verifyPackage, verifyUpgradeVersions } from '../hosted-feasibility/upgrade/install.js';
import { connect } from './driver.js';
import { assertPackageInstalled, attempt, install, launch, layout, mac, policy, processIds, seedRegistrations, snapshot, stop } from './platform.js';

requireHosted();
const root = path.resolve('artifacts/classroom-install');
const log = path.join(root, 'installer-attempts.jsonl');
const reportFile = path.join(root, 'report.json');
const manifest = JSON.parse(readFileSync(path.join(root, 'manifest.json'), 'utf8'));
const report = {
    source: process.env.GITHUB_SHA, platform: process.platform, osRelease: os.release(), runnerImage: process.env.ImageVersion,
    status: 'INCOMPLETE', cases: [],
};
const editions = ['standard', 'classroom'];
const marker = (edition) => `hosted-${edition}-profile`;

function note(label, evidence) {
    report.cases.push({ label, evidence });
    writeFileSync(reportFile, JSON.stringify(report, null, 2));
}

function assertUninstalledState(entry, files) {
    assert(!existsSync(files.binary), `${entry.product} binary still exists`);
    const state = snapshot(entry, files);
    assert.deepEqual(state.processes, [], `${entry.product} process still exists`);
    assert.equal(state.login, null, `${entry.product} autostart was left behind`);
    // macOS retains the receipt after an in-app uninstall. The subsequent
    // switch must work with that receipt still present.
    if (!mac) assert.deepEqual(state.packageRegistration, { HKCU: null, HKLM: null });
}

async function attached(entry, files) {
    assertPackageInstalled(entry, files);
    await until(() => processIds(files.binary).length === 1, 30_000, `${entry.product} did not launch one instance`);
    const driver = await connect();
    assert.equal(await driver.invoke('getAppVersion'), entry.version);
    return driver;
}

async function rejectOpposite(active, inactive, activeFiles, inactiveFiles, state) {
    const before = [snapshot(active, activeFiles), snapshot(inactive, inactiveFiles)];
    assert.equal(before[0].processes.length, state === 'running' ? 1 : 0);
    const label = `${active.product} ${state} rejects ${inactive.product}`;
    const rejected = await install(inactive, log, label);
    assert.equal(rejected.status, 1, `${label}: unexpected installer status`);
    assert.deepEqual([snapshot(active, activeFiles), snapshot(inactive, inactiveFiles)], before,
        `${label}: existing policy, registrations, executable or running instance changed`);
    assert(!existsSync(inactiveFiles.binary), `${label}: opposite executable was installed`);
    note(label, before);
}

async function uninstall(entry, files) {
    const label = `Uninstall ${entry.product} and retain its data`;
    assertPackageInstalled(entry, files);
    const before = snapshot(entry, files);
    if (mac) {
        const driver = await attached(entry, files);
        await driver.uninstallMac();
    } else {
        const uninstaller = path.join(files.directory, 'uninstall.exe');
        const result = await attempt(uninstaller, ['/S'], log, label);
        assert.equal(result.status, 0, `${label} failed`);
    }
    await until(() => !existsSync(files.binary) && processIds(files.binary).length === 0, 40_000, `${label} did not complete`);
    assertUninstalledState(entry, files);
    const after = snapshot(entry, files);
    assert.equal(after.data, before.data, `${label}: saved policy changed`);
    assert.equal(after.host, null, `${label}: host manifest was left behind`);
    assert.equal(after.hostRegistration, null, `${label}: host registry entry was left behind`);
    note(label, { before, after });
}

async function lifecycle(edition, opposite) {
    const { older, current } = manifest.editions[edition];
    const other = manifest.editions[opposite].current;
    const installed = layout(current);
    const otherFiles = layout(other);
    const otherBefore = snapshot(other, otherFiles);
    assert.equal((await install(older, log, `Install ${older.product} ${older.version}`)).status, 0);
    let driver = await attached(older, installed);
    await until(() => driver.execute(`return window.__REDDBLOCK_INTERNALS__?.appData.settings?.overrideCountUnit === 'words';`),
        25_000, 'Initial app data migration did not complete');
    const fresh = await driver.invoke('loadData');
    assert(!fresh.blocklists.some(({ id }) => id === marker(opposite)), 'Imported the opposite edition’s policy');
    fresh.blocklists.push({ id: marker(edition), name: marker(edition), mode: 'blocklist', websites: [`${edition}.invalid`], apps: [] });
    await driver.invoke('saveData', [fresh]);
    await driver.disconnect();
    assert(policy(installed).blocklists.some(({ id }) => id === marker(edition)), 'App did not save to its own profile');
    assert.equal(snapshot(other, otherFiles).data, otherBefore.data, 'App modified the opposite edition’s profile');
    seedRegistrations(older, installed);
    await stop(older, installed);
    await rejectOpposite(older, other, installed, otherFiles, 'stopped');
    await launch(older, installed);
    driver = await attached(older, installed);
    await rejectOpposite(older, other, installed, otherFiles, 'running');
    assert.equal(await driver.invoke('getAppVersion'), older.version, 'Rejected install disrupted the live webview');
    await driver.disconnect();

    const saved = policy(installed);
    assert.equal((await install(current, log, `Upgrade ${current.product} ${older.version} to ${current.version}`)).status, 0);
    driver = await attached(current, installed);
    assertPolicyPreserved(saved, await driver.invoke('loadData'));
    assertPolicyPreserved(saved, policy(installed));
    assert.equal(snapshot(other, otherFiles).data, otherBefore.data, 'Upgrade modified the opposite edition’s profile');
    await driver.disconnect();
    // The upgrade legitimately rewrites installation files and may replace
    // launch entries. Restore the sentinels so uninstall is exercised against
    // concrete native-host and launch-at-login registrations on both editions.
    if (snapshot(current, installed).login === null) seedRegistrations(current, installed);
    note(`Upgrade ${current.product}`, { installed: snapshot(current, installed), from: older.version, to: current.version });
    await uninstall(current, installed);
}

async function race() {
    const entries = editions.map((edition) => manifest.editions[edition].current);
    const results = await Promise.all(entries.map((entry) => install(entry, log, `Concurrent install of ${entry.product}`)));
    assert(Math.max(...results.map(({ started }) => started)) < Math.min(...results.map(({ finished }) => finished)), 'Installer attempts did not overlap');
    assert.deepEqual(results.map(({ status }) => status).sort(), [0, 1], 'Expected exactly one successful installer');
    const winner = results.findIndex(({ status }) => status === 0);
    const loser = entries[1 - winner];
    const active = entries[winner];
    assertUninstalledState(loser, layout(loser));
    await assertReloadedOwnProfile(active, editions[winner], editions[1 - winner]);
    note('Concurrent fresh installation attempts', { winner: active.product, results });
    await uninstall(active, layout(active));
}

async function assertReloadedOwnProfile(entry, ownEdition, oppositeEdition) {
    const driver = await attached(entry, layout(entry));
    const reloaded = await driver.invoke('loadData');
    assert(reloaded.blocklists.some(({ id }) => id === marker(ownEdition)), 'Edition did not retain its own previous profile');
    assert(!reloaded.blocklists.some(({ id }) => id === marker(oppositeEdition)), 'Edition loaded the other edition’s profile');
    await driver.disconnect();
}

try {
    assert.equal(manifest.source, process.env.GITHUB_SHA);
    assert.equal(manifest.platform, process.platform);
    const expected = [
        ['Digital Habits Blocker', 'com.reddblock'],
        ['Blocker Classroom', 'com.reddblock.classroom'],
    ];
    for (const [index, edition] of editions.entries()) {
        const { older, current } = manifest.editions[edition];
        verifyUpgradeVersions(older.version, current.version);
        for (const entry of [older, current]) {
            assert.deepEqual([entry.product, entry.identifier], expected[index]);
            assert.equal(entry.executable, mac ? 'redd-block' : 'redd-block.exe');
            verifyPackage(root, entry);
        }
        const files = layout(current);
        assert(!existsSync(files.directory), `Refusing pre-existing installation ${files.directory}`);
        assert(!existsSync(path.dirname(files.data)), `Refusing pre-existing profile ${files.data}`);
        const initial = snapshot(current, files);
        assertUninstalledState(current, files);
        assert.equal(initial.host, null, 'Refusing pre-existing native host');
        assert.equal(initial.hostRegistration, null, 'Refusing pre-existing native host registry entry');
        if (mac) assert.equal(initial.packageRegistration, null, 'Refusing pre-existing receipt');
    }
    await lifecycle('standard', 'classroom');
    await lifecycle('classroom', 'standard');
    const standard = manifest.editions.standard.current;
    assert.equal((await install(standard, log, 'Switch back from Classroom to standard')).status, 0);
    await assertReloadedOwnProfile(standard, 'standard', 'classroom');
    note('Switch back from Classroom to standard', snapshot(standard, layout(standard)));
    await uninstall(standard, layout(standard));
    await race();
    report.status = 'PASS';
} catch (error) {
    report.status = 'FAIL';
    report.error = error.stack;
    throw error;
} finally {
    writeFileSync(reportFile, JSON.stringify(report, null, 2));
}

// Exercise the shipped Trash/rollback orchestration against a private directory.
// Replace only authorisation, the Trash move and the launchctl boundary.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const root = fs.mkdtempSync('/private/tmp/dh-uninstall-test.');
const source = 'src-tauri/src/commands/uninstall';
const apple = fs.readFileSync(path.join(source, 'package.applescript'), 'utf8');
const cleanup = fs.readFileSync(path.join(source, 'package-cleanup.sh'), 'utf8');
const stop = fs.readFileSync('scripts/macos-pkg/scripts/stop-apps.sh', 'utf8');

// A real package installs a root-owned bundle, which its user cannot move. Run
// that case wherever sudo needs no password, as on GitHub's Mac runners.
const canSudo = spawnSync('/usr/bin/sudo', ['-n', '/usr/bin/true']).status === 0;
const scenarios = ['success', 'deny', 'unlink-failure', 'reinstall', 'trash-failure']
    .flatMap((scenario) => [[scenario, false], ...(canSudo ? [[scenario, true]] : [])]);
if (!canSudo) console.log('Skipping root-owned bundle cases: sudo needs a password');
assert.ok(canSudo || !process.env.CI, 'CI must cover root-owned bundles');

try {
    for (const [scenario, rootOwned] of scenarios) {
        const dir = path.join(root, scenario + (rootOwned ? '-root' : ''));
        const applications = path.join(dir, 'Applications');
        const app = path.join(applications, 'Digital Habits Blocker.app');
        const plist = path.join(dir, 'agent.plist');
        const trash = path.join(dir, 'Trash.app');
        fs.mkdirSync(path.join(app, 'Contents'), { recursive: true });
        fs.writeFileSync(path.join(app, 'original'), '');
        fs.writeFileSync(plist, '');
        if (rootOwned) {
            assert.equal(spawnSync('/usr/bin/sudo', ['-n', '/usr/sbin/chown', '-R', 'root:wheel', app, plist]).status, 0);
        }
        let shell = cleanup.replace('__STOP_INSTALLED_APPS__', () => stop)
            .replaceAll('/Applications/', applications + '/')
            .replaceAll('/Library/LaunchAgents/org.digitalhabits.blocker.plist', plist)
            .replaceAll('/bin/launchctl', '/usr/bin/true');
        const unlink = '/bin/rm -f "$agent"';
        assert.ok(shell.includes(unlink));
        if (scenario === 'unlink-failure') shell = shell.replace(unlink, 'exit 1');
        if (scenario === 'reinstall') shell = shell.replace(unlink, '/bin/mkdir "$bundle"; exit 1');
        const trashCall = "trashItemAtURL:bundleUrl resultingItemURL:(missing value)";
        assert.ok(apple.includes(trashCall));
        const target = scenario === 'trash-failure' ? path.join(dir, 'missing/Trash.app') : trash;
        let script = apple.replaceAll(' with administrator privileges with prompt promptText', '')
            .replace(trashCall, `moveItemAtURL:bundleUrl toURL:(current application's NSURL's fileURLWithPath:"${target}" isDirectory:true)`)
            .replace('__PACKAGE_CLEANUP__', () => shell.replaceAll('\\', '\\\\').replaceAll('"', '\\"'));
        if (rootOwned) script = script.replace('"/bin/bash -c "', '"/usr/bin/sudo -n /bin/bash -c "');
        if (scenario === 'deny') script = script.replace(/^ {4}set cleanupOutput to do shell script .*$/m, '    error "denied"');
        assert.ok(!script.includes('with administrator privileges') && !script.includes('/Library/LaunchAgents/'));
        const result = spawnSync('/usr/bin/osascript', ['-e', script, String(process.getuid())], { encoding: 'utf8' });

        const uninstalled = ['success', 'trash-failure'].includes(scenario);
        assert.equal(result.status === 0, uninstalled, result.stderr);
        assert.equal(fs.existsSync(plist), !uninstalled);
        assert.equal(fs.existsSync(app), !uninstalled);
        assert.equal(fs.existsSync(path.join(app, 'original')), ['deny', 'unlink-failure'].includes(scenario));
        assert.equal(fs.existsSync(path.join(trash, 'original')), scenario === 'success');
        // A replaced app keeps the old copy aside and says where; nothing else
        // may leave a staging directory behind.
        const staged = fs.readdirSync(applications).filter((name) => name.startsWith('.dh-blocker-uninstall.'));
        assert.equal(staged.length, scenario === 'reinstall' ? 1 : 0);
        if (scenario === 'reinstall') assert.match(result.stderr, /Could not restore the app\. It is now at /);
        if (scenario === 'trash-failure') assert.match(result.stdout, /could not be moved to Trash/);
        if (scenario === 'unlink-failure' && rootOwned) assert.equal(fs.statSync(app).uid, 0);
        console.log(`Package uninstall fixture passed (${scenario}${rootOwned ? ', root-owned' : ''})`);
    }
} finally {
    if (canSudo) spawnSync('/usr/bin/sudo', ['-n', '/bin/rm', '-rf', root]);
    fs.rmSync(root, { recursive: true, force: true });
}

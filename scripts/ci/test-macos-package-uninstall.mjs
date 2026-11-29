// Exercise the shipped Trash/rollback orchestration against a private directory.
// Replace only authorisation, the Trash destination and the launchctl boundary.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const root = fs.mkdtempSync('/private/tmp/dh-uninstall-test.');
const source = 'src-tauri/src/commands/uninstall';
const apple = fs.readFileSync(path.join(source, 'package.applescript'), 'utf8');
const cleanup = fs.readFileSync(path.join(source, 'package-cleanup.sh'), 'utf8');
const stop = fs.readFileSync('scripts/macos-pkg/scripts/stop-apps.sh', 'utf8');

try {
    for (const scenario of ['success', 'deny', 'unlink-failure', 'reinstall']) {
        const dir = path.join(root, scenario);
        const app = path.join(dir, 'Applications/Digital Habits Blocker.app');
        const plist = path.join(dir, 'agent.plist');
        const trash = path.join(dir, 'Trash.app');
        fs.mkdirSync(app, { recursive: true });
        fs.writeFileSync(path.join(app, 'original'), '');
        fs.writeFileSync(plist, '');
        let shell = cleanup.replace('__STOP_INSTALLED_APPS__', () => stop)
            .replaceAll('/Applications/', dir + '/Applications/')
            .replaceAll('/Library/LaunchAgents/org.digitalhabits.blocker.plist', plist)
            .replaceAll('/bin/launchctl', '/usr/bin/true');
        if (scenario === 'unlink-failure') shell = shell.replace('/bin/rm -f "$agent"', 'exit 1');
        if (scenario === 'reinstall') shell = shell.replace('    commit)\n', '    commit)\n        mkdir "$bundle"\n');
        let script = apple.replaceAll('/Applications/Digital Habits Blocker.app', app)
            .replaceAll(' with administrator privileges with prompt promptText', '')
            .replace(/^ {4}set \{moved, trashUrl, trashError\}.*$/m,
                `    set trashUrl to current application's NSURL's fileURLWithPath:"${trash}" isDirectory:true\n` +
                "    set {moved, trashError} to fileManager's moveItemAtURL:bundleUrl toURL:trashUrl |error|:(reference)")
            .replace('__PACKAGE_CLEANUP__', () => shell.replaceAll('\\', '\\\\').replaceAll('"', '\\"'));
        if (scenario === 'deny') script = script.replace(/^ {4}do shell script .*preflight.*$/m, '    error "denied"');
        assert.ok(!script.includes('with administrator privileges') && !script.includes('/Library/LaunchAgents/'));
        const result = spawnSync('/usr/bin/osascript', ['-e', script, String(process.getuid())], { encoding: 'utf8' });
        assert.equal(result.status === 0, scenario === 'success', result.stderr);
        assert.equal(fs.existsSync(plist), scenario !== 'success');
        assert.equal(fs.existsSync(app), scenario !== 'success');
        assert.equal(fs.existsSync(path.join(app, 'original')), ['deny', 'unlink-failure'].includes(scenario));
        assert.equal(fs.existsSync(path.join(trash, 'original')), ['success', 'reinstall'].includes(scenario));
        console.log(`Package uninstall fixture passed (${scenario})`);
    }
} finally {
    fs.rmSync(root, { recursive: true, force: true });
}

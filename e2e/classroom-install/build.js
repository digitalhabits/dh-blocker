import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { requireHosted } from '../hosted-feasibility/helpers.js';
import { command } from '../hosted-feasibility/native.js';
import { hash, verifyUpgradeVersions } from '../hosted-feasibility/upgrade/install.js';

requireHosted();
assert(!existsSync('.env'), 'Refusing to build with local credentials');
assert.equal(command('git', ['rev-parse', 'HEAD']).trim(), process.env.GITHUB_SHA);

const root = path.resolve('artifacts/classroom-install');
const packages = path.join(root, 'packages');
const target = path.resolve('src-tauri/target');
const mac = process.platform === 'darwin';
const standardConfig = 'src-tauri/tauri.conf.json';
const classroomConfig = 'src-tauri/tauri.classroom.conf.json';
const original = readFileSync(standardConfig, 'utf8');
const config = JSON.parse(original);
const classroom = JSON.parse(readFileSync(classroomConfig, 'utf8'));
const versions = { older: '0.0.1', current: config.version };
const [selection] = process.argv.slice(2);
assert(selection === undefined || selection === 'classroom-current', 'Unknown installer selection');
verifyUpgradeVersions(versions.older, versions.current);
mkdirSync(packages, { recursive: true });

function build(program, args, targetDir) {
    const result = spawnSync(program, args, {
        env: { ...process.env, CARGO_TARGET_DIR: targetDir, BUILD_MAC_TARGET: '' },
        stdio: 'inherit', windowsHide: true, timeout: 1_800_000,
    });
    assert(!result.error && result.status === 0, `${program} failed: ${result.error || result.status}`);
}

function installerFor(edition, role, version) {
    const isClassroom = edition === 'classroom';
    const targetDir = isClassroom ? path.join(target, 'classroom') : target;
    const bundle = path.join(targetDir, 'debug/bundle');
    const input = isClassroom ? classroom : config;
    const overrides = path.join(root, 'unsigned-config.json');
    writeFileSync(overrides, JSON.stringify({
        bundle: { active: true, ...(mac ? { macOS: { signingIdentity: '-' } } : { windows: { signCommand: null } }) },
    }));
    // Keep the production front-end modes. Only the debug binary contains the
    // existing embedded driver for observing state and invoking macOS uninstall.
    const args = [
        'node_modules/@tauri-apps/cli/tauri.js', 'build', '--debug', '--features', 'e2e-webdriver',
        '--bundles', mac ? 'app' : 'nsis', '--ignore-version-mismatches',
        ...(isClassroom ? ['--config', classroomConfig] : []),
        ...(isClassroom && !mac ? ['--config', 'src-tauri/tauri.classroom-nsis.conf.json'] : []),
        '--config', overrides,
        ...(mac ? [] : ['--no-sign']), '--', '--locked',
    ];
    // build-mac-pkg.sh derives its receipt version from the base config.
    writeFileSync(standardConfig, JSON.stringify({ ...config, version }, null, 2));
    const output = path.join(bundle, mac ? 'pkg' : 'nsis');
    rmSync(output, { force: true, recursive: true });
    build(process.execPath, args, targetDir);
    let executable;
    if (mac) {
        // The classroom wrapper appends /classroom to the supplied target.
        build('/bin/bash', ['scripts/build-mac-pkg.sh', ...(isClassroom ? ['--classroom'] : [])], target);
        const app = path.join(bundle, 'macos', `${input.productName}.app`, 'Contents');
        const plist = path.join(app, 'Info.plist');
        const readPlist = (key) => command('/usr/libexec/PlistBuddy', ['-c', `Print :${key}`, plist]).trim();
        assert.equal(readPlist('CFBundleIdentifier'), input.identifier);
        assert.equal(readPlist('CFBundleShortVersionString'), version);
        executable = path.join(app, 'MacOS', readPlist('CFBundleExecutable'));
    }
    const files = readdirSync(output).filter((file) => mac ? file.endsWith('.pkg') : file.endsWith('-setup.exe'));
    assert.equal(files.length, 1, 'Expected exactly one installer');
    const installer = path.join(packages, `${edition}-${role}-${files[0]}`);
    copyFileSync(path.join(output, files[0]), installer);
    if (!mac) {
        const extracted = path.join(root, 'payload');
        const sevenZip = path.join(process.env.ProgramFiles, '7-Zip', '7z.exe');
        command(sevenZip, ['x', installer, '-o' + extracted, '-y']);
        // Tauri embeds the installer kind in the packaged binary and restores
        // the Cargo output afterward, so hash the actual NSIS payload.
        const payloads = readdirSync(extracted, { recursive: true, withFileTypes: true })
            .filter((file) => file.isFile() && file.name.toLowerCase() === 'redd-block.exe');
        assert.equal(payloads.length, 1, 'Expected exactly one main executable in the NSIS payload');
        executable = path.join(payloads[0].parentPath, payloads[0].name);
    }
    const entry = {
        product: input.productName, identifier: input.identifier, version, installer,
        installerSHA256: hash(installer), executable: path.basename(executable), executableSHA256: hash(executable),
    };
    if (!mac) rmSync(path.join(root, 'payload'), { recursive: true });
    return entry;
}

const manifest = { source: process.env.GITHUB_SHA, platform: process.platform, editions: {} };
try {
    build(process.execPath, ['scripts/ensure-dev-icons.js'], target);
    const editions = selection ? ['classroom'] : ['standard', 'classroom'];
    const roles = selection ? ['current'] : ['older', 'current'];
    for (const edition of editions) {
        manifest.editions[edition] = Object.fromEntries(roles.map((role) => [role, installerFor(edition, role, versions[role])]));
    }
} finally {
    writeFileSync(standardConfig, original);
}
writeFileSync(path.join(root, 'manifest.json'), JSON.stringify(manifest, null, 2));

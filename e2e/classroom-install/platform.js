import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { requireHosted, until } from '../hosted-feasibility/helpers.js';
import { command } from '../hosted-feasibility/native.js';
import { hash } from '../hosted-feasibility/upgrade/install.js';

export const mac = process.platform === 'darwin';
const home = os.homedir();
const dataDir = mac ? path.join(home, 'Library/Application Support') : process.env.APPDATA;
const installBase = mac ? '/Applications' : process.env.LOCALAPPDATA;
const runKey = String.raw`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`;
const uninstallBase = String.raw`Software\Microsoft\Windows\CurrentVersion\Uninstall`;
const hostId = 'com.ulriklyngs.mindshield';
const hostKey = String.raw`HKCU\Software\Mozilla\NativeMessagingHosts\${hostId}`;

export function layout(entry) {
    const { product, identifier, executable } = entry;
    const directory = path.join(installBase, product + (mac ? '.app' : ''));
    return {
        directory,
        binary: mac ? path.join(directory, 'Contents/MacOS', executable) : path.join(directory, executable),
        data: path.join(dataDir, identifier, 'redd-block-data.json'),
        host: mac ? path.join(dataDir, `Mozilla/NativeMessagingHosts/${hostId}.json`)
            : path.join(installBase, product, 'native-host', `${hostId}-firefox.json`),
        login: mac ? path.join(home, 'Library/LaunchAgents', `${product}.plist`) : product,
    };
}

// Preserve nonzero exit codes and exact installer output for expected failures.
// Await "close" so both output streams are drained before recording evidence.
export async function attempt(program, args, log, label) {
    requireHosted();
    const started = Date.now();
    // Silent NSIS has no console output. Starting it without pipes also
    // prevents an app started by the install hook keeping a pipe open.
    const child = spawn(program, args, { windowsHide: true, timeout: 180_000, stdio: mac ? ['ignore', 'pipe', 'pipe'] : 'ignore' });
    let stdout = '';
    let stderr = '';
    child.stdout?.setEncoding('utf8').on('data', (text) => { stdout += text; });
    child.stderr?.setEncoding('utf8').on('data', (text) => { stderr += text; });
    const result = await new Promise((resolve, reject) => {
        child.once('error', reject);
        child.once('close', (status, signal) => resolve({ status, signal }));
    });
    const record = { label, started, finished: Date.now(), program, args, stdout, stderr, ...result };
    appendFileSync(log, JSON.stringify(record) + '\n');
    assert.equal(record.signal, null, `${label} terminated by signal`);
    return record;
}

export async function install(entry, log, label) {
    if (mac) {
        const args = ['/usr/bin/env', `USER=${os.userInfo().username}`, '/usr/sbin/installer', '-pkg', entry.installer, '-target', '/'];
        return attempt('/usr/bin/sudo', args, log, label);
    }
    // Use the production defaults, including the install directory. Supplying
    // /D would avoid testing the default-directory discovery contract.
    return attempt(entry.installer, ['/S'], log, label);
}

export function processIds(binary) {
    if (mac) {
        return command('/bin/ps', ['-axo', 'pid=,comm=']).split('\n')
            .map((row) => row.trim().match(/^(\d+)\s+(.+)$/))
            .filter((row) => row?.[2] === binary).map((row) => Number(row[1])).sort();
    }
    const quoted = binary.replaceAll("'", "''");
    const script = `Get-Process | Where-Object { $_.Path -eq '${quoted}' } | Select-Object -ExpandProperty Id`;
    return command('powershell.exe', ['-NoProfile', '-Command', script]).trim().split(/\s+/).filter(Boolean).map(Number).sort();
}

export async function stop(entry, files) {
    requireHosted();
    assert.equal(hash(files.binary), entry.executableSHA256, 'Refusing to stop an unverified installation');
    for (const pid of processIds(files.binary)) process.kill(pid, 'SIGKILL');
    await until(() => processIds(files.binary).length === 0, 10_000, 'Installed process did not stop');
}

export async function launch(entry, files, environment = {}) {
    requireHosted();
    assert.equal(hash(files.binary), entry.executableSHA256, 'Refusing to run an unverified installation');
    if (mac) {
        const args = Object.entries(environment).flatMap(([key, value]) => ['--env', `${key}=${value}`]);
        command('/usr/bin/open', [...args, files.directory]);
    } else {
        const child = spawn(files.binary, [], {
            cwd: files.directory, env: { ...process.env, ...environment }, stdio: 'ignore', detached: true,
        });
        await new Promise((resolve, reject) => { child.once('spawn', resolve); child.once('error', reject); });
        child.unref();
    }
}

function fileHash(file) { return existsSync(file) ? hash(file) : null; }

function registry(query, args = []) {
    try { return command('reg.exe', ['query', query, ...args]).trim(); }
    catch (error) {
        if (!error.message.toLowerCase().includes('unable to find the specified registry key or value')) throw error;
        return null;
    }
}

export function packageRegistration(entry) {
    if (mac) {
        try { return command('/usr/sbin/pkgutil', ['--pkg-info-plist', `${entry.identifier}.app`]); }
        catch (error) {
            if (!error.message.includes('No receipt')) throw error;
            return null;
        }
    }
    return Object.fromEntries(['HKCU', 'HKLM'].map((hive) => [hive, registry(`${hive}\\${uninstallBase}\\${entry.product}`)]));
}

export function snapshot(entry, files) {
    return {
        executable: fileHash(files.binary),
        data: fileHash(files.data),
        host: fileHash(files.host),
        hostRegistration: mac ? null : registry(hostKey, ['/ve']),
        login: mac ? fileHash(files.login) : registry(runKey, ['/v', files.login]),
        packageRegistration: packageRegistration(entry),
        processes: processIds(files.binary),
    };
}

// Debug app packages do not write every release startup registration. Seed
// disposable equivalents so the preservation check can't pass on empty state.
export function seedRegistrations(entry, files) {
    requireHosted();
    mkdirSync(path.dirname(files.host), { recursive: true });
    if (!existsSync(files.host)) writeFileSync(files.host, JSON.stringify({
        name: hostId, description: 'Hosted acceptance sentinel', type: 'stdio', path: files.binary,
        allowed_extensions: ['mindshield@ulriklyngs.com'],
    }));
    if (mac) {
        mkdirSync(path.dirname(files.login), { recursive: true });
        assert(!existsSync(files.login), 'Unexpected LaunchAgent already exists');
        writeFileSync(files.login, `<?xml version="1.0" encoding="UTF-8"?>
            <plist version="1.0"><dict>
            <key>Label</key><string>${entry.identifier}</string>
            <key>ProgramArguments</key><array><string>${files.binary}</string><string>--autostart</string></array>
            </dict></plist>`);
    } else {
        assert(!registry(runKey, ['/v', files.login]), 'Unexpected Run value already exists');
        command('reg.exe', ['add', runKey, '/v', files.login, '/d', `"${files.binary}" --autostart`, '/f']);
        command('reg.exe', ['add', hostKey, '/ve', '/d', files.host, '/f']);
    }
}

export function assertPackageInstalled(entry, files) {
    assert.equal(hash(files.binary), entry.executableSHA256, 'Installed executable differs from packaged build');
    if (mac) {
        const contents = path.join(files.directory, 'Contents/Info.plist');
        assert.equal(command('/usr/libexec/PlistBuddy', ['-c', 'Print :CFBundleIdentifier', contents]).trim(), entry.identifier);
        assert(packageRegistration(entry)?.includes(`<string>${entry.version}</string>`), 'Wrong installed receipt version');
    } else {
        const { HKCU, HKLM } = packageRegistration(entry);
        assert(!HKLM, 'Expected a per-user NSIS registration');
        const values = HKCU?.split(/\r?\n/).map((row) => row.trim().split(/\s{2,}/));
        assert.equal(values?.find(([key]) => key === 'DisplayVersion')?.at(-1), entry.version, 'Wrong installed NSIS version');
    }
}

export function policy(files) { return JSON.parse(readFileSync(files.data)); }

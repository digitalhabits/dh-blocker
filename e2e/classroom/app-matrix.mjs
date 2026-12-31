/**
 * Checks what a class really does to apps, on macOS and Windows.
 *
 * The Classroom app must be running. This gives it classes, opens stand-in apps
 * under the names of real ones, and has each say whether its window can be seen.
 * Nothing is quit, and apps that are open for real are left alone: they are
 * allowed when a class allows, and skipped when it blocks.
 *
 *   node e2e/classroom/app-matrix.mjs [--only <text>] [--websites]
 *
 * --websites adds the classes that allow only some websites. They send the tabs that
 * are open in your browsers to the block page for some seconds, so close those first.
 *
 * With a room server on this computer (DH_CLASSROOM_URL, else localhost:3909) the
 * classes are real. Without one the app must be a development build, which then
 * keeps the class while it cannot reach the server.
 */
import { execFileSync, spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const mac = process.platform === 'darwin';
if (!mac && process.platform !== 'win32') throw new Error('Only for macOS and Windows.');
const here = import.meta.dirname;
const only = process.argv.includes('--only') ? process.argv[process.argv.indexOf('--only') + 1].toLowerCase() : '';
const websites = process.argv.includes('--websites') ? ['example.com'] : null;
const server = (process.env.DH_CLASSROOM_URL || 'http://localhost:3909/classroom').replace(/\/$/, '');
const support = mac ? path.join(os.homedir(), 'Library/Application Support') : process.env.APPDATA;
const dataFile = path.join(support, 'com.reddblock.classroom', 'redd-block-data.json');
const roomFile = dataFile.replace(/\.json$/, '.classroom.json');
const temp = mkdtempSync(path.join(os.tmpdir(), 'classroom-matrix-'));
const sleep = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });
const results = [];
const standIns = new Set();

// The app takes on a class within 2 seconds and looks for new windows about as often.
// macOS does not say when an app without a Dock icon opens or comes back: those wait for
// the look the app takes every 15 seconds anyway.
const SOON = 12_000, SOON_DOCKLESS = 20_000, SETTLED = 2_500;
const APPS = JSON.parse(readFileSync(path.join(here, 'apps.json'), 'utf8'));

// --- Stand-in apps ----------------------------------------------------------

const master = path.join(temp, mac ? 'standin' : 'standin.exe');
function build() {
    if (mac) return execFileSync('swiftc', ['-O', path.join(here, 'StandIn.swift'), '-o', master]);
    const script = `Add-Type -Path '${path.join(here, 'StandIn.cs')}' -OutputAssembly '${master}' -OutputType WindowsApplication -ReferencedAssemblies System.Windows.Forms,System.Drawing`;
    return execFileSync('powershell.exe', ['-NoProfile', '-Command', script]);
}

/** Opens a stand-in called `name`, as an app of its own. */
function open(name, kind = '') {
    const folder = path.join(temp, randomUUID()), id = randomUUID().slice(0, 8), state = path.join(temp, `${id}.state`);
    let program = path.join(folder, `${name}.exe`);
    if (mac) {
        const contents = path.join(folder, `${name}.app`, 'Contents');
        program = path.join(contents, 'MacOS', name);
        mkdirSync(path.dirname(program), { recursive: true });
        writeFileSync(path.join(contents, 'Info.plist'), `<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
<key>CFBundleName</key><string>${name}</string><key>CFBundleExecutable</key><string>${name}</string><key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleIdentifier</key><string>org.digitalhabits.standin.${id}</string></dict></plist>`);
    } else mkdirSync(folder, { recursive: true });
    copyFileSync(master, program);
    const child = spawn(program, [state, kind].filter(Boolean), { stdio: 'ignore' });
    const app = {
        name,
        get state() { try { return readFileSync(state, 'utf8'); } catch { return ''; } },
        show: () => writeFileSync(`${state}.show`, ''),
        close: () => { child.kill(); standIns.delete(app); },
    };
    child.on('error', (error) => console.error(`${name}: ${error.message}`));
    standIns.add(app);
    return app;
}

async function reaches(app, wanted, ms = SOON) {
    const until = Date.now() + ms;
    while (Date.now() < until) {
        if (app.state === wanted) return true;
        await sleep(150);
    }
    return false;
}

function openForReal() {
    const list = mac ? execFileSync(master, ['--list'], { encoding: 'utf8' })
        : execFileSync('powershell.exe', ['-NoProfile', '-Command', 'Get-Process | Where-Object { $_.MainWindowHandle -ne 0 } | ForEach-Object { $_.ProcessName }'], { encoding: 'utf8' });
    return [...new Set(list.split(/[\r\n\t]+/).map((name) => name.trim()).filter(Boolean))];
}

// --- Classes ----------------------------------------------------------------

let ending = async () => {};
async function post(where, body, key) {
    const response = await fetch(`${server}/rooms${where}`, {
        method: 'POST', body: JSON.stringify(body), headers: { 'Content-Type': 'application/json', ...(key && { Authorization: `Bearer ${key}` }) },
    });
    if (!response.ok) throw new Error(`The room server said ${response.status} ${await response.text()}`);
    return response.json();
}

function put(room) {
    writeFileSync(`${roomFile}.new`, JSON.stringify(room));
    renameSync(`${roomFile}.new`, roomFile);
}

async function startClass({ mode, websites = [], apps = [] }) {
    const rules = { name: 'App check', mode, websites, apps, durationMinutes: 15, leave: { type: 'challenge', words: 15 } };
    const installId = randomUUID(), now = Date.now();
    let joined = { roomId: randomUUID(), token: 'offline' };
    if (withServer) {
        const opened = await post('', rules);
        joined = { roomId: opened.roomId, token: (await post(`/${opened.roomId}/join`, { installId, name: 'App check' })).token };
        ending = () => post(`/${opened.roomId}/end`, {}, opened.teacherKey).catch(() => {});
    }
    const room = {
        ...joined, joinEpoch: randomUUID(), installId, name: rules.name, studentName: 'App check', startedAt: now - 1000,
        endsAt: now + 14 * 60_000, mode, websites, apps, appLabels: apps, leave: rules.leave, version: 1,
    };
    put(room);
    return room;
}

async function endClass() {
    rmSync(roomFile, { force: true });
    await ending();
    ending = async () => {};
}

// --- Checks -----------------------------------------------------------------

const LABEL = { open: 'usable', away: 'put away' };
function note(check, app, wanted, right) {
    results.push({ check, app, wanted, right });
    console.log(`${right ? 'ok  ' : 'FAIL'} ${check}: ${app} should be ${LABEL[wanted]}`);
}

/** Runs a class and checks each app: `expect` maps a name to 'open' or 'away'. */
async function check(name, rules, expect, { late = [], kind = {} } = {}) {
    if (only && !name.toLowerCase().includes(only)) return;
    const early = Object.keys(expect).filter((app) => !late.includes(app)).map((app) => open(app, kind[app]));
    for (const app of early) if (!await reaches(app, 'open', 8000)) throw new Error(`${app.name} did not open`);
    await startClass(rules);
    const apps = [...early, ...(late.length ? (await sleep(4000), late.map((app) => open(app, kind[app]))) : [])];
    const away = apps.filter((app) => expect[app.name] === 'away');
    const soon = (app) => (kind[app.name] ? SOON_DOCKLESS : SOON);
    await Promise.all(away.map((app) => reaches(app, 'away', soon(app))));
    await sleep(SETTLED);
    for (const app of apps) note(name, app.name, expect[app.name], app.state === expect[app.name]);
    // A student who brings it back sees it put away again.
    const again = away.filter((app) => app.state === 'away').slice(0, 3);
    for (const app of again) app.show();
    await Promise.all(again.map((app) => reaches(app, 'open', 1500)));
    for (const app of again) note(`${name}, opened again`, app.name, 'away', await reaches(app, 'away', soon(app)));
    await endClass();
    for (const app of away.slice(0, 3)) note(`${name}, after class`, app.name, 'open', await reaches(app, 'open'));
    for (const app of apps) app.close();
    await sleep(500);
}

// A class can be told several names for an app, as the teacher's website does.
const byName = (label) => APPS.find((app) => app.label === label).names;
// Every name, as which one an app runs under differs between Mac and Windows.
const runsAs = (app) => app.names;
const OTHERS = ['Codex', 'ChatGPT', 'Discord', 'Some Unknown App'];

async function matrix() {
    const mine = openForReal(), isMine = (name) => mine.some((own) => own.toLowerCase() === name.toLowerCase());
    const usable = APPS.filter((app) => !app.names.some(isMine));
    for (const app of APPS.filter((one) => !usable.includes(one))) console.log(`skip ${app.label}: open for real`);
    const others = Object.fromEntries(OTHERS.filter((name) => !isMine(name)).map((name) => [name, 'away']));
    const allOpen = Object.fromEntries(Object.keys(others).map((name) => [name, 'open']));

    if (websites) {
        await check('allow only websites', { mode: 'allowlist', websites }, allOpen);
        await check('allow an app and a website', { mode: 'allowlist', websites, apps: ['Lesson App', ...mine] }, { 'Lesson App': 'open', ...others });
    }
    await check('allow one app', { mode: 'allowlist', apps: ['Lesson App', ...mine] }, { 'Lesson App': 'open', ...others });
    await check('allow, app opened during class', { mode: 'allowlist', apps: ['Lesson App', ...mine] }, { 'Lesson App': 'open', ...others }, { late: ['Lesson App', ...Object.keys(others)] });
    if (mac) await check('allow, app without a Dock icon', { mode: 'allowlist', apps: ['Lesson App', ...mine] }, { 'Lesson App': 'open', 'Menu Bar App': 'away' }, { kind: { 'Menu Bar App': 'menubar' } });
    await check('block only websites', { mode: 'blocklist', websites: ['app-check.invalid'] }, allOpen);
    await check('block, app opened during class', { mode: 'blocklist', apps: byName('Codex') }, { Codex: 'away', ChatGPT: 'away', Discord: 'open' }, { late: ['Codex', 'ChatGPT', 'Discord'] });
    await check('block, typed carelessly', { mode: 'blocklist', apps: ['disCORD', mac ? 'SIGNAL' : 'signal.exe'] }, { Discord: 'away', Signal: 'away', Telegram: 'open' });

    // Every app on the teacher's list, twenty at a time.
    for (let at = 0; at < usable.length; at += 20) {
        const some = usable.slice(at, at + 20), names = [...new Set(some.flatMap(runsAs))], part = `${at / 20 + 1}`;
        const listed = [...new Set(some.flatMap((app) => app.names))];
        const all = (wanted) => Object.fromEntries(names.map((name) => [name, wanted]));
        await check(`block the list, part ${part}`, { mode: 'blocklist', apps: listed }, { ...all('away'), 'Some Unknown App': 'open' });
        await check(`allow the list, part ${part}`, { mode: 'allowlist', apps: [...listed, ...mine] }, { ...all('open'), 'Some Unknown App': 'away' });
    }
    await check('allow none of the list', { mode: 'allowlist', apps: ['Lesson App', ...mine] }, Object.fromEntries([['Lesson App', 'open'], ...usable.flatMap((app) => runsAs(app).slice(0, 1)).map((name) => [name, 'away'])]));
}

if (existsSync(roomFile)) throw new Error('The Classroom app is in a class. Leave it first.');
if (!existsSync(dataFile)) throw new Error('Open the Classroom app once and accept its terms first.');
const withServer = await fetch(server, { signal: AbortSignal.timeout(2000) }).then((response) => response.ok, () => false);
console.log(`${os.type()} ${os.release()}, ${withServer ? `classes from ${server}` : 'no room server: classes written to the app directly'}`);
async function tidy() {
    await endClass();
    for (const app of [...standIns]) app.close();
    await sleep(500);
    rmSync(temp, { recursive: true, force: true, maxRetries: 5 });
}
for (const signal of ['SIGINT', 'SIGTERM', 'SIGALRM', 'SIGHUP']) {
    if (mac || signal !== 'SIGALRM') process.on(signal, () => { void tidy().finally(() => process.exit(130)); });
}
try {
    build();
    await matrix();
} finally {
    await tidy();
}
const wrong = results.filter((one) => !one.right);
console.log(`\n${results.length - wrong.length} of ${results.length} as expected`);
for (const one of wrong) console.log(`FAIL ${one.check}: ${one.app} should be ${LABEL[one.wanted]}`);
process.exitCode = wrong.length || !results.length ? 1 : 0;

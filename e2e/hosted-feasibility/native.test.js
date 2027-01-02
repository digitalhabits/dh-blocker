import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { heartbeat } from './native.js';

test('heartbeat tolerates a transient Windows request-file sharing collision', async () => {
    const directory = mkdtempSync(path.join(os.tmpdir(), 'dh-heartbeat-unit-'));
    let attempts = 0;
    try {
        const nonce = await heartbeat({ directory, name: 'unit-fixture', child: { exitCode: null, signalCode: null } }, {
            writeRequest(file, value) {
                if (++attempts < 3) throw Object.assign(new Error('sharing violation'), { code: 'EBUSY' });
                writeFileSync(file, value);
                writeFileSync(path.join(directory, 'response'), value);
            },
        });
        assert.equal(attempts, 3);
        assert.match(nonce, /^[a-f0-9-]{36}$/);
    } finally { rmSync(directory, { recursive: true, force: true }); }
});

test('heartbeat does not swallow permanent errors or pass on an old response', async () => {
    const directory = mkdtempSync(path.join(os.tmpdir(), 'dh-heartbeat-unit-'));
    const handle = { directory, name: 'unit-fixture', child: { exitCode: null, signalCode: null } };
    try {
        await assert.rejects(heartbeat(handle, { writeRequest() { throw Object.assign(new Error('denied'), { code: 'EACCES' }); } }), { code: 'EACCES' });
        writeFileSync(path.join(directory, 'response'), 'old-nonce');
        await assert.rejects(heartbeat(handle, { writeRequest() { throw Object.assign(new Error('busy'), { code: 'EBUSY' }); } }), /Event-loop nonce failed/);
    } finally { rmSync(directory, { recursive: true, force: true }); }
});

test('window probes bind the draft to the current request and child PID', async () => {
    const { windowState, waitForMacWindow } = await import('./native.js');
    const { readFileSync } = await import('node:fs');
    const directory = mkdtempSync(path.join(os.tmpdir(), 'dh-window-unit-'));
    const handle = { directory, name: 'probe', pid: 42, child: { exitCode: null, signalCode: null } };
    const draft = '00000000-0000-0000-0000-000000000001';
    const file = path.join(directory, 'window-state');
    writeFileSync(file, 'stale|42|visible|' + draft);
    let pid = 42;
    const timer = setInterval(() => {
        const nonce = readFileSync(path.join(directory, 'request'), 'utf8');
        const state = nonce.startsWith('hide:') ? 'hidden' : 'visible';
        writeFileSync(file, [nonce, pid, state, draft].join('|'));
        writeFileSync(path.join(directory, 'response'), nonce);
    }, 40);
    try {
        assert.deepEqual(await windowState(handle), { state: 'visible', draft });
        assert.deepEqual(await windowState(handle, 'hide'), { state: 'hidden', draft });
        assert.deepEqual(await windowState(handle, 'show'), { state: 'visible', draft });
        // A previous launch may have quit during the baseline installation.
        handle.quitBefore = 'baseline';
        writeFileSync(path.join(directory, 'polite-quit'), handle.quitBefore);
        assert.equal(await waitForMacWindow(handle, 'visible', draft), draft);
        await assert.rejects(waitForMacWindow(handle, 'visible', 'another draft'), /draft changed/);
        writeFileSync(path.join(directory, 'polite-quit'), 'new quit');
        await assert.rejects(waitForMacWindow(handle, 'visible', draft), /asked to quit/);
        pid = 43;
        await assert.rejects(windowState(handle), /Wrong process/);
    } finally {
        clearInterval(timer);
        rmSync(directory, { recursive: true, force: true });
    }
});

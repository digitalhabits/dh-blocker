import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

// Both editions can be on one PC, and the installers stop programs by file
// name: with one name, installing or removing either would stop the other.
const read = (file) => readFileSync(`src-tauri/${file}`, 'utf8');

describe('Classroom installer for Windows', () => {
    const { mainBinaryName, bundle } = JSON.parse(read('tauri.classroom.windows.conf.json'));

    it('has a program name of its own, which app blocking leaves alone', () => {
        const ordinary = JSON.parse(read('tauri.conf.json')).mainBinaryName ?? 'redd-block';
        expect(mainBinaryName.toLowerCase()).not.toBe(ordinary.toLowerCase());
        expect(read('src/app_watcher.rs')).toContain(`"${mainBinaryName}",`);
    });

    it('does not run the ordinary Blocker’s installer steps', () => {
        const hooks = bundle.windows.nsis.installerHooks;
        expect(hooks).not.toBe(JSON.parse(read('tauri.windows.conf.json')).bundle.windows.nsis.installerHooks);
        const steps = read(hooks).split('\n').filter((line) => !line.trim().startsWith(';')).join('\n');
        expect(steps).not.toMatch(/ReDD|Blocker|schtasks|legacy/i);
    });
});

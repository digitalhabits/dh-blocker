import { readFileSync } from 'node:fs';
import { expect, test } from 'vitest';

test('the app and its extensions share one definition of the delay', () => {
    const read = (path) => readFileSync(`${path}/OpeningPauseStore.swift`, 'utf8');
    expect(read('tauri-plugin-screentime/ios/Sources')).toBe(read('src-tauri/gen/apple/Shared'));
});

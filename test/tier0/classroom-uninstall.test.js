import { describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { editionHoldsUninstall, renderEdition, setupEdition } from '../../src/edition/classroom.js';
import { editionHoldsUninstall as regularHoldsUninstall } from '../../src/edition/regular.js';

// Leaving a room has a rule the teacher set (a code or a typing challenge).
// The Uninstall button was only held for the student's own blocks, so during
// a room it was a one-click way out. A joined room now counts as a block.

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn().mockResolvedValue(() => {}) }));
vi.mock('../../src/render.js', () => ({ render: () => renderEdition() }));
vi.mock('../../src/schedule-editor.js', () => ({ isScheduleSegmentActiveNow: () => false }));
vi.mock('../../src/tauri-api.js', () => ({ tauriAPI: { listInstalledApps: async () => [] } }));

describe('Uninstall during a classroom', () => {
    it('is held while a room is joined and released when it ends', async () => {
        const now = Date.now();
        const room = {
            roomId: 'c860af9b-ddae-4023-92bb-11a167364641', joinEpoch: 'epoch', name: 'Lesson', mode: 'blocklist',
            websites: ['games.example'], apps: [], startedAt: now - 1000, endsAt: now + 60_000,
            leave: { type: 'challenge', words: 15 }, studentName: 'Amira', teacher: '', line: '',
        };
        document.body.innerHTML = '<button id="settings-btn"></button><div id="main-content"><div class="grid-top-row"></div></div>';

        expect(editionHoldsUninstall()).toBe(false);
        invoke.mockImplementation(async (command) => (command === 'classroom_load_room' ? room : null));
        await setupEdition();

        expect(editionHoldsUninstall(now)).toBe(true);
        expect(editionHoldsUninstall(room.endsAt)).toBe(false);
        // The ordinary Blocker has no rooms and is never held by one.
        expect(regularHoldsUninstall()).toBe(false);
    });
});

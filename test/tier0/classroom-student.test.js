import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { renderEdition, setupEdition } from '../../src/edition/classroom.js';
import { validatePreview } from '../../src/edition/classroom-room.js';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn().mockResolvedValue(() => {}) }));
vi.mock('../../src/render.js', () => ({ render: () => renderEdition() }));
vi.mock('../../src/tauri-api.js', () => ({ tauriAPI: { listInstalledApps: async () => [] } }));

function preview(overrides = {}) {
    return {
        roomId: 'room-1', name: 'Lesson', mode: 'allowlist',
        websites: ['lesson.example'], apps: [], endsAt: Date.now() + 60_000,
        leave: { type: 'challenge', words: 15 }, ...overrides,
    };
}

const select = (query) => document.querySelector(query);
const submit = () => select('.classroom-dialog').dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));

async function findRoom(room) {
    invoke.mockImplementation(async (command) => {
        if (command === 'classroom_request') return { status: 200, body: room };
        if (command === 'classroom_suggested_name') return 'Amira "Student"';
        return null;
    });
    select('[data-room-action="join"]').click();
    select('#classroom-room-code').value = 'abc 234';
    submit();
    await vi.waitFor(() => expect(select('#classroom-student-name')?.value).toBe('Amira "Student"'));
}

describe('Classroom student preview', () => {
    beforeAll(async () => {
        document.body.innerHTML = '<main class="container"><div id="blocklists-container"></div></main>';
        await setupEdition();
    });

    beforeEach(() => {
        invoke.mockClear();
    });

    it('shows a sites-only policy and leaves apps to personal rules until confirmation', async () => {
        await findRoom(preview());
        const dialog = select('.classroom-dialog');
        expect(dialog.textContent).toContain('Allowed sites');
        expect(dialog.textContent).toContain('Your personal app rules still apply.');
        expect(dialog.textContent).not.toContain('Allowed apps');
        expect(dialog.textContent).not.toContain('may close');
        expect(invoke).toHaveBeenCalledWith('classroom_request', {
            method: 'GET', path: '/rooms/lookup?code=ABC234', body: null,
        });
        expect(invoke).not.toHaveBeenCalledWith('classroom_save_room', expect.anything());
        dialog.querySelector('[data-room-action="close"]').click();
    });

    it('shows an apps-only policy, including the closure warning and early leave requirement', async () => {
        await findRoom(preview({ apps: ['Microsoft Word'], websites: [] }));
        const dialog = select('.classroom-dialog');
        expect(dialog.textContent).toContain('Allowed apps');
        expect(dialog.textContent).toContain('Your personal website rules still apply.');
        expect(dialog.textContent).toContain('Open apps that the room blocks may close.');
        expect(dialog.textContent).toContain('15-word typing challenge');
        expect(dialog.textContent).not.toContain('Allowed sites');
        dialog.querySelector('[data-room-action="close"]').click();
    });
});

it('rejects an expired, unbounded or incomplete classroom preview', () => {
    const now = Date.now();
    expect(validatePreview(preview({ endsAt: now }), now)).toBeNull();
    expect(validatePreview(preview({ endsAt: now + 4 * 60 * 60_000 + 1 }), now)).toBeNull();
    expect(validatePreview(preview({ leave: { type: 'challenge', words: 151 } }), now)).toBeNull();
    expect(validatePreview(preview({ websites: [] }), now)).toBeNull();
});

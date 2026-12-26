import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { renderEdition, setupEdition } from '../../src/edition/classroom.js';
import { expandAppAliases, missingAllowedApps, validatePreview } from '../../src/edition/classroom-room.js';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn().mockResolvedValue(() => {}) }));
vi.mock('../../src/render.js', () => ({ render: () => renderEdition() }));
vi.mock('../../src/schedule-editor.js', () => ({ isScheduleSegmentActiveNow: () => false }));
vi.mock('../../src/tauri-api.js', () => ({ tauriAPI: { listInstalledApps: async () => [] } }));

const ROOM_ID = 'c860af9b-ddae-4023-92bb-11a167364641';

function preview(overrides = {}) {
    return {
        roomId: ROOM_ID, name: 'Lesson', mode: 'allowlist',
        websites: ['lesson.example'], apps: [], endsAt: Date.now() + 60_000,
        leave: { type: 'challenge', words: 15 }, ...overrides,
    };
}

const select = (query) => document.querySelector(query);
const submit = (form) => select(form).dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));

async function findRoom(room) {
    invoke.mockImplementation(async (command, args) => {
        if (command === 'classroom_request') {
            if (args.request.action === 'lookup') return { status: 200, body: room };
            if (args.request.action === 'join') return { status: 200, body: { token: 'student-token' } };
            if (args.request.action === 'depart') return { status: 200, body: { status: 'active' } };
        }
        if (command === 'classroom_suggested_name') return 'Amira "Student"';
        if (command === 'classroom_leave_room') return 'left';
        return null;
    });
    select('#classroom-room-code').value = 'abc 234';
    submit('.classroom-join');
    await vi.waitFor(() => expect(select('#classroom-student-name')?.value).toBe('Amira "Student"'));
}

describe('Classroom student preview', () => {
    beforeAll(async () => {
        document.body.innerHTML = '<button id="settings-btn"></button><div id="main-content"><div class="grid-top-row"></div></div>';
        await setupEdition();
    });

    beforeEach(() => {
        invoke.mockClear();
    });

    it('shows a sites-only policy without an app warning until confirmation', async () => {
        await findRoom(preview());
        const form = select('.classroom-preview');
        expect(form.textContent).toContain('Only these will work');
        expect(form.textContent).toContain('lesson.example');
        expect(document.activeElement).toBe(form.querySelector('[data-room-focus]'));
        expect(form.textContent).not.toContain('will close');
        expect(invoke).toHaveBeenCalledWith('classroom_request', {
            request: { action: 'lookup', code: 'ABC234' },
        });
        expect(invoke).not.toHaveBeenCalledWith('classroom_save_room', expect.anything());
        form.querySelector('[data-room-action="close"]').click();
    });

    it('shows an apps-only policy, including the closure warning and early leave requirement', async () => {
        await findRoom(preview({ apps: ['Microsoft Word'], websites: [] }));
        const form = select('.classroom-preview');
        expect(form.textContent).toContain('Microsoft Word');
        expect(form.textContent).toContain('Your teacher sees whether blocking is on');
        expect(form.textContent).toContain('type 15 words');
        form.querySelector('[data-room-action="close"]').click();
    });

    it('says what is hidden on each website before joining, and saves it', async () => {
        const shorts = { site: 'youtube.com', item: 'youtubeShorts', name: 'Shorts' };
        const menu = { site: 'da.wikipedia.org', selector: '#menu', name: '<b>Menu</b>' };
        const room = preview({ websites: ['youtube.com', 'wikipedia.org'], hide: [shorts, menu, { ...menu, site: 'dr.dk' }] });
        await findRoom(room);
        const hidden = select('.classroom-hidden');
        expect([...hidden.querySelectorAll('.classroom-rules-kind')].map((kind) => kind.textContent)).toEqual(['Hidden on youtube.com', 'Hidden on da.wikipedia.org']);
        expect([...hidden.querySelectorAll('.classroom-chip')].map((chip) => chip.textContent)).toEqual(['Shorts', '<b>Menu</b>']);
        expect(hidden.textContent).toContain('To open youtube.com and da.wikipedia.org, you need our browser extension, Focus');
        expect(validatePreview(room).hide).toHaveLength(3);
        // Malformed parts are dropped, and so is anything the app does not use.
        expect(validatePreview(preview({ hide: [{ ...shorts, extra: 1 }, 'youtubeShorts', null, { site: 'dr.dk', name: 'x' }, { ...menu, name: 7 }] })).hide).toEqual([shorts]);
        expect(validatePreview(preview({ hide: 'youtubeShorts' })).hide).toEqual([]);
        select('[data-room-action="close"]').click();
        // Nothing to say when the site is not among the few things allowed.
        await findRoom(preview({ hide: [shorts] }));
        expect(select('.classroom-hidden')).toBeNull();
        select('[data-room-action="close"]').click();
    });

    it('sends the confirmed name when joining and only student credentials when departing', async () => {
        await findRoom(preview({ leave: { type: 'code', salt: 'a'.repeat(16), codeHash: 'f'.repeat(64) } }));
        select('#classroom-student-name').value = 'Amira';
        submit('.classroom-join');
        await vi.waitFor(() => expect(select('.classroom-panel').textContent).toContain('Checked in as Amira'));
        const { room } = invoke.mock.calls.find(([command]) => command === 'classroom_save_room')[1];
        expect(invoke).toHaveBeenCalledWith('classroom_request', {
            request: { action: 'join', roomId: ROOM_ID, installId: room.installId, name: 'Amira', nameEdited: true },
        });

        select('.classroom-panel [data-room-action="leave"]').click();
        select('#classroom-leave-code').value = '1234';
        submit('.classroom-dialog');
        await vi.waitFor(() => expect(select('.classroom-panel').textContent).toContain('You left Lesson'));
        expect(invoke).toHaveBeenCalledWith('classroom_request', {
            request: { action: 'depart', roomId: ROOM_ID, installId: room.installId, token: 'student-token' },
        });
    });
    it('tells the teacher that a student left once the laptop is online again', async () => {
        await findRoom(preview({ leave: { type: 'code', salt: 'a'.repeat(16), codeHash: 'f'.repeat(64) } }));
        submit('.classroom-join');
        await vi.waitFor(() => expect(select('.classroom-panel').textContent).toContain('Checked in as'));
        const reply = invoke.getMockImplementation();
        let offline = true;
        invoke.mockImplementation(async (command, args) => {
            if (offline && args?.request?.action === 'depart') return { status: 0 };
            return reply(command, args);
        });
        const departures = () => invoke.mock.calls.filter(([, args]) => args?.request?.action === 'depart').length;
        vi.useFakeTimers({ toFake: ['setTimeout'] });
        try {
            select('.classroom-panel [data-room-action="leave"]').click();
            select('#classroom-leave-code').value = '1234';
            submit('.classroom-dialog');
            await vi.advanceTimersByTimeAsync(0);
            expect(departures()).toBe(1);
            offline = false;
            await vi.advanceTimersByTimeAsync(15_000);
            expect(departures()).toBe(2);
            await vi.advanceTimersByTimeAsync(30_000);
            expect(departures()).toBe(2);
        } finally {
            vi.useRealTimers();
        }
    });

    it('offers typing or the teacher’s code when a classroom allows both, and leaves on the code', async () => {
        const leave = { type: 'code', salt: 'a'.repeat(16), codeHash: 'f'.repeat(64), words: 15 };
        await findRoom(preview({ leave }));
        expect(select('.classroom-preview').textContent).toContain('enter a code from your teacher or type 15 words (your teacher will see that you left)');
        select('#classroom-student-name').value = 'Amira';
        submit('.classroom-join');
        await vi.waitFor(() => expect(select('.classroom-panel').textContent).toContain('Checked in as Amira'));

        // The typing challenge measures its text, which this test DOM cannot do.
        Range.prototype.getBoundingClientRect ??= () => ({ top: 0, bottom: 0, left: 0, right: 0, width: 0, height: 0 });
        select('.classroom-panel [data-room-action="leave"]').click();
        expect(select('#classroom-challenge-input')).not.toBeNull();
        // The code is the other way out: it does not wait for the typing.
        const leaveCalls = () => invoke.mock.calls.filter(([command]) => command === 'classroom_leave_room');
        const reply = invoke.getMockImplementation();
        invoke.mockImplementation(async (command, args) => (command === 'classroom_leave_room' ? 'tooManyCodes' : reply(command, args)));
        select('#classroom-leave-code').value = '0000';
        submit('.classroom-dialog');
        await vi.waitFor(() => expect(select('.classroom-dialog [data-room-error]').textContent).toContain('Too many wrong codes'));
        expect(select('.classroom-panel').textContent).toContain('Checked in as Amira');

        // A full code switches "Leave classroom" on, but never leaves by itself; letters are dropped.
        invoke.mockImplementation(reply);
        expect(select('.classroom-dialog [data-leave-with-code]')).toBeNull();
        const calls = leaveCalls().length;
        const type = (value) => {
            select('#classroom-leave-code').value = value;
            select('#classroom-leave-code').dispatchEvent(new Event('input', { bubbles: true }));
        };
        type('12a');
        expect(select('#classroom-leave-code').value).toBe('12');
        type('1234');
        expect(select('[data-leave-confirm]').disabled).toBe(false);
        expect(leaveCalls().length).toBe(calls);
        select('[data-leave-confirm]').click();
        await vi.waitFor(() => expect(select('.classroom-panel').textContent).toContain('You left Lesson'));
        expect(leaveCalls().at(-1)[1].code).toBe('1234');

        // Looking up the next classroom clears the note about the last one.
        expect(select('.classroom-notice')).not.toBeNull();
        await findRoom(preview({ leave }));
        expect(select('.classroom-notice')).toBeNull();
    });
});

it('rejects an expired, unbounded or incomplete classroom preview', () => {
    const now = Date.now();
    // The teacher's name is optional: trimmed when sent, empty when missing or not text.
    expect(validatePreview(preview({ teacher: '  Ms Christensen ' }), now).teacher).toBe('Ms Christensen');
    expect(validatePreview(preview(), now).teacher).toBe('');
    expect(validatePreview(preview({ teacher: 7 }), now).teacher).toBe('');
    expect(validatePreview(preview({ endsAt: now }), now)).toBeNull();
    expect(validatePreview(preview({ endsAt: now + 4 * 60 * 60_000 + 1 }), now)).toBeNull();
    expect(validatePreview(preview({ leave: { type: 'challenge', words: 151 } }), now)).toBeNull();
    const code = { type: 'code', salt: 'a'.repeat(16), codeHash: 'f'.repeat(64) };
    expect(validatePreview(preview({ leave: { ...code, words: 30 } }), now).leave.words).toBe(30);
    expect(validatePreview(preview({ leave: { ...code, words: 151 } }), now)).toBeNull();
    expect(validatePreview(preview({ websites: [] }), now)).toBeNull();

});

it('matches an app under the names the classroom sends for it', () => {
    const room = validatePreview(preview({ apps: ['Roblox', 'Zoom'], appAliases: [['Roblox', 'RobloxPlayerBeta'], ['Zoom', 'zoom.us']] }));
    expect(expandAppAliases(room.apps, room.appAliases)).toEqual(['Roblox', 'RobloxPlayerBeta', 'Zoom', 'zoom.us']);
    // Found under its Windows program name or its Mac name; reported only when neither is there.
    expect(missingAllowedApps(room.apps, ['RobloxPlayerBeta.exe'], room.appAliases)).toEqual(['Zoom']);
    expect(missingAllowedApps(room.apps, ['zoom.us', 'Roblox'], room.appAliases)).toEqual([]);
    // Missing browsers matter only when none of the allowed ones is here.
    expect(missingAllowedApps(['Safari', 'Firefox', 'Zoom'], ['Safari'])).toEqual(['Zoom']);
    expect(missingAllowedApps(['Safari', 'Firefox'], ['Zoom'])).toEqual(['Safari', 'Firefox']);
    // Names that are not lists of text are dropped; the built-in names still apply.
    expect(validatePreview(preview({ apps: ['Zoom'], appAliases: [['Zoom', 7]] })).appAliases).toEqual([]);
    expect(validatePreview(preview({ apps: ['Zoom'] })).appAliases).toEqual([]);
});

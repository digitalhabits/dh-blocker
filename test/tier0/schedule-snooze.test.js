import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { appBlockingWarningRows, clearFinishedSnoozes, collectAllowedApps, collectScheduleBlockedApps, isAppBlockingWarningScheduleEligible, newWarningRow, snoozeScheduledStart } from '../../src/blocking-platform.js';
import { isBlocklistEditFrictionRequired } from '../../src/blocklists.js';
import { state } from '../../src/state.js';
import { tauriAPI } from '../../src/tauri-api.js';

const MINUTE = 60_000;
const allDay = { startHour: 0, startMinute: 0, endHour: 0, endMinute: 0, days: [0, 1, 2, 3, 4, 5, 6] };
let previous;
let now;

beforeEach(() => {
    previous = { appData: state.appData, isIOS: state.isIOS, lastBlockedDomains: state.lastBlockedDomains };
    now = Date.now();
    state.isIOS = false;
    state.lastBlockedDomains = new Set(['blocked.invalid']);
    state.appData = {
        blocklists: [
            { id: 'work', name: 'Work', mode: 'blocklist', websites: ['blocked.invalid'], apps: ['Chess'] },
            { id: 'allow', name: 'Allow', mode: 'allowlist', websites: [], apps: ['Claude'] },
        ],
        activeBlocks: [],
        schedules: [{ id: 's1', blocklistId: 'work', repeatType: 'forever', segments: [allDay], allowEditsBetweenBlocks: true }],
        settings: {},
    };
    vi.spyOn(tauriAPI, 'setBlockedApps').mockResolvedValue(null);
    appBlockingWarningRows.clear();
    appBlockingWarningRows.set(1, newWarningRow(1, 'Chess', 'blocklist'));
});
afterEach(() => {
    appBlockingWarningRows.clear();
    Object.assign(state, previous);
    vi.restoreAllMocks();
});

test('snoozing holds off the whole scheduled start, once, then it blocks by itself', async () => {
    const save = vi.spyOn(tauriAPI, 'saveData').mockResolvedValue(null);
    expect([...collectScheduleBlockedApps(now)]).toEqual(['Chess']);
    expect(isAppBlockingWarningScheduleEligible(['Chess'])).toBe(true);

    await snoozeScheduledStart(now);
    const until = now + 2 * MINUTE;
    // Saved, so the native watcher and the browser extension see it too.
    expect(save.mock.calls[0][0].schedules[0].snoozedUntil).toBe(until);
    expect([...collectScheduleBlockedApps(until - 1)]).toEqual([]);
    expect(state.lastBlockedDomains.size).toBe(0);

    expect([...collectScheduleBlockedApps(until)]).toEqual(['Chess']);
    expect(clearFinishedSnoozes(until)).toBe(false);
    expect(isAppBlockingWarningScheduleEligible(['Chess'])).toBe(false);
});

test('snoozing marks only the schedule that is starting, not the space’s others', async () => {
    vi.spyOn(tauriAPI, 'saveData').mockResolvedValue(null);
    state.appData.schedules.push({ id: 's2', blocklistId: 'work', repeatType: 'forever', segments: [{ ...allDay, days: [] }] });
    await snoozeScheduledStart(now);
    expect(state.appData.schedules[0].snoozedUntil).toBe(now + 2 * MINUTE);
    expect(state.appData.schedules[1]).not.toHaveProperty('snoozedUntil');
});

test.each([
    ['is over', { segments: [{ ...allDay, days: [] }] }],
    ['was stopped', { isPaused: true }],
])('a snooze is offered again once the block it delayed %s, even during the snooze', (_, ended) => {
    const schedule = state.appData.schedules[0];
    schedule.snoozedUntil = now + MINUTE;
    expect(clearFinishedSnoozes(now)).toBe(false);
    Object.assign(schedule, ended);
    expect(clearFinishedSnoozes(now)).toBe(true);
    expect(schedule).not.toHaveProperty('snoozedUntil');
});

test('setting the clock back does not stretch a snooze', () => {
    // A snooze lasts 2 minutes, so one ending further off means the clock was set back.
    state.appData.schedules[0].snoozedUntil = now + 4 * 60 * MINUTE;
    expect([...collectScheduleBlockedApps(now)]).toEqual(['Chess']);
    expect(isAppBlockingWarningScheduleEligible(['Chess'])).toBe(false);
});

test('snoozing does not unlock the focus space', () => {
    state.appData.schedules[0].snoozedUntil = now + MINUTE;
    expect(isBlocklistEditFrictionRequired('work', now)).toBe(true);
});

test('a legacy allow-only schedule stays inactive when its snooze ends', () => {
    state.appData.schedules = [{ id: 's2', blocklistId: 'allow', repeatType: 'forever', segments: [allDay], snoozedUntil: now + MINUTE }];
    expect(collectAllowedApps(now).size).toBe(0);
    expect(collectAllowedApps(now + MINUTE).size).toBe(0);
    expect(collectScheduleBlockedApps(now + MINUTE).size).toBe(0);
});

test('if the snooze cannot be saved the block carries on', async () => {
    vi.spyOn(tauriAPI, 'saveData').mockRejectedValue(new Error('disk full'));
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    await snoozeScheduledStart(now);
    expect([...collectScheduleBlockedApps(now)]).toEqual(['Chess']);
});

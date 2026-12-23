import { expect, test } from 'vitest';
import { allowDeadline, enforceAllowLimits } from '../../src/allow-expiry.js';

const hour = 3600000;
const now = 100 * hour;
const forever = 253402300799999;
const manual = (blocklistId, age, extra = {}) => ({
    blocklistId, startTime: now - age * hour, endTime: forever, isAlwaysOn: true, ...extra,
});
function fixture(...activeBlocks) {
    return {
        blocklists: [{ id: 'a', mode: 'allowlist' }, { id: 'b', mode: 'allowlist' }, { id: 'c', mode: 'blocklist' }],
        schedules: [{ blocklistId: 'a', isPaused: true }, { blocklistId: 'b' }, { blocklistId: 'c' }],
        activeBlocks,
    };
}

test('migration removes allow schedules and expired sessions, preserving spaces and ordinary blocks', () => {
    const ordinary = manual('c', 72);
    const data = fixture(manual('a', 24), ordinary);
    expect(enforceAllowLimits(data, now)).toBe(true);
    expect(data.schedules).toEqual([{ blocklistId: 'c' }]);
    expect(data.blocklists).toHaveLength(3);
    expect(data.activeBlocks).toEqual([manual('c', 72)]);
    expect(enforceAllowLimits(data, now + hour)).toBe(false);
    expect(allowDeadline(data, now)).toBe(now + 24 * hour);
});

test('overlapping starts inherit the paused oldest deadline even after it is removed and data reloaded', () => {
    const data = fixture(manual('b', 1), manual('a', 23, { isPaused: true, pauseEndTime: now + 100 }));
    enforceAllowLimits(data, now);
    for (const block of data.activeBlocks) {
        expect(block.endTime).toBe(now + hour);
        expect(block.isAlwaysOn).toBeFalsy();
    }
    data.activeBlocks.pop();
    const restarted = JSON.parse(JSON.stringify(data));
    expect(allowDeadline(restarted, now + 500)).toBe(now + hour);
    expect(enforceAllowLimits(restarted, now + hour)).toBe(true);
    expect(restarted.activeBlocks).toEqual([]);
});

test('reject future and malformed starts, preserve earlier expiry and never resume after expiry', () => {
    const data = fixture(manual('a', -1), manual('a', NaN), manual('a', 1, { endTime: now + 10 }),
        manual('b', 23, { isPaused: true, pauseEndTime: now + 2 * hour }));
    enforceAllowLimits(data, now);
    expect(data.activeBlocks).toEqual([
        expect.objectContaining({ blocklistId: 'a', endTime: now + 10 }),
        expect.objectContaining({ blocklistId: 'b', endTime: now + 10, pauseEndTime: now + 10 }),
    ]);
});

test('expired legacy intervals only constrain sessions they overlap', () => {
    const old = manual('a', 30, { endTime: now - hour });
    const overlap = fixture(old, manual('b', 2));
    enforceAllowLimits(overlap, now);
    expect(overlap.activeBlocks).toEqual([]);
    const fresh = fixture(old, manual('b', 1));
    enforceAllowLimits(fresh, now);
    expect(fresh.activeBlocks[0].endTime).toBe(now + 23 * hour);
});

test('small WebView clock skew is clamped without extending the 24-hour limit', () => {
    for (const skew of [1, 5000, 5001]) {
        const data = fixture(manual('a', 0, { startTime: now + skew }));
        enforceAllowLimits(data, now);
        if (skew > 5000) expect(data.activeBlocks).toEqual([]);
        else expect(data.activeBlocks).toEqual([{ blocklistId: 'a', startTime: now, endTime: now + 24 * hour }]);
        expect(enforceAllowLimits(data, now)).toBe(false);
    }
});

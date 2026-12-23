import { expect, test, vi } from 'vitest';
import { state } from '../../src/state.js';
import { updatePauseDialogDuration } from '../../src/confirm-modals.js';

test('desktop allow-only confirmation switches to ending the session exactly at expiry', () => {
    const now = Date.now();
    vi.spyOn(Date, 'now').mockReturnValue(now);
    const space = { id: 'a', mode: 'allowlist', name: 'Study' };
    const block = { id: 'b', blocklistId: 'a', startTime: now - 1000, endTime: now + 30 * 60000 };
    Object.assign(state, { isIOS: false, overrideBlockId: 'b', pendingPauseSpaceId: 'a',
        appData: { blocklists: [space], activeBlocks: [block], settings: {} } });
    document.body.innerHTML = '<select id="unlock-duration-select"><option>10</option><option>30</option><option>120</option><option>0</option></select><button id="confirm-override-btn"><svg class="start-confirm-primary-icon"></svg><span class="start-confirm-primary-label"></span></button>';
    function label(minutes) {
        document.querySelector('select').value = String(minutes);
        updatePauseDialogDuration();
        return document.querySelector('button').textContent;
    }
    expect(label(10)).toMatch(/Pause for/);
    vi.spyOn(Date, 'now').mockReturnValue(now + 20 * 60000);
    updatePauseDialogDuration({ tick: true });
    expect(document.querySelector('button').textContent).toBe('End session');
    vi.spyOn(Date, 'now').mockReturnValue(now);
    expect(label(30)).toBe('End session');
    expect(document.querySelectorAll('rect')).toHaveLength(1);
    expect(label(120)).toBe('End session');
    expect(label(0)).toBe('Turn off Study');
    state.isIOS = true;
    expect(label(120)).toMatch(/Pause for/);
    state.isIOS = false;
    space.mode = 'blocklist';
    expect(label(120)).toMatch(/Pause for/);
});

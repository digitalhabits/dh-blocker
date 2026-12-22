// Absolute wall-clock limit, including time spent paused or outside the app.
// Save the shared end on every overlapping block so removing the first one
// cannot reset the clock. Ordinary blocklists keep their own timing.
const DAY_MS = 24 * 60 * 60 * 1000;

// Match allowlist_policy.rs. A slightly fast WebView must not lose a start.
const START_SKEW_MS = 5000;

function allowIds(data) {
    return new Set(data.blocklists.filter(bl => bl.mode === 'allowlist').map(bl => bl.id));
}

function validInterval(block, now) {
    return Number.isSafeInteger(block.startTime) && block.startTime > 0 && block.startTime <= now + START_SKEW_MS
        && Number.isSafeInteger(block.endTime) && block.endTime > block.startTime;
}

export function allowDeadline(data, now = Date.now(), ids = allowIds(data)) {
    // Group original intervals before dropping expired rows. An expired
    // legacy row can still anchor a later, overlapping session.
    const intervals = (data.activeBlocks || [])
        .filter(block => ids.has(block.blocklistId) && validInterval(block, now))
        .sort((a, b) => a.startTime - b.startTime);
    let overlapEnd = 0;
    let deadline = 0;
    for (const block of intervals) {
        const start = Math.min(now, block.startTime);
        if (start >= overlapEnd) deadline = start + DAY_MS;
        overlapEnd = Math.max(overlapEnd, block.endTime);
        deadline = Math.min(deadline, block.endTime);
    }
    return overlapEnd > now ? deadline : now + DAY_MS;
}

// Reapply on load for upgrades and restored data. Fail open for allow mode
// when a valid, bounded manual interval cannot be established.
export function enforceAllowLimits(data, now = Date.now()) {
    const ids = allowIds(data);
    if (!ids.size) return false;
    const schedules = data.schedules.filter(s => !ids.has(s.blocklistId));
    let changed = schedules.length !== data.schedules.length;
    if (changed) data.schedules = schedules;

    const end = allowDeadline(data, now, ids);
    const blocks = data.activeBlocks || [];
    const kept = blocks.filter(block => {
        if (!ids.has(block.blocklistId)) return true;
        if (!validInterval(block, now) || block.endTime <= now || end <= now) return false;
        if (block.startTime > now) {
            block.startTime = now;
            changed = true;
        }
        if (block.isPaused && (!block.pauseEndTime || block.pauseEndTime > end)) {
            block.pauseEndTime = end;
            changed = true;
        }
        if (block.endTime !== end || block.isAlwaysOn) {
            block.endTime = end;
            delete block.isAlwaysOn;
            changed = true;
        }
        return true;
    });
    if (kept.length !== blocks.length) {
        data.activeBlocks = kept;
        changed = true;
    }
    return changed;
}

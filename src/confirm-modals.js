// Confirm modals: start/pause/resume/override flows, calendar previews,
// blocklist edit modal, modal undo stack. Extracted verbatim from app.js.
import { state } from './state.js';
import { getChallengeController } from './challenge-controller.js';
import { tauriAPI } from './tauri-api.js';
import { escapeHtml, cleanUrlForDisplay, getContrastTextColor, getEnteringChipColor, setSpaceTitle } from './utils.js';
import { tSettings, tSettingsFmt } from './i18n.js';
import { allowDeadline } from './allow-expiry.js';
import { ALWAYS_ON_END_TIME, ensureIOSBlocklistSelectionReady, getBlocklistIOSPayload, getBlocklistIOSScreenTimeSelection, getBlocklistModalLockedApps, getBlocklistRegularApps, isAllowlistBlocklist, isBlockAlwaysOn, formatSpaceTitleLabel } from './blocklist-utils.js';
import { DEFAULT_OVERRIDE_WORDS, getMaxOverrideCountForType, getMaxOverrideWords, getMinOverrideCountForType, getOverrideWordsSliderMax, getOverrideEstimatedMinutes, migrateOverrideDifficultyToWords, normalizeCustomOverrideText, normalizeOverrideCount, normalizeOverrideType } from './override-challenge.js';
import { reportIOSScheduleSyncFailure, syncIOSSchedules } from './schedule-engine.js';
import { applyBlockingState, runIOSOperation, saveData, syncBlockingState } from './persistence.js';
import { layoutOverlappingBlocks, render, renderScheduleAlwaysOnRow, renderWeekBlocks } from './render.js';
import { isBlocklistEditFrictionRequired,renderBlocklists, truncateBlocklistName } from './blocklists.js';
import { areSegmentsEqual, getSelectedSchedule, canEditScheduleBetweenBlocks } from './schedule-editor.js';
import { pad } from './time-inputs.js';
import { formatScheduleWhenSummary, formatUnlockDurationLabel, getWhenToBlockKind, isEditorInCreateModal, mountFocusSpaceEditor, notifyEditorChanged, populateFocusSpaceEditor, resyncEditorLockState, returnFocusSpaceEditorToPanel } from './focus-space-editor.js';
import { resetModalScrollPosition, updateBlockedApps, updateOnboardingVisibility, updateWindowHeight, requestScreentimeAuth } from './blocking-platform.js';
import { resetWebsitesImportMenuPosition } from './website-input.js';
import { bindUiZoomLayoutObserver, scheduleUiZoomResponsiveLayout, usesStackSettingsPlacement } from './theme.js';
import { ensureIOSAllowlistStartable } from './allowlist-ios.js';
import {
    MINUTES_PER_DAY, MAX_SAME_DAY_END_MINUTES,
    clampSameDayMinutes, formatBlockTimeRemainingShort, formatConfirmModalOverrideTypingLine,
    formatMinutesAsHHMM, generateId,
    snapMinutesToInterval,
} from './app.js';
import { stopAppBlockingLetsGoVoice } from './schedule-overlay.js';
import { getLastBreakMinutes, PAUSE_MINUTE_OPTIONS, applyStopToTarget, normalizeUnlockMinutes, timedStopLostOwnPause } from './unlock-duration.js';
import { deriveWhenToBlockKind } from './when-to-block.js';
import { getBlocklistDisplayApps, websiteWord } from './list-presentation.js';
import {
    syncBlocklistCreateUi,
    setConfirmModalBlockingLabel,
} from './list-mode.js';

export const START_CONFIRM_ICON_GLOBE = `<svg class="start-confirm-blocking-icon" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="12" cy="12" r="10"></circle><line x1="2" y1="12" x2="22" y2="12"></line><path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"></path></svg>`;
export const START_CONFIRM_ICON_APP = `<svg class="start-confirm-blocking-icon" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="4" width="20" height="16" rx="2"></rect><path d="M10 4v4"></path><path d="M2 8h20"></path><path d="M6 4v4"></path></svg>`;
export const START_FOCUS_SPACE_PLAY_ICON = `<svg class="start-block-btn-play-icon start-block-btn-leading" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="5 3 19 12 5 21 5 3"></polygon></svg>`;
// Inner shapes for #confirm-override-btn's icon, which follows its label: pause or stop.
const OVERRIDE_ICON_PAUSE = '<rect x="6" y="4" width="4" height="16" rx="1"></rect><rect x="14" y="4" width="4" height="16" rx="1"></rect>';
const OVERRIDE_ICON_STOP = '<rect x="3" y="3" width="18" height="18" rx="2"></rect>';

function setOverrideConfirmIcon(shapes) {
    const icon = document.querySelector('#confirm-override-btn .start-confirm-primary-icon');
    if (icon) icon.innerHTML = shapes;
}

export const STOP_ACTION_SQUARE_ICON = `<svg class="start-block-btn-stop-icon start-block-btn-leading hidden" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2"></rect></svg>`;

export function setStartBlockBtnLeadingIcon(btn, mode) {
    if (!btn || (btn.id !== 'start-block-btn' && btn.id !== 'start-schedule-btn')) return;
    const playIcon = btn.querySelector('.start-block-btn-play-icon');
    const appIcon = btn.querySelector('.start-block-btn-app-icon');
    const stopIcon = btn.querySelector('.start-block-btn-stop-icon');
    const isStop = mode === 'stop';
    const startIcon = playIcon || appIcon;
    if (startIcon) startIcon.classList.toggle('hidden', isStop);
    if (stopIcon) stopIcon.classList.toggle('hidden', !isStop);
}

export function setStartConfirmPrimaryLabel(buttonId, text) {
    const btn = document.getElementById(buttonId);
    const label = btn?.querySelector('.start-confirm-primary-label');
    if (label) label.textContent = text;
}

export function buildStartConfirmBlockingLineHtml(type, labels) {
    const icon = type === 'website' ? START_CONFIRM_ICON_GLOBE : START_CONFIRM_ICON_APP;
    const text = labels.map((label) => escapeHtml(label)).join(', ');
    return `<div class="start-confirm-blocking-line">${icon}<span class="start-confirm-blocking-text">${text}</span></div>`;
}

export function formatStartConfirmBlockingListLabels(items, type, maxShow) {
    const labels = type === 'website'
        ? items.map((item) => cleanUrlForDisplay(item))
        : items.slice();
    if (labels.length <= maxShow) return labels;
    return [...labels.slice(0, maxShow), '...'];
}

export function renderStartConfirmBlockingListHtml(blocklist, maxShow) {
    const websites = blocklist?.websites || [];
    const apps = getBlocklistDisplayApps(blocklist);
    const lines = [];

    if (websites.length > 0) {
        lines.push(buildStartConfirmBlockingLineHtml(
            'website',
            formatStartConfirmBlockingListLabels(websites, 'website', maxShow),
        ));
    }
    if (apps.length > 0) {
        lines.push(buildStartConfirmBlockingLineHtml(
            'app',
            formatStartConfirmBlockingListLabels(apps, 'app', maxShow),
        ));
    }

    return lines.join('');
}

export function renderStartConfirmBlockingDetails(blocklist, listEl, showAllBtn, rowEl) {
    if (!listEl || !rowEl) return;

    const websites = blocklist?.websites || [];
    const apps = getBlocklistDisplayApps(blocklist);
    const maxShow = 3;
    const hasOverflow = websites.length > maxShow || apps.length > maxShow;

    if (websites.length === 0 && apps.length === 0) {
        rowEl.classList.add('hidden');
        listEl.innerHTML = '';
        showAllBtn?.classList.add('hidden');
        return;
    }

    rowEl.classList.remove('hidden');
    listEl.innerHTML = renderStartConfirmBlockingListHtml(blocklist, maxShow);

    if (!hasOverflow) {
        showAllBtn?.classList.add('hidden');
        return;
    }

    showAllBtn?.classList.remove('hidden');
    if (showAllBtn) {
        showAllBtn.onclick = () => {
            listEl.innerHTML = renderStartConfirmBlockingListHtml(blocklist, Number.MAX_SAFE_INTEGER);
            showAllBtn.classList.add('hidden');
        };
    }
}

/** Shared timing summary. The legacy unlock row stays hidden: pauses choose their own duration. */
function renderConfirmTimingRows(prefix, blocklist, { schedule = null, block = null } = {}) {
    const durationLabelEl = document.getElementById(`${prefix}-duration-label`);
    if (durationLabelEl) {
        durationLabelEl.textContent = tSettings(schedule ? 'startConfirmTimesLabel' : 'startConfirmDurationLabel');
    }
    const durationEl = document.getElementById(`${prefix}-duration`);
    if (durationEl) {
        if (schedule) durationEl.textContent = formatScheduleWhenSummary(deriveWhenToBlockKind(schedule), schedule);
        else if (block && !isBlockAlwaysOn(block)) durationEl.textContent = formatBlockTimeRemainingShort((block.endTime - Date.now()) / 60000);
        else if (!state.isIOS && isAllowlistBlocklist(blocklist)) {
            const now = Date.now();
            durationEl.textContent = formatBlockTimeRemainingShort((allowDeadline(state.appData, now) - now) / 60000);
        } else durationEl.textContent = tSettings('startConfirmDurationManual');
    }
    const minutes = getLastBreakMinutes(state.appData.settings);
    const unlockRow = document.getElementById(`${prefix}-unlock-row`);
    unlockRow?.classList.add('hidden');
    unlockRow?.previousElementSibling?.classList.add('hidden');
    const unlockEl = document.getElementById(`${prefix}-unlock`);
    if (unlockEl) {
        unlockEl.textContent = minutes > 0
            ? tSettingsFmt('startConfirmUnlockLineFmt', { duration: formatUnlockDurationLabel(minutes) })
            : '';
    }
}

/** The schedule a space runs on, if any (a Manual space has none). */
function findBlocklistSchedule(blocklistId) {
    return (state.appData.schedules || []).find(s => s.blocklistId === blocklistId && s.segments?.length > 0) || null;
}

export function populateOverrideConfirmModalContent(blocklist, { block = null } = {}) {
    if (!blocklist) return;

    state.pendingPauseSpaceId = blocklist.id;
    document.getElementById('unlock-duration-select').value = String(getLastBreakMinutes(state.appData.settings));
    const titleEl = document.getElementById('override-modal-title');
    if (titleEl) setSpaceTitle(titleEl, tSettingsFmt('pauseSpaceTitle', { space: formatSpaceTitleLabel(blocklist) }), blocklist.name);

    setConfirmModalBlockingLabel(blocklist, 'override-confirm-blocking-label');

    renderStartConfirmBlockingDetails(
        blocklist,
        document.getElementById('override-confirm-blocking-list'),
        document.getElementById('override-confirm-show-all-blocking'),
        document.getElementById('override-confirm-blocking-row'),
    );
    renderConfirmTimingRows('override-confirm', blocklist, {
        block,
        schedule: block ? null : findBlocklistSchedule(blocklist.id),
    });

    updatePauseDialogDuration();
}

/**
 * Turning a space on shows what is about to happen first: what gets blocked,
 * when, the typing challenge on the way out, and what turning it off does
 * (the temporary unlock duration). Confirming calls turnFocusSpaceOn.
 */
export function openStartConfirmModal(blocklistId) {
    const blocklist = state.appData.blocklists.find(bl => bl.id === blocklistId);
    const modal = document.getElementById('start-block-confirm-modal');
    if (!blocklist || !modal) return false;
    state.pendingStartBlocklistId = blocklistId;

    const titleEl = document.getElementById('start-block-confirm-title');
    if (titleEl) setSpaceTitle(titleEl, tSettingsFmt('startSpaceTitleFmt', { space: formatSpaceTitleLabel(blocklist) }), blocklist.name);

    setConfirmModalBlockingLabel(blocklist, 'start-confirm-blocking-label');
    renderStartConfirmBlockingDetails(
        blocklist,
        document.getElementById('start-confirm-blocking-list'),
        document.getElementById('start-confirm-show-all-blocking'),
        document.getElementById('start-confirm-blocking-row'),
    );
    renderConfirmTimingRows('start-confirm', blocklist, { schedule: findBlocklistSchedule(blocklistId) });

    const difficulty = blocklist.overrideDifficulty || { type: 'random-words', count: DEFAULT_OVERRIDE_WORDS };
    const type = normalizeOverrideType(difficulty.type);
    const count = normalizeOverrideCount(difficulty.count, type);
    const overrideTextEl = document.getElementById('start-confirm-override-text');
    if (overrideTextEl) {
        overrideTextEl.innerHTML = formatConfirmModalOverrideTypingLine({
            type,
            count,
            estimatedMinutes: getOverrideEstimatedMinutes(type, count, difficulty.customText || ''),
            customText: difficulty.customText || '',
        });
    }

    setStartConfirmPrimaryLabel('proceed-start-confirm-btn', tSettings('startBlock'));
    modal.classList.remove('hidden');
    resetModalScrollPosition(modal);
    return true;
}

export function closeStartConfirmModal() {
    document.getElementById('start-block-confirm-modal')?.classList.add('hidden');
    state.pendingStartBlocklistId = null;
}

export function applyRoomChipTint(chip, accentColor) {
    if (!chip || !accentColor) return;
    if (chip.classList.contains('scheduler-room-chip')) {
        chip.style.backgroundColor = getEnteringChipColor(accentColor);
        chip.style.borderColor = 'transparent';
        chip.style.color = '#ffffff';
        return;
    }
    chip.style.background = `color-mix(in srgb, ${accentColor} 16%, var(--redd-card))`;
    chip.style.borderColor = `color-mix(in srgb, ${accentColor} 32%, var(--redd-border))`;
    chip.style.color = getEnteringChipColor(accentColor);
}

export function setStartConfirmOverrideDescription(options, textElId = 'start-confirm-override-text') {
    const overrideTextEl = document.getElementById(textElId);
    if (!overrideTextEl) return;

    const line = formatConfirmModalOverrideTypingLine(options);
    overrideTextEl.innerHTML = `${line} ${escapeHtml(tSettings('confirmOverrideIntentionSuffix'))}`;
}

// Open override modal for stopping a schedule. Schedules now stop wholesale, identically
// to one-off blocks (no per-instance skip).
export function openScheduleOverrideModal(schedule) {
    window.overrideScheduleId = schedule.id || schedule.blocklistId;

    const blocklist = state.appData.blocklists.find(bl => bl.id === schedule.blocklistId);
    if (!blocklist) return;

    const difficulty = blocklist.overrideDifficulty || { type: 'random-words', count: DEFAULT_OVERRIDE_WORDS };
    state.overrideBlockId = null;

    // A Flexible schedule sitting between its blocks stops without typing; the
    // unlock duration still applies so it comes back on its own. The challenge
    // stack is hidden by #override-modal.override-frictionless in CSS and the
    // controller clears both inputs so nothing stale can be submitted.
    const frictionless = canEditScheduleBetweenBlocks(schedule);
    populateOverrideConfirmModalContent(blocklist);
    initializeOverrideModalChallenge(difficulty, { skipChallenge: frictionless });
}

// Something in the When to block section changed: redraw the calendar preview
// for the draft, keep the Always-on row honest, and let the editor refresh its
// summary line and Save / Discard footer.
export function handleTimeChange() {
    document.querySelectorAll('.calendar-block.preview, .calendar-block.active-schedule').forEach(el => el.remove());
    renderScheduleAlwaysOnRow();
    refreshCalendarPreviews();
    notifyEditorChanged();
    updateWindowHeight();
}

// Re-draw the in-flight schedule preview after renderWeekBlocks() clears day
// tracks (window focus, colour change, calendar rebuild).
export function refreshCalendarPreviews() {
    if (!state.selectedBlocklistId || isEditorInCreateModal()) return;
    if (getWhenToBlockKind() === 'manual') return;
    renderSchedulePreview();
}

// Pointer-based drag session for calendar preview blocks (mouse + touch on iPad).
export function bindPointerDragSession(element, { onStart, onMove, onEnd }) {
    element.addEventListener('pointerdown', (e) => {
        if (!e.isPrimary || e.button !== 0) return;
        if (onStart(e) === false) return;

        const captureEl = e.currentTarget;
        try {
            captureEl.setPointerCapture?.(e.pointerId);
        } catch { /* ignore */ }

        e.preventDefault();

        const onPointerMove = (moveEvent) => {
            if (moveEvent.pointerId !== e.pointerId) return;
            moveEvent.preventDefault();
            onMove(moveEvent);
        };

        const endSession = (endEvent) => {
            if (endEvent.pointerId !== e.pointerId) return;
            document.removeEventListener('pointermove', onPointerMove);
            document.removeEventListener('pointerup', endSession);
            document.removeEventListener('pointercancel', endSession);
            try {
                if (captureEl.hasPointerCapture?.(e.pointerId)) {
                    captureEl.releasePointerCapture(e.pointerId);
                }
            } catch { /* ignore */ }
            onEnd(endEvent);
        };

        document.addEventListener('pointermove', onPointerMove);
        document.addEventListener('pointerup', endSession);
        document.addEventListener('pointercancel', endSession);
    });
}

// Preview the draft segments of the selected space on the calendar. Segments
// that already exist on the saved schedule are drawn by
// renderScheduledCalendarBlocks, so only the ones that differ are previewed.
export function renderSchedulePreview() {
    if (!state.selectedBlocklistId) return;

    const blocklist = state.appData.blocklists.find(bl => bl.id === state.selectedBlocklistId);
    if (!blocklist) return;

    const committed = getSelectedSchedule()?.segments || [];
    (state.scheduleSegments || []).forEach((segment, segmentIndex) => {
        if (committed.some(seg => areSegmentsEqual(seg, segment))) return;
        (segment.days || []).forEach(dayIndex => {
            renderPreviewSegmentOnWeekday(blocklist, segment, segmentIndex, dayIndex);
        });
    });

    layoutOverlappingBlocks();
}

// Build a preview block element for a schedule segment on a specific weekday.
// Overnight segments split: head from start..24:00 on this weekday, tail from 00:00..end
// on the next weekday (wrapping Sun → Mon).
export function renderPreviewSegmentOnWeekday(blocklist, segment, segmentIndex, dayIndex) {
    const track = document.querySelector(`.day-track[data-day-index="${dayIndex}"]`);
    if (!track) return;

    const startMinutes = segment.startHour * 60 + segment.startMinute;
    const endMinutes = segment.endHour * 60 + segment.endMinute;
    const isOvernight = endMinutes <= startMinutes;

    const startTimeStr = `${String(segment.startHour).padStart(2, '0')}:${String(segment.startMinute).padStart(2, '0')}`;
    const endTimeStr = `${String(segment.endHour).padStart(2, '0')}:${String(segment.endMinute).padStart(2, '0')}`;

    if (isOvernight) {
        const left1 = (startMinutes / 1440) * 100;
        const width1 = Math.max(0.5, ((1440 - startMinutes) / 1440) * 100);
        track.appendChild(buildPreviewBlockElement({
            blocklist, segmentIndex, dayIndex,
            leftPct: left1, widthPct: width1,
            startTimeStr, endTimeStr,
            isContinuation: false
        }));

        const nextDayIndex = (dayIndex + 1) % 7;
        const nextTrack = document.querySelector(`.day-track[data-day-index="${nextDayIndex}"]`);
        if (nextTrack) {
            const width2 = Math.max(0.5, (endMinutes / 1440) * 100);
            nextTrack.appendChild(buildPreviewBlockElement({
                blocklist, segmentIndex, dayIndex: nextDayIndex,
                leftPct: 0, widthPct: width2,
                startTimeStr, endTimeStr,
                isContinuation: true
            }));
        }
    } else {
        const left = (startMinutes / 1440) * 100;
        const width = Math.max(0.5, ((endMinutes - startMinutes) / 1440) * 100);
        track.appendChild(buildPreviewBlockElement({
            blocklist, segmentIndex, dayIndex,
            leftPct: left, widthPct: width,
            startTimeStr, endTimeStr,
            isContinuation: false
        }));
    }
}

// Construct a single preview block element for one weekday slot. Drag/resize handlers are
// only attached to the head element (not the overnight tail) so that a drag operates on
// the original anchor weekday.
export function buildPreviewBlockElement({ blocklist, segmentIndex, dayIndex, leftPct, widthPct, startTimeStr, endTimeStr, isContinuation }) {
    const previewEl = document.createElement('div');
    previewEl.className = `calendar-block preview interactive${isContinuation ? ' overnight-continuation' : ''}`;
    previewEl.style.left = `${leftPct}%`;
    previewEl.style.width = `${widthPct}%`;
    previewEl.dataset.previewGroupId = `preview-segment-${segmentIndex}`;
    previewEl.dataset.segmentIndex = segmentIndex;
    previewEl.dataset.dayIndex = dayIndex;
    if (isContinuation) previewEl.dataset.continuation = '1';

    if (blocklist.color) {
        previewEl.style.background = blocklist.color;
        previewEl.style.color = getContrastTextColor(blocklist.color);
    }

    // Resize handles run vertically along the start/end edges. Continuation (tail) blocks
    // don't get handles — the user adjusts the segment by dragging the head block.
    const resizeHandles = !isContinuation ? `
        <div class="resize-handle resize-handle-start" data-handle="start" title="Drag to change start time"></div>
        <div class="resize-handle resize-handle-end" data-handle="end" title="Drag to change end time"></div>
    ` : '';

    previewEl.innerHTML = `
        ${resizeHandles}
        <span class="block-emoji">${blocklist.emoji || '🚫'}</span>
        <span class="block-label">${escapeHtml(blocklist.name)}</span>
        <span class="block-time">${startTimeStr} - ${endTimeStr}</span>
    `;

    if (!isContinuation) {
        const track = document.querySelector(`.day-track[data-day-index="${dayIndex}"]`);
        if (track) attachPreviewBlockDragHandlers(previewEl, segmentIndex, track);
    }

    return previewEl;
}

// Attach drag and resize handlers to a preview block.
//
// In the row-based layout time flows horizontally and days stack vertically:
//   - dragging the body of the block: horizontal motion changes start/end time, vertical
//     motion (cursor over a different row) changes the day(s) of the segment.
//   - dragging the .resize-handle-start: adjusts start time (left edge).
//   - dragging the .resize-handle-end: adjusts end time (right edge).
export function attachPreviewBlockDragHandlers(previewEl, segmentIndex, track) {
    let isDragging = false;
    let isResizing = false;
    let resizeHandle = null;
    let startX = 0;
    let startLeftPct = 0;
    let startWidthPct = 0;
    let startDayIndex = null;
    let currentHoverTrack = track;
    let clickOffsetY = 0; // Offset from row center where user clicked (helps day-boundary detection)
    const snapMinutes = 15;
    const minDurationMinutes = 15;

    function getDayIndexFromTrack(trackEl) {
        if (!trackEl) return null;
        const raw = trackEl.dataset.dayIndex;
        if (raw === undefined || raw === null || raw === '') return null;
        const idx = parseInt(raw, 10);
        return Number.isInteger(idx) && idx >= 0 && idx <= 6 ? idx : null;
    }

    startDayIndex = getDayIndexFromTrack(track);

    function snapToInterval(minutes) {
        return snapMinutesToInterval(minutes, snapMinutes);
    }

    function minutesToTime(totalMinutes) {
        const clamped = clampSameDayMinutes(totalMinutes);
        return {
            hours: Math.floor(clamped / 60),
            minutes: clamped % 60,
        };
    }

    function updateSegmentTimesAndDays(newStartMinutes, newEndMinutes, dayShift = 0) {
        if (newEndMinutes - newStartMinutes < minDurationMinutes) return;

        const startTime = minutesToTime(newStartMinutes);
        const endTime = minutesToTime(newEndMinutes);

        state.scheduleSegments[segmentIndex].startHour = startTime.hours;
        state.scheduleSegments[segmentIndex].startMinute = startTime.minutes;
        state.scheduleSegments[segmentIndex].endHour = endTime.hours;
        state.scheduleSegments[segmentIndex].endMinute = endTime.minutes;

        if (dayShift !== 0) {
            const segment = state.scheduleSegments[segmentIndex];
            const oldDays = segment.days || [];
            const newDays = oldDays.map(d => {
                let newDay = d + dayShift;
                if (newDay < 0) newDay += 7;
                if (newDay > 6) newDay -= 7;
                return newDay;
            });
            segment.days = newDays;
            updateDayToggleUI(segmentIndex);
        }

        updateTimePickerUI(segmentIndex);

        document.querySelectorAll('.calendar-block.preview').forEach(el => el.remove());
        renderSchedulePreview();
    }

    function updateTimePickerUI(index) {
        const segment = state.scheduleSegments[index];
        const startHourEl = document.querySelector(`[data-target="schedule-start-${index}"][data-type="hour"]`);
        const startMinEl = document.querySelector(`[data-target="schedule-start-${index}"][data-type="minute"]`);
        const endHourEl = document.querySelector(`[data-target="schedule-end-${index}"][data-type="hour"]`);
        const endMinEl = document.querySelector(`[data-target="schedule-end-${index}"][data-type="minute"]`);

        if (startHourEl && document.activeElement !== startHourEl) {
            startHourEl.value = pad(segment.startHour);
        }
        if (startMinEl && document.activeElement !== startMinEl) {
            startMinEl.value = pad(segment.startMinute);
        }
        if (endHourEl && document.activeElement !== endHourEl) {
            endHourEl.value = pad(segment.endHour);
        }
        if (endMinEl && document.activeElement !== endMinEl) {
            endMinEl.value = pad(segment.endMinute);
        }
    }

    function updateDayToggleUI(index) {
        const segment = state.scheduleSegments[index];
        const days = segment.days || [];
        const segmentContainer = document.querySelector(`.schedule-segment[data-segment-index="${index}"]`);
        if (!segmentContainer) return;

        const dayButtons = segmentContainer.querySelectorAll('.segment-day-toggle');
        dayButtons.forEach(btn => {
            const dayIndex = parseInt(btn.dataset.day);
            btn.classList.toggle('active', days.includes(dayIndex));
        });
    }

    // Cursor hover hint on resize handles (pointer events work for mouse; touch skips hover)
    previewEl.querySelectorAll('.resize-handle').forEach(handle => {
        handle.addEventListener('pointerenter', () => previewEl.classList.add('resize-hover'));
        handle.addEventListener('pointerleave', () => previewEl.classList.remove('resize-hover'));
    });

    // Recompute "HH:MM - HH:MM" from the head's current left%/width% and write it onto
    // every preview block belonging to this segment (head + overnight tails). Matches the
    // formula used on mouseup so what the user sees mid-drag is what gets committed.
    function updateLiveTimeText() {
        const headBlocks = getHeadPreviewBlocks();
        if (headBlocks.length === 0) return;
        const head = headBlocks[0];
        const leftPct = parseFloat(head.style.left) || 0;
        const widthPct = parseFloat(head.style.width) || 0;
        const startMins = (leftPct / 100) * 1440;
        const endMins = ((leftPct + widthPct) / 100) * 1440;
        const text = `${formatMinutesAsHHMM(startMins)} - ${formatMinutesAsHHMM(endMins)}`;
        document.querySelectorAll(
            `.calendar-block.preview[data-segment-index="${segmentIndex}"] .block-time`
        ).forEach(el => { el.textContent = text; });
    }

    bindPointerDragSession(previewEl, {
        onStart(e) {
            const handle = e.target.closest('.resize-handle');
            if (handle) {
                isResizing = true;
                resizeHandle = handle.dataset.handle;
                previewEl.classList.add('resizing');
                document.body.style.cursor = 'ew-resize';
            } else {
                isDragging = true;
                previewEl.classList.add('dragging');
                document.body.style.cursor = 'grabbing';
            }

            startX = e.clientX;
            startLeftPct = parseFloat(previewEl.style.left) || 0;
            startWidthPct = parseFloat(previewEl.style.width) || 0;
            currentHoverTrack = track;

            const trackRect = track.getBoundingClientRect();
            const trackCenterY = trackRect.top + trackRect.height / 2;
            clickOffsetY = e.clientY - trackCenterY;
        },
        onMove: handlePointerMove,
        onEnd: handlePointerUp
    });

    // Only "head" preview blocks (not overnight tails) are manipulated during a drag —
    // tails are redrawn from the segment's new times on mouseup via renderSchedulePreview.
    function getHeadPreviewBlocks() {
        return document.querySelectorAll(
            `.calendar-block.preview[data-segment-index="${segmentIndex}"]:not([data-continuation])`
        );
    }

    function handlePointerMove(e) {
        const trackRect = track.getBoundingClientRect();
        if (trackRect.width <= 0) return;

        const deltaX = e.clientX - startX;
        const deltaPct = (deltaX / trackRect.width) * 100;
        const headBlocks = getHeadPreviewBlocks();

        if (isDragging) {
            // Move horizontally — clamp so the block stays within [0, 100]%
            const maxLeftPct = 100 - startWidthPct;
            const newLeftPct = Math.max(0, Math.min(maxLeftPct, startLeftPct + deltaPct));

            headBlocks.forEach(block => {
                block.style.left = `${newLeftPct}%`;
                block.classList.add('dragging');
            });

            // Move vertically (across day rows)
            const allTracks = Array.from(document.querySelectorAll('.day-track'));
            const effectiveY = e.clientY - clickOffsetY;
            let targetTrackIndex = -1;
            for (let i = 0; i < allTracks.length; i++) {
                const rect = allTracks[i].getBoundingClientRect();
                if (effectiveY >= rect.top && effectiveY <= rect.bottom) {
                    targetTrackIndex = i;
                    currentHoverTrack = allTracks[i];
                    break;
                }
            }

            if (targetTrackIndex >= 0) {
                const originalTrackIndex = allTracks.indexOf(track);
                const dayShiftDuringDrag = targetTrackIndex - originalTrackIndex;

                headBlocks.forEach(block => {
                    if (!block.dataset.originalTrackIndex) {
                        block.dataset.originalTrackIndex = allTracks.indexOf(block.parentElement);
                    }
                    const blockOriginalIndex = parseInt(block.dataset.originalTrackIndex);
                    const newTrackIndex = blockOriginalIndex + dayShiftDuringDrag;
                    if (newTrackIndex >= 0 && newTrackIndex < allTracks.length) {
                        if (allTracks[newTrackIndex] !== block.parentElement) {
                            allTracks[newTrackIndex].appendChild(block);
                        }
                    }
                });
            }
        } else if (isResizing) {
            if (resizeHandle === 'start') {
                const newLeftPct = Math.max(0, startLeftPct + deltaPct);
                const newWidthPct = startWidthPct - (newLeftPct - startLeftPct);
                if (newWidthPct >= 0.5) {
                    headBlocks.forEach(block => {
                        block.style.left = `${newLeftPct}%`;
                        block.style.width = `${newWidthPct}%`;
                    });
                }
            } else if (resizeHandle === 'end') {
                const maxEndPct = (MAX_SAME_DAY_END_MINUTES / MINUTES_PER_DAY) * 100;
                const maxWidthPct = Math.max(0.5, maxEndPct - startLeftPct);
                const newWidthPct = Math.max(0.5, Math.min(maxWidthPct, startWidthPct + deltaPct));
                headBlocks.forEach(block => {
                    block.style.width = `${newWidthPct}%`;
                });
            }
        }

        updateLiveTimeText();
    }

    function handlePointerUp() {
        getHeadPreviewBlocks().forEach(block => {
            block.classList.remove('dragging');
            block.classList.remove('resizing');
            delete block.dataset.originalTrackIndex;
        });
        document.body.style.cursor = '';

        if (isDragging || isResizing) {
            const finalLeftPct = parseFloat(previewEl.style.left) || 0;
            const finalWidthPct = parseFloat(previewEl.style.width) || 0;

            const newStartMinutes = snapToInterval((finalLeftPct / 100) * 1440);
            const newEndMinutes = snapToInterval(((finalLeftPct + finalWidthPct) / 100) * 1440);

            let dayShift = 0;
            if (isDragging && currentHoverTrack !== track) {
                const newDayIndex = getDayIndexFromTrack(currentHoverTrack);
                if (newDayIndex !== null && startDayIndex !== null) {
                    dayShift = newDayIndex - startDayIndex;
                }
            }

            updateSegmentTimesAndDays(newStartMinutes, newEndMinutes, dayShift);
        }

        isDragging = false;
        isResizing = false;
        resizeHandle = null;
    }
}

function usesMobilePhoneEnterSchedulerModal() {
    return document.body.classList.contains('mobile-phone-home');
}

/**
 * Full-screen enter sheet: mobile phones always; desktop and iPad when the grid
 * is single-column (≤718px, effective width on a zoomed iPad).
 */
export function usesEnterSchedulerSheet() {
    if (usesMobilePhoneEnterSchedulerModal()) return true;
    // iPad narrower than two columns (split view, zoom) uses the sheet too.
    if (document.body.classList.contains('ios')) return document.body.classList.contains('ui-zoom-tier-stack');
    if (
        document.body.classList.contains('ios')
        || document.body.classList.contains('handset-device')
    ) {
        return false;
    }
    return usesStackSettingsPlacement();
}

export function isMobilePhoneDevice() {
    return usesMobilePhoneEnterSchedulerModal();
}

// Keep the old export name for callers outside the main render path.
export function isIOSPhoneDevice() {
    return isMobilePhoneDevice();
}

/** Selected border + entering chip on the card; never while enter lives in a full-screen sheet. */
export function isBlocklistCardVisuallySelected(blocklistId) {
    if (usesEnterSchedulerSheet()) return false;
    return blocklistId === state.selectedBlocklistId;
}

export function isEnterSchedulerModalOpen() {
    return usesEnterSchedulerSheet()
        && document.body.classList.contains('enter-scheduler-modal-open');
}

/** Live enter-tab root — modal sheet when sheet mode is active, inline scheduler elsewhere. */
export function getLiveTimePickerContainer() {
    const inModal = document.querySelector('#enter-scheduler-modal .mobile-modal-scroll-body #time-picker-container');
    if (inModal) return inModal;
    return document.querySelector('#scheduler-section .scheduler-content #time-picker-container');
}

function getEnterSchedulerModal() {
    return document.getElementById('enter-scheduler-modal');
}

function getTimePickerHome() {
    return document.querySelector('#scheduler-section .scheduler-content');
}

function syncEnterSchedulerModalTitle(blocklist) {
    const titleEl = document.getElementById('enter-scheduler-modal-title');
    if (!titleEl || !blocklist) return;
    setSpaceTitle(titleEl, tSettingsFmt('editSpaceTitleFmt', { space: formatSpaceTitleLabel(blocklist) }), blocklist.name);
}

function ensureEnterSchedulerModalChrome() {
    const modal = getEnterSchedulerModal();
    const content = modal?.querySelector('.modal-content');
    const titleSource = content?.querySelector('h3');
    if (!modal || !content || !titleSource) return null;

    modal.classList.add('mobile-fullscreen-modal');
    titleSource.classList.add('mobile-modal-title-source');

    let header = content.querySelector('.mobile-modal-header');
    if (!header) {
        header = document.createElement('div');
        header.className = 'mobile-modal-header';

        const backButton = document.createElement('button');
        backButton.type = 'button';
        backButton.className = 'mobile-modal-back-btn';
        backButton.setAttribute('aria-label', 'Back');
        backButton.innerHTML = `
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M15 18l-6-6 6-6"></path>
            </svg>
        `;
        backButton.addEventListener('click', () => {
            const dismissButton = modal.querySelector('#cancel-enter-scheduler-btn');
            if (dismissButton) dismissButton.click();
            else deselectBlocklist();
        });

        const headerTitle = document.createElement('div');
        headerTitle.className = 'mobile-modal-header-title';
        const syncHeaderTitle = () => {
            const nextTitle = titleSource.textContent?.trim() || '';
            headerTitle.textContent = nextTitle;
            backButton.setAttribute('aria-label', nextTitle ? `Back from ${nextTitle}` : 'Back');
        };
        syncHeaderTitle();
        new MutationObserver(syncHeaderTitle).observe(titleSource, {
            childList: true,
            characterData: true,
            subtree: true,
        });

        header.append(backButton, headerTitle);
        content.prepend(header);
    }

    let scrollBody = content.querySelector('.mobile-modal-scroll-body');
    if (!scrollBody) {
        scrollBody = document.createElement('div');
        scrollBody.className = 'mobile-modal-scroll-body';
        while (header.nextSibling) {
            scrollBody.appendChild(header.nextSibling);
        }
        content.appendChild(scrollBody);
    }

    return scrollBody;
}

function openEnterSchedulerModal() {
    const modal = getEnterSchedulerModal();
    const home = getTimePickerHome();
    if (!modal || !home) return;

    // Desktop sheet must always paint as the mobile full-screen chrome (not a dialog).
    if (!usesMobilePhoneEnterSchedulerModal()) {
        document.body.classList.add('desktop-compact-layout', 'enter-scheduler-sheet-layout');
    }

    const scrollBody = ensureEnterSchedulerModalChrome();
    const timePicker = getLiveTimePickerContainer();
    if (!scrollBody || !timePicker) return;

    if (timePicker.parentElement !== scrollBody) {
        scrollBody.appendChild(timePicker);
    }
    // The sheet's title bar already names the screen, so Duplicate / Delete
    // join it instead of taking a row of their own above the form.
    const actions = document.querySelector('#editor-panel-header .editor-panel-actions');
    const header = modal.querySelector('.mobile-modal-header');
    if (actions && header) {
        header.appendChild(actions);
        header.classList.add('mobile-modal-header--with-actions');
    }
    modal.classList.remove('hidden');
    document.body.classList.add('enter-scheduler-modal-open');
    resetModalScrollPosition(modal);
}

function closeEnterSchedulerModal() {
    const modal = getEnterSchedulerModal();
    const timePicker = getLiveTimePickerContainer();
    const home = getTimePickerHome();
    if (!modal || !timePicker || !home) return;

    if (timePicker.parentElement !== home) {
        home.appendChild(timePicker);
    }
    const header = modal.querySelector('.mobile-modal-header');
    const actions = header?.querySelector('.editor-panel-actions');
    if (actions) {
        document.getElementById('editor-panel-header')?.appendChild(actions);
        header.classList.remove('mobile-modal-header--with-actions');
    }
    modal.classList.add('hidden');
    document.body.classList.remove('enter-scheduler-modal-open');
}

function syncEnterSchedulerModal(blocklist, { openEnterUi = false } = {}) {
    if (!usesEnterSchedulerSheet()) {
        if (document.body.classList.contains('enter-scheduler-modal-open')) {
            closeEnterSchedulerModal();
        }
        return;
    }
    if (state.selectedBlocklistId && blocklist && openEnterUi) {
        syncEnterSchedulerModalTitle(blocklist);
        openEnterSchedulerModal();
    } else {
        closeEnterSchedulerModal();
    }
}

/** Keep desktop single-column on the same sheet/modal path as iPhone when crossing 718px. */
let lastEnterSchedulerSheetMode = null;
export function syncEnterSchedulerSheetLayout() {
    const sheet = usesEnterSchedulerSheet();
    // Desktop-only body class: list-only home + fullscreen enter/settings/create.
    document.body.classList.toggle(
        'desktop-compact-layout',
        sheet && !usesMobilePhoneEnterSchedulerModal(),
    );
    // Legacy alias kept for any interim selectors.
    document.body.classList.toggle(
        'enter-scheduler-sheet-layout',
        sheet && !usesMobilePhoneEnterSchedulerModal(),
    );

    const changed = lastEnterSchedulerSheetMode !== null && lastEnterSchedulerSheetMode !== sheet;
    lastEnterSchedulerSheetMode = sheet;

    if (!sheet) {
        if (document.body.classList.contains('enter-scheduler-modal-open')) {
            closeEnterSchedulerModal();
        }
        if (changed) renderBlocklists();
        return;
    }

    if (changed) {
        renderBlocklists();
        // Not behind the pause dialog: closing it should land on the list, not the editor.
        if (state.selectedBlocklistId && document.getElementById('override-modal')?.classList.contains('hidden')) {
            const blocklist = state.appData.blocklists.find((bl) => bl.id === state.selectedBlocklistId);
            if (blocklist) {
                syncEnterSchedulerModalTitle(blocklist);
                openEnterSchedulerModal();
            }
        }
    }
}

/** Start-a-block heading + Now/Schedule tabs — only meaningful once a blocklist is chosen. */
export function syncSchedulerChromeVisibility() {
    const gridTopRow = document.querySelector('.grid-top-row');
    const hasLists = (state.appData.blocklists?.length || 0) > 0;
    const show = hasLists && !!state.selectedBlocklistId;
    if (gridTopRow) gridTopRow.classList.toggle('grid-top-row--blocklist-selected', show);
    bindUiZoomLayoutObserver();
    scheduleUiZoomResponsiveLayout();
}

/** Re-sync the hidden dropdown and scheduler chrome from a focus-space id.
 *  Use after render() when pause/stop/start may have rebuilt the <select>. */
export function refreshSelectedBlocklistUi(blocklistId = state.selectedBlocklistId) {
    if (!blocklistId) return;
    if (!state.appData.blocklists.some((bl) => bl.id === blocklistId)) return;
    state.selectedBlocklistId = blocklistId;
    const blocklistSelect = document.getElementById('blocklist-select');
    if (!blocklistSelect) return;
    blocklistSelect.value = blocklistId;
    handleBlocklistSelect({ target: blocklistSelect });
}

// Handle blocklist selection: the panel shows the editor for the selected
// space. Re-selecting the space already loaded only refreshes its lock state,
// so in-flight edits survive a pause / stop; selecting another space drops them.
// Enter sheet (iPhone, or desktop ≤718px) only opens when openEnterUi is true.
export function handleBlocklistSelect(e, { openEnterUi = false } = {}) {
    if (state.suppressBlocklistSelectChange) return;
    const newBlocklistId = e.target.value || null;

    state.selectedBlocklistId = newBlocklistId;
    if (newBlocklistId) state.userExplicitlyDeselected = false;

    const timePicker = document.getElementById('time-picker-container');
    const passwordHint = document.getElementById('password-hint');
    const selectedBlocklist = state.selectedBlocklistId
        ? state.appData.blocklists.find((bl) => bl.id === state.selectedBlocklistId) || null
        : null;

    if (selectedBlocklist) {
        timePicker?.classList.remove('hidden');
        if (passwordHint) passwordHint.classList.remove('hidden');
        // While the create modal borrows the editor, leave it alone; closing the
        // modal repopulates it for the selection.
        if (!isEditorInCreateModal()) {
            if (state.editingBlocklistId === selectedBlocklist.id) {
                resyncEditorLockState(selectedBlocklist);
            } else {
                populateFocusSpaceEditor(selectedBlocklist);
            }
        }
    } else {
        timePicker?.classList.add('hidden');
        if (passwordHint) passwordHint.classList.add('hidden');
        if (!isEditorInCreateModal()) state.editingBlocklistId = null;
    }

    syncSchedulerChromeVisibility();

    // Update visual selection state on blocklist cards
    renderBlocklists();

    handleTimeChange(); // Calendar preview + editor footer

    syncEnterSchedulerModal(selectedBlocklist, { openEnterUi });

    // Wait for DOM reflow to capture the correct height after showing/hiding elements
    setTimeout(() => {
        updateWindowHeight();
    }, 50);
}

// Deselect current blocklist (same behavior as clicking on background).
// Used by click-outside handler and ESC key.
export function deselectBlocklist() {
    if (!state.selectedBlocklistId) return;
    state.userExplicitlyDeselected = true;
    state.selectedBlocklistId = null;
    const blocklistSelect = document.getElementById('blocklist-select');
    blocklistSelect.value = '';
    handleBlocklistSelect({ target: blocklistSelect });
}

/**
 * Turn a Manual space on: create its block and enforce it. No
 * confirmation step — the effort barrier is on the way out, not in. Returns
 * true on success; failures alert and leave the data untouched.
 */
export function startManualBlock(blocklistId) {
    return runIOSOperation(() => applyManualStart(blocklistId));
}

async function applyManualStart(blocklistId) {
    const blocklist = state.appData.blocklists.find(bl => bl.id === blocklistId);
    if (!blocklist) return false;

    if (!ensureIOSBlocklistSelectionReady(blocklist, 'starting this block')) return false;
    if (!await ensureIOSAllowlistStartable(blocklist)) return false;

    const startTime = Date.now();
    const allow = !state.isIOS && isAllowlistBlocklist(blocklist);
    const block = {
        id: generateId(),
        blocklistId,
        startTime,
        endTime: allow ? allowDeadline(state.appData, startTime) : ALWAYS_ON_END_TIME,
        isAlwaysOn: !allow,
    };

    if (state.isIOS) {
        if (!state.screentimeAuthorized) {
            const authResult = await requestScreentimeAuth();
            if (!authResult.granted) {
                if (authResult.status === 'denied') {
                    alert('Screen Time authorization was denied. Please go to Settings > Screen Time > Digital Habits: Blocker and enable access.');
                } else if (authResult.error) {
                    alert('Screen Time authorization failed: ' + authResult.error);
                } else {
                    alert('Screen Time authorization is required to block websites. Please try again.');
                }
                updateOnboardingVisibility();
                return false;
            }
            updateOnboardingVisibility();
        }
        // Record the block only once Screen Time enforces it.
        const result = await applyBlockingState({ activeBlocks: [...state.appData.activeBlocks, block] });
        if (!result.success) {
            alert('Could not start block: ' + (result.error || 'Unknown error'));
            return false;
        }
    }

    // Desktop backends pick up the block from the saved app data.
    state.appData.activeBlocks.push(block);
    state.activatedBlockIds.add(block.id);
    try {
        await saveData();
    } catch (error) {
        if (!state.isIOS) throw error;
        state.appData.activeBlocks = state.appData.activeBlocks.filter(b => b.id !== block.id);
        state.activatedBlockIds.delete(block.id);
        await applyBlockingState();
        alert('Could not start block: ' + (error?.message || String(error)));
        return false;
    }
    await updateBlockedApps();
    render();
    refreshSelectedBlocklistUi();
    return true;
}

export function applyModalBlocklistTint(hexColor) {
    const modal = document.getElementById('focus-space-editor');
    if (!modal) return;
    if (typeof hexColor === 'string' && hexColor.startsWith('#')) {
        modal.style.setProperty('--blocklist-tint', hexColor);
        modal.style.setProperty('--blocklist-tag-text', getContrastTextColor(hexColor));
    } else {
        modal.style.removeProperty('--blocklist-tint');
        modal.style.removeProperty('--blocklist-tag-text');
    }
}

/**
 * Swap the modal's locked-item sets without touching what the user has typed
 * into it. setModalData rebuilds the working lists from saved data, which is
 * right when the modal opens and wrong when we re-sync an already-open modal:
 * an item added before hitting Pause would vanish with no message.
 */
function applyModalLockedItems(lockedWebsitesList, lockedAppsList) {
    window.lockedWebsites = lockedWebsitesList;
    window.lockedApps = lockedAppsList;
    window.renderModalTags?.();
}

/**
 * @param {object|null} blocklist
 * @param {number} now
 * @param {{ preserveModalItems?: boolean }} options - set when re-syncing a
 *   modal that is already open, so in-progress edits survive the refresh.
 */
export function syncBlocklistEditFrictionUi(blocklist, now = Date.now(), { preserveModalItems = false } = {}) {
    const isActive = isBlocklistEditFrictionRequired(blocklist?.id, now);
    // Challenge method stays locked; word count may increase.
    const overrideInputs = [
        document.getElementById('override-type'),
        document.getElementById('override-count'),
        document.getElementById('custom-override-text'),
    ];
    const overrideTypeSelect = document.getElementById('override-type');
    const overrideCountInput = document.getElementById('override-count');
    const overrideCountWrapperEl = document.getElementById('override-count-wrapper');
    const overrideMethodRowEl = document.getElementById('override-method-row');
    const overrideTimeEstimateEl = document.getElementById('override-count-time-estimate');
    // Running allow mode: no additions; removals allowed except the last item (iOS picker checks its own).
    const allowRunning = isActive && isAllowlistBlocklist(blocklist);
    window.lockLastItems = allowRunning;
    ['modal-website-input', 'modal-add-website-btn', 'modal-import-websites-btn', 'modal-app-input', ...(state.isIOS ? [] : ['modal-browse-apps-btn'])].forEach((id) => {
        const el = document.getElementById(id);
        if (el) el.disabled = allowRunning;
    });

    if (isActive) {
        overrideInputs.forEach(el => { if (el) el.disabled = true; });
        overrideTypeSelect?.classList.add('form-select-disabled');
        overrideCountInput?.classList.add('form-input-disabled');
        overrideTimeEstimateEl?.classList.add('time-estimate-disabled');
        overrideMethodRowEl?.classList.add('blocklist-active-locked');
        overrideCountWrapperEl?.classList.add('blocklist-active-locked');
        if (normalizeOverrideType(blocklist.overrideDifficulty?.type) === 'random-words') {
            overrideCountInput.disabled = false;
            overrideCountInput.min = String(normalizeOverrideCount(blocklist.overrideDifficulty?.count, 'random-words'));
            overrideCountInput.classList.remove('form-input-disabled');
            overrideCountWrapperEl?.classList.remove('blocklist-active-locked');
            overrideTimeEstimateEl?.classList.remove('time-estimate-disabled');
        }

        const lockedWebsites = allowRunning ? [] : blocklist.websites || [];
        const lockedApps = allowRunning ? [] : getBlocklistModalLockedApps(blocklist);
        // Allow mode resets to saved items, so an unsaved addition can't be saved after the start.
        if (preserveModalItems && !allowRunning) {
            applyModalLockedItems(lockedWebsites, lockedApps);
        } else {
            window.setModalData?.(
                blocklist.websites || [],
                getBlocklistRegularApps(blocklist),
                getBlocklistIOSScreenTimeSelection(blocklist),
                lockedWebsites,
                lockedApps
            );
        }
        return;
    }

    overrideInputs.forEach(el => { if (el) el.disabled = false; });
    if (overrideCountInput) overrideCountInput.min = String(getMinOverrideCountForType('random-words'));
    overrideTypeSelect?.classList.remove('form-select-disabled');
    overrideCountInput?.classList.remove('form-input-disabled');
    overrideTimeEstimateEl?.classList.remove('time-estimate-disabled');
    overrideMethodRowEl?.classList.remove('blocklist-active-locked');
    overrideCountWrapperEl?.classList.remove('blocklist-active-locked');

    if (preserveModalItems) {
        applyModalLockedItems([], []);
    } else {
        window.setModalData?.(
            blocklist?.websites || [],
            getBlocklistRegularApps(blocklist),
            getBlocklistIOSScreenTimeSelection(blocklist),
            [],
            []
        );
    }
}

/**
 * Clear the per-form transient state (undo stack, last-value trackers) before
 * the editor is (re)populated.
 */
export function resetBlocklistFormState() {
    state.blocklistModalUndoStack.length = 0;
    state.blocklistModalApplyingUndo = false;
    state.lastBlocklistNameValue = '';
    state.lastOverrideCountValue = '';
    state.lastCustomOverrideTextValue = '';
    state.lastOverrideTypeValue = '';

    // Revert the "show names on card" live preview of whatever was loaded before.
    if (state.blocklistModalPreviewSnapshot?.id) {
        const bl = state.appData.blocklists.find(b => b.id === state.blocklistModalPreviewSnapshot.id);
        if (bl && bl.showItemDetails !== state.blocklistModalPreviewSnapshot.showItemDetails) {
            bl.showItemDetails = state.blocklistModalPreviewSnapshot.showItemDetails;
            renderWeekBlocks();
            renderBlocklists();
        }
    }
    state.blocklistModalPreviewSnapshot = null;

    const importMenu = document.getElementById('websites-import-menu');
    const importBtn = document.getElementById('modal-import-websites-btn');
    if (importMenu) {
        importMenu.classList.add('hidden');
        resetWebsitesImportMenuPosition();
    }
    if (importBtn) importBtn.setAttribute('aria-expanded', 'false');
}

/**
 * Fill the name / stop-method / emoji / colour / items / "show names" fields
 * from `blocklist` (null = blank form for a new space). The When to block part
 * is populated by focus-space-editor.
 */
export function populateBlocklistFormFields(blocklist) {
    if (blocklist) {
        state.blocklistModalPreviewSnapshot = { id: blocklist.id, showItemDetails: blocklist.showItemDetails };
    }

    const modalName = truncateBlocklistName(blocklist?.name || '');
    document.getElementById('blocklist-name').value = modalName;
    document.getElementById('blocklist-name').classList.remove('input-error');
    state.lastBlocklistNameValue = modalName;

    const normalizedDifficulty = cloneOverrideDifficulty(blocklist?.overrideDifficulty);
    const overrideCountField = document.getElementById('override-count');
    const customTextArea = document.getElementById('custom-override-text');
    document.getElementById('override-type').value = normalizedDifficulty.type;
    overrideCountField.min = String(getMinOverrideCountForType('random-words'));
    // Max before value: a range input clamps its value to the current max.
    overrideCountField.max = String(getOverrideWordsSliderMax({ currentCount: normalizedDifficulty.count }));
    overrideCountField.value = String(normalizedDifficulty.count);
    customTextArea.value = normalizedDifficulty.customText || '';
    customTextArea.classList.remove('input-error');
    document.getElementById('custom-override-text-error')?.classList.add('hidden');

    const type = normalizedDifficulty.type;
    applyOverrideTypeUi(type);
    customTextArea.maxLength = getMaxOverrideCountForType('custom');
    customTextArea.value = normalizeCustomOverrideText(customTextArea.value);
    state.lastOverrideCountValue = String(overrideCountField.value);
    state.lastCustomOverrideTextValue = customTextArea.value;
    state.lastOverrideTypeValue = document.getElementById('override-type').value;

    // Restore color swatch selection
    document.querySelectorAll('.color-swatch').forEach(s => s.classList.remove('selected'));

    let colorToSelect = blocklist?.color;

    // If creating a new blocklist (or no color set), find the first unused color
    if (!colorToSelect) {
        const usedColors = new Set(state.appData.blocklists.map(bl => bl.color));
        const swatches = Array.from(document.querySelectorAll('.color-swatch:not(.custom-swatch)'));
        const firstUnused = swatches.find(s => !usedColors.has(s.dataset.color));
        if (firstUnused) {
            colorToSelect = firstUnused.dataset.color;
        } else if (swatches.length > 0) {
            colorToSelect = swatches[0].dataset.color;
        } else {
            colorToSelect = '#B8D1DE';
        }
    }

    const matchingSwatch = document.querySelector(`.color-swatch[data-color="${colorToSelect}"]:not(.custom-swatch)`);
    if (matchingSwatch) {
        matchingSwatch.classList.add('selected');
    } else {
        const customSwatch = document.getElementById('custom-color-swatch');
        if (customSwatch) {
            customSwatch.style.background = colorToSelect;
            customSwatch.dataset.color = colorToSelect;
            customSwatch.classList.add('selected');
        }
    }

    // After the custom swatch has taken its colour: the ink is read off the
    // rendered background, so stamping earlier would use the previous one.
    syncColorSwatchInk();

    applyModalBlocklistTint(colorToSelect);

    // Restore emoji swatch selection
    document.querySelectorAll('.emoji-swatch').forEach(s => s.classList.remove('selected'));

    let emojiToSelect = blocklist?.emoji;
    if (!emojiToSelect) {
        const usedEmojis = new Set(state.appData.blocklists.map(bl => bl.emoji));
        const emojiSwatches = Array.from(document.querySelectorAll('.emoji-swatch:not(.custom-emoji-swatch)'));
        const firstUnused = emojiSwatches.find(s => !usedEmojis.has(s.dataset.emoji));
        if (firstUnused) {
            emojiToSelect = firstUnused.dataset.emoji;
        } else if (emojiSwatches.length > 0) {
            emojiToSelect = emojiSwatches[0].dataset.emoji;
        } else {
            emojiToSelect = '📱';
        }
    }

    const matchingEmoji = document.querySelector(`.emoji-swatch[data-emoji="${emojiToSelect}"]:not(.custom-emoji-swatch)`);
    if (matchingEmoji) {
        matchingEmoji.classList.add('selected');
    } else {
        const customEmojiSwatch = document.getElementById('custom-emoji-swatch');
        if (customEmojiSwatch) {
            customEmojiSwatch.innerHTML = emojiToSelect;
            customEmojiSwatch.dataset.emoji = emojiToSelect;
            customEmojiSwatch.classList.add('selected');
        }
    }

    syncBlocklistEditFrictionUi(blocklist);

    // "Show names on card" previews live on the card while editing; Discard reverts it.
    const showItemDetailsCheckbox = document.getElementById('show-item-details-checkbox');
    if (showItemDetailsCheckbox) {
        showItemDetailsCheckbox.checked = blocklist?.showItemDetails !== false;
        showItemDetailsCheckbox.onchange = () => {
            if (!state.editingBlocklistId) return;
            const bl = state.appData.blocklists.find(b => b.id === state.editingBlocklistId);
            if (!bl) return;
            bl.showItemDetails = showItemDetailsCheckbox.checked;
            renderBlocklists();
        };
    }
}

// Open the create modal. The editor node is borrowed from the panel and put
// back by closeBlocklistModal. Legacy callers that pass a blocklist get the
// panel instead: editing happens there now.
export function openBlocklistModal(blocklist = null, options = {}) {
    if (blocklist) {
        const dropdown = document.getElementById('blocklist-select');
        if (dropdown) {
            dropdown.value = blocklist.id;
            handleBlocklistSelect({ target: dropdown }, { openEnterUi: true });
        }
        return;
    }

    // Keep narrow-desktop sheet chrome in sync before showing create.
    syncEnterSchedulerSheetLayout();
    window.restoreBlocklistModalTagBridges?.();

    mountFocusSpaceEditor(document.getElementById('blocklist-modal-editor-slot'));
    populateFocusSpaceEditor(null, { mode: options.mode === 'allowlist' ? 'allowlist' : 'blocklist' });
    syncBlocklistCreateUi({ isCreate: true });

    const modal = document.getElementById('blocklist-modal');
    modal.classList.remove('hidden');
    resetModalScrollPosition(modal);
}

// Close the create modal and hand the editor back to the panel, showing the
// selected space again (or a blank, hidden panel when nothing is selected).
export function closeBlocklistModal() {
    resetBlocklistFormState();
    document.getElementById('blocklist-modal').classList.add('hidden');
    applyModalBlocklistTint(null);
    returnFocusSpaceEditorToPanel();

    const selected = state.selectedBlocklistId
        ? state.appData.blocklists.find(b => b.id === state.selectedBlocklistId) || null
        : null;
    if (selected) {
        populateFocusSpaceEditor(selected);
    } else {
        state.editingBlocklistId = null;
        document.getElementById('blocklist-name').value = '';
        window.setModalData?.([], [], null);
    }
    handleTimeChange();
}

/** Override / pause modal summary, e.g. "Blocks 3 websites (a.com, b.com, c.com)". */
export function formatBlocklistModalSummary(blocklist) {
    const websiteCount = blocklist.websites?.length || 0;
    const displayApps = getBlocklistDisplayApps(blocklist);
    const appCount = displayApps.length;
    const mode = tSettings(
        isAllowlistBlocklist(blocklist)
            ? 'blocklistModalSummaryAllows'
            : 'blocklistModalSummaryBlocks'
    );
    const metaParts = [];

    if (websiteCount > 0) {
        const displaySites = blocklist.websites.map(cleanUrlForDisplay);
        if (websiteCount <= 3) {
            metaParts.push(`${websiteCount} ${websiteWord(websiteCount)} (${displaySites.join(', ')})`);
        } else {
            metaParts.push(`${websiteCount} ${websiteWord(websiteCount)} (${displaySites.slice(0, 3).join(', ')}, ...)`);
        }
    }

    if (appCount > 0) {
        if (appCount <= 3) {
            metaParts.push(`${appCount} ${appCount === 1 ? 'app' : 'apps'} (${displayApps.join(', ')})`);
        } else {
            metaParts.push(`${appCount} apps (${displayApps.slice(0, 3).join(', ')}, ...)`);
        }
    }

    const itemsText = metaParts.length > 0 ? metaParts.join(` ${tSettings('andWord')} `) : tSettings('nothingWord');
    return `${mode} ${itemsText}`;
}

// Open override modal
export function openOverrideModal(blockId) {
    delete window.overrideScheduleId;
    state.overrideBlockId = blockId;
    const block = state.appData.activeBlocks.find(b => b.id === blockId);

    const blocklist = state.appData.blocklists.find(bl => bl.id === block?.blocklistId);

    if (!blocklist) return;

    populateOverrideConfirmModalContent(blocklist, { block });
    const difficulty = blocklist.overrideDifficulty || { type: 'random-words', count: DEFAULT_OVERRIDE_WORDS };
    initializeOverrideModalChallenge(difficulty);
}

// Close override modal
export function closeOverrideModal() {
    if (state.pauseSubmitting) return;
    document.getElementById('override-modal').classList.add('hidden');
    document.getElementById('override-modal').classList.remove('override-frictionless');
    state.overrideBlockId = null;
    state.pendingPauseSpaceId = null;
    state.pauseChallengeSnapshot = null;
    getChallengeController('override').reset();
    delete window.overrideScheduleId;
    setStartConfirmPrimaryLabel('confirm-override-btn', tSettings('stopBlock'));
    setOverrideConfirmIcon(OVERRIDE_ICON_STOP);
    const confirmBtn = document.getElementById('confirm-override-btn');
    if (confirmBtn) confirmBtn.disabled = false;
}

export function initializeOverrideModalChallenge(difficulty, { skipChallenge = false } = {}) {
    // The shared stop flow applies the focus space's unlock duration.
    const controller = getChallengeController('override');
    state.pauseChallengeSnapshot = JSON.stringify({ difficulty, skipChallenge });
    controller.open({ difficulty, skipChallenge });
    updatePauseDialogDuration();
    const modal = document.getElementById('override-modal');
    modal.classList.toggle('override-frictionless', !!skipChallenge);
    modal.classList.remove('hidden');
    requestAnimationFrame(() => controller.focus());
}

// ── Pause/Resume Block ──

/**
 * Cancels a Manual space's automatic restart on iOS. The booked wake-up re-applies
 * the space's saved apps without asking the app, so it must go whenever the
 * restart is no longer wanted: switched on early, stopped with Never, deleted or
 * cleared by Stop all.
 */
export async function cancelIOSRestart(block) {
    if (!state.isIOS || !block?.id) return;
    try {
        await tauriAPI.screentimeCancelResume(block.id);
    } catch (e) {
        console.warn('[iOS] Cancelling the automatic restart failed:', e);
    }
}

/** Turn a paused Manual space back on. No challenge: this falls toward blocking. */
export function resumePausedBlock(block) {
    return runIOSOperation(() => applyManualResume(block));
}

async function applyManualResume(block) {
    if (!block) return false;
    const pause = { isPaused: block.isPaused, pauseEndTime: block.pauseEndTime };
    if (state.isIOS) {
        // Keep the pause and its wake-up until Screen Time accepts the replacement.
        // The space may have been deleted or stopped while this waited its turn.
        if (block.endTime <= Date.now() || !state.appData.activeBlocks.includes(block)) return false;
        const result = await applyBlockingState({
            activeBlocks: state.appData.activeBlocks.map(b => b === block ? { ...block, isPaused: false } : b),
        });
        if (!result.success) {
            alert(tSettingsFmt('iosScreentimeFailedNoteFmt', { error: result.error }));
            return false;
        }
    }
    delete block.isPaused;
    delete block.pauseEndTime;
    try {
        await saveData();
    } catch (error) {
        if (!state.isIOS) throw error;
        // The saved data still says paused, so keep its automatic restart booked.
        Object.assign(block, pause);
        await applyBlockingState();
        alert(tSettingsFmt('iosScreentimeFailedNoteFmt', { error: error?.message || String(error) }));
        return false;
    }
    await cancelIOSRestart(block);
    await syncIOSSchedules();
    if (!state.isIOS) await syncBlockingState();
    await updateBlockedApps();
    render();
    refreshSelectedBlocklistUi();
    return true;
}

/** Turn a paused Daily / Weekly space back on. No challenge: this falls toward blocking. */
export async function resumePausedSchedule(schedule) {
    if (!schedule) return;
    delete schedule.isPaused;
    delete schedule.pauseEndTime;
    await saveData();
    await syncIOSSchedules();
    await syncBlockingState();
    await updateBlockedApps();
    render();
    refreshSelectedBlocklistUi();
}

// ── Stopping a focus space ──

/**
 * A confirmed stop: the override challenge passed (or was waived for a
 * Flexible schedule between blocks). Applies the dialog's selected pause
 * duration in memory (`applyStopToTarget`) and then syncs every enforcement
 * layer for what actually happened. Returns that outcome, or null when
 * nothing was running or iOS could not register automatic restart.
 */
export function stopFocusSpaceTarget(target = {}) {
    return runIOSOperation(() => applyFocusSpaceStop(target));
}

async function applyFocusSpaceStop({ block = null, schedule = null, minutes = null }) {
    if (state.isIOS && block && !state.appData.activeBlocks.includes(block)) return null;
    const blocklistId = schedule?.blocklistId ?? block?.blocklistId ?? null;
    const blocklist = state.appData.blocklists.find(bl => bl.id === blocklistId) || null;
    const unlockMinutes = normalizeUnlockMinutes(minutes ?? getLastBreakMinutes(state.appData.settings));
    const target = schedule || block;
    const stageIOSPause = state.isIOS && unlockMinutes > 0 && !!target;
    const stagedTarget = stageIOSPause ? { ...target } : null;
    const previousTarget = state.isIOS && (stageIOSPause || schedule) ? { ...target } : null;
    const restorePreviousPause = () => {
        for (const key of ['isPaused', 'pauseEndTime']) {
            if (Object.hasOwn(previousTarget, key)) target[key] = previousTarget[key];
            else delete target[key];
        }
    };
    const previousIndex = block ? state.appData.activeBlocks.indexOf(block) : -1;
    const outcome = applyStopToTarget(
        state.appData,
        { block: stageIOSPause ? (block ? stagedTarget : null) : block, schedule: stageIOSPause ? (schedule ? stagedTarget : null) : schedule },
        unlockMinutes,
    );
    if (!outcome) return null;
    // Keep the original deadline for an early manual resume, but never book
    // an automatic restart at or after expiry.
    const throughExpiry = !state.isIOS && block && isAllowlistBlocklist(blocklist) && outcome.until >= block.endTime;
    if (throughExpiry) {
        block.isPaused = true;
        block.pauseEndTime = block.endTime;
        outcome.until = block.endTime;
    }
    stopAppBlockingLetsGoVoice();
    console.log('[stop] Applying stop', { blocklistId, kind: outcome.kind, until: outcome.until || null });
    let restoreTimedIOSBlocking = null;
    let rollbackTimedIOSPause = null;

    // Timed iOS stops are staged until both the resume payload (manual block)
    // and native one-off activity have explicitly succeeded. The deadline in
    // `outcome` is computed once before the await and is the exact timestamp
    // sent to native registration.
    if (state.isIOS && outcome.kind === 'unlocked') {
        const wasPaused = target?.isPaused === true;
        const activityName = (schedule ? 'redd-schedule-resume-' : 'redd-block-resume-') + target.id;
        const registerIOSResume = async (deadline) => {
            const result = await tauriAPI.screentimeRegisterOneOffActivity(activityName, deadline);
            if (result?.success !== true) {
                throw new Error(result?.error || 'Screen Time could not schedule the automatic restart');
            }
        };
        const restoreBlockingAfterRegistrationFailure = async () => {
            delete target.isPaused;
            delete target.pauseEndTime;
            try {
                await saveData();
            } catch (error) {
                console.error('[iOS] Failed to persist blocking restoration after resume registration failure:', error);
            }
            try {
                await syncIOSSchedules({ reportFailure: false });
            } catch (error) {
                console.error('[iOS] Failed to resync schedules after resume registration failure:', error);
            }
            try {
                await applyBlockingState();
            } catch (error) {
                console.error('[iOS] Failed to reapply blocking after resume registration failure:', error);
            }
        };
        restoreTimedIOSBlocking = restoreBlockingAfterRegistrationFailure;
        rollbackTimedIOSPause = async () => {
            restorePreviousPause();
            // Registering a replacement removes the old monitor. Keep an
            // existing timed pause only if its original restart can be rebooked.
            if (wasPaused && target.pauseEndTime > Date.now()) {
                try {
                    await registerIOSResume(target.pauseEndTime);
                    return;
                } catch (error) {
                    console.error('[iOS] Failed to restore the previous automatic restart:', error);
                }
            }
            try {
                const result = await tauriAPI.screentimeCancelResume(target.id, !!schedule);
                if (result?.success !== true) {
                    throw new Error(result?.error || 'Screen Time could not cancel the automatic restart');
                }
            } catch (error) {
                console.error('[iOS] Failed to cancel the unsaved automatic restart:', error);
            }
            if (wasPaused && target.pauseEndTime) await restoreBlockingAfterRegistrationFailure();
        };
        const iosPayload = block ? getBlocklistIOSPayload(blocklist) : null;
        let registrationAttempted = false;
        try {
            if (block) {
                const payloadResult = await tauriAPI.screentimeSetResumePayload({
                    blockId: block.id,
                    domains: blocklist?.websites || [],
                    appTokenData: iosPayload.appTokenData,
                    categoryTokenData: iosPayload.categoryTokenData,
                    // Without this the re-applied state treats an allow-mode
                    // block's allowed items as blocked ones.
                    mode: isAllowlistBlocklist(blocklist) ? 'allowlist' : null
                });
                if (payloadResult?.success !== true) {
                    throw new Error(payloadResult?.error || 'Screen Time could not save the automatic restart payload');
                }
            }
            registrationAttempted = true;
            await registerIOSResume(outcome.until);
        } catch (error) {
            if (registrationAttempted && wasPaused) await restoreBlockingAfterRegistrationFailure();
            console.error('[iOS] Timed stop was not applied:', error?.message || String(error));
            alert(tSettings('iosAutomaticRestartFailed'));
            return null;
        }
        target.isPaused = true;
        target.pauseEndTime = outcome.until;
    }

    const turnsOffIOSSchedule = outcome.kind === 'off' && state.isIOS;
    const rollbackStop = async () => {
        if (outcome.kind === 'removed' && previousIndex >= 0) {
            state.appData.activeBlocks.splice(previousIndex, 0, block);
        } else if (rollbackTimedIOSPause) await rollbackTimedIOSPause();
        else if (turnsOffIOSSchedule) restorePreviousPause();
    };
    try {
        await saveData();
    } catch (error) {
        await rollbackStop();
        throw error;
    }

    if (state.isIOS && block) {
        // Replace the manual policy in one call. Clearing first would
        // drop other spaces if Screen Time refuses the replacement.
        const result = await applyBlockingState({ isManualStop: true });
        if (!result.success) {
            // Revocation disables shields. Keep a confirmed permanent stop in
            // saved data so reauthorising cannot bring that block back.
            if (outcome.kind === 'removed') {
                const auth = await tauriAPI.screentimeCheckAuth().catch(() => null);
                if (auth?.granted === false && ['denied', 'notDetermined'].includes(auth.status)) {
                    state.screentimeAuthorized = false;
                    await cancelIOSRestart(block);
                    return outcome;
                }
            }
            await rollbackStop();
            await saveData();
            alert(tSettingsFmt('iosScreentimeFailedNoteFmt', { error: result.error }));
            return null;
        }
        if (outcome.kind === 'removed') await cancelIOSRestart(block);
        await syncIOSSchedules();
        return outcome;
    }
    if (outcome.kind === 'removed') {
        await updateBlockedApps();
        return outcome;
    }
    if (turnsOffIOSSchedule) {
        // A saved indefinite pause retains its schedule ID. Clear the schedule
        // store only after saving succeeds, then reapply the other schedules.
        await tauriAPI.screentimeClearScheduleBlock();
        state.lastBlockedDomains = new Set();
    }
    const scheduleSync = state.isIOS && outcome.kind === 'unlocked'
        ? await syncIOSSchedules({ reportFailure: false })
        : await syncIOSSchedules();
    if (state.isIOS && outcome.kind === 'unlocked' && scheduleSync?.success !== true) {
        if (timedStopLostOwnPause(scheduleSync, schedule)) {
            await restoreTimedIOSBlocking?.();
            console.error('[iOS] Timed stop was not applied:', scheduleSync?.error || 'schedule sync failed');
            alert(tSettings('iosAutomaticRestartFailed'));
            return null;
        }
        // This stop's pause is saved and its restart booked; only another space failed.
        await reportIOSScheduleSyncFailure(scheduleSync.error);
    }
    // applyBlockingState skips paused blocks' domains.
    await applyBlockingState();
    await updateBlockedApps();

    return outcome;
}

/** Legacy test/dev entrypoint. Editor changes never reschedule a confirmed pause. */
export async function restopForNewStrictness() {
    return null;
}

export function updateOverridePreview() {
    const typeSelect = document.getElementById('override-type');
    const countInput = document.getElementById('override-count');
    const customTextArea = document.getElementById('custom-override-text');
    const estimateEl = document.getElementById('override-count-time-estimate');

    const type = normalizeOverrideType(typeSelect?.value);
    const count = normalizeOverrideCount(countInput?.value, 'random-words');
    const customText = customTextArea?.value ?? '';

    const estimatedMins = getOverrideEstimatedMinutes(type, count, customText);

    if (estimateEl && type !== 'custom') {
        estimateEl.textContent = tSettingsFmt('overrideWordsEstimateFmt', { count: String(count), minutes: String(estimatedMins) });
    }
    if (countInput) {
        const min = Number(countInput.min) || 1;
        const max = Number(countInput.max) || getMaxOverrideWords();
        const pct = max > min ? ((count - min) / (max - min)) * 100 : 0;
        countInput.style.setProperty('--slider-pct', `${Math.max(0, Math.min(100, pct))}%`);
    }
}

export function syncOverrideCountUi() {
    const countLabelEl = document.getElementById('override-count-label');
    const countInput = document.getElementById('override-count');
    if (countLabelEl) countLabelEl.textContent = tSettings('overrideWordsToType');
    if (countInput) {
        const saved = state.appData.blocklists.find(bl => bl.id === state.editingBlocklistId);
        countInput.min = String(saved && isBlocklistEditFrictionRequired(saved.id)
            ? normalizeOverrideCount(saved.overrideDifficulty?.count, 'random-words')
            : getMinOverrideCountForType('random-words'));
        // Never below the count already on the slider — see getOverrideWordsSliderMax.
        countInput.max = String(getOverrideWordsSliderMax({ currentCount: countInput.value }));
    }
}

/**
 * The tick on the selected colour and the + on the custom one are drawn in ink
 * chosen against that swatch's own colour. Every palette colour is pale, so a
 * white glyph disappeared into it — worst in dark mode, where there is no
 * bright surround to read it against.
 */
export function syncColorSwatchInk() {
    document.querySelectorAll('.color-swatch').forEach((swatch) => {
        // The rendered background, not data-color: the custom swatch carries
        // the literal string "custom" there, which parses to nothing and used
        // to fall back to white ink on its pale blue.
        const color = getComputedStyle(swatch).backgroundColor;
        const onDark = getContrastTextColor(color) === '#ffffff';
        // A literal, not --redd-navy: that token flips to near-white in dark
        // mode, while these swatches stay the same pastel in both themes.
        swatch.style.setProperty('--swatch-ink', onDark ? '#ffffff' : '#1e2d3e');
    });
}

export function applyOverrideTypeUi(type) {
    const customTextArea = document.getElementById('custom-override-text');
    const customTextRow = document.getElementById('override-custom-text-row');
    const customErrorEl = document.getElementById('custom-override-text-error');
    const overrideCountWrapper = document.getElementById('override-count-wrapper');
    const warningEl = document.getElementById('override-count-warning');
    syncOverrideCountUi();

    customTextArea?.classList.remove('input-error');
    customErrorEl?.classList.add('hidden');

    if (normalizeOverrideType(type) === 'custom') {
        customTextArea.maxLength = getMaxOverrideCountForType('custom');
        customTextRow?.classList.remove('hidden');
        overrideCountWrapper.classList.add('hidden');
        warningEl.classList.add('hidden');
        warningEl.textContent = '';
        return;
    }

    customTextRow?.classList.add('hidden');
    overrideCountWrapper.classList.remove('hidden');
    warningEl.classList.add('hidden');
    warningEl.textContent = '';
    updateOverridePreview();
}

/** Current-shape copy of a stored difficulty (`{ type, count, customText }`), clamped for this platform. */
export function cloneOverrideDifficulty(raw) {
    return migrateOverrideDifficultyToWords(raw, { maxWords: getMaxOverrideWords(), countsAreChars: false });
}

/** Updating duration must not reopen the controller or discard typed words. */
export function updatePauseDialogDuration({ tick = false } = {}) {
    const select = document.getElementById('unlock-duration-select');
    if (!select) return;
    if (!PAUSE_MINUTE_OPTIONS.includes(Number(select.value))) select.value = String(getLastBreakMinutes(state.appData.settings));
    const never = Number(select.value) === 0;
    const space = state.appData.blocklists.find(bl => bl.id === state.pendingPauseSpaceId);
    const block = !state.isIOS && isAllowlistBlocklist(space)
        ? state.appData.activeBlocks.find(b => b.id === state.overrideBlockId && b.blocklistId === space.id)
        : null;
    const endsSession = block && !never && Date.now() + Number(select.value) * 60000 >= block.endTime;
    if (tick && select.dataset.endsSession === String(!!endsSession)) return;
    select.dataset.endsSession = String(!!endsSession);
    const label = document.getElementById('unlock-duration-label');
    if (label) label.textContent = tSettings(endsSession ? 'allowBreakLength' : 'unlockDuration');
    getChallengeController('override').setConfirmLabel(endsSession ? tSettings('endAllowSession') : never
        ? tSettingsFmt('switchTurnOffFmt', { name: space?.name || '' })
        : tSettingsFmt('pauseForDuration', { duration: formatUnlockDurationLabel(Number(select.value)) }));
    setOverrideConfirmIcon(never || endsSession ? OVERRIDE_ICON_STOP : OVERRIDE_ICON_PAUSE);
}

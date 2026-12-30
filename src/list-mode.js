// Blocklist vs allowlist mode helpers for the focus-space edit modal.
// Extracted from app.js during allowlist-refactoring phase 2.
import { tSettings } from './i18n.js';
import { isAllowlistBlocklist } from './blocklist-utils.js';
import { escapeHtml } from './utils.js';

const LOCK_ICON = `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="11" width="18" height="11" rx="2" ry="2"></rect><path d="M7 11V7a5 5 0 0 1 10 0v4"></path></svg>`;
const CHECK_ICON = `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="10"></circle><path d="M8.5 12.5l2.5 2.5 4.5-5"></path></svg>`;

/** Create/edit modal mode — set by entry point (New space vs Allow only) or existing list. */
let selectedBlocklistModalMode = 'blocklist';

/**
 * Show/hide the parts of the focus-space modal that only apply when creating.
 * @param {{ isCreate?: boolean }} [opts]
 */
export function syncBlocklistCreateUi(opts = {}) {
    const creating = opts.isCreate === true;

    const modeDesc = document.getElementById('blocklist-modal-mode-desc');
    if (modeDesc) modeDesc.classList.toggle('hidden', !creating);

    const saveBtn = document.getElementById('save-blocklist-btn');
    if (saveBtn) saveBtn.textContent = tSettings('save');
}

export function isBlocklistAllowlistMode(blocklist) {
    return isAllowlistBlocklist(blocklist);
}

export function getStartConfirmBlockingLabel(blocklist) {
    return tSettings(
        isBlocklistAllowlistMode(blocklist)
            ? 'startConfirmAllowingLabel'
            : 'startConfirmBlockingLabel',
    );
}

export function setConfirmModalBlockingLabel(blocklist, labelId) {
    const el = document.getElementById(labelId);
    if (el) el.textContent = getStartConfirmBlockingLabel(blocklist);
}

export function getSelectedBlocklistModalMode() {
    return selectedBlocklistModalMode === 'allowlist' ? 'allowlist' : 'blocklist';
}

export function setBlocklistModalMode(mode) {
    selectedBlocklistModalMode = mode === 'allowlist' ? 'allowlist' : 'blocklist';
    updateBlocklistModalModeLabels(selectedBlocklistModalMode);
}

/**
 * The words in front of the chips, which finish the sentence: "All apps are
 * blocked except [Notes]". In allow mode an empty list means the opposite of
 * what it looks like, so it says that everything stays available.
 */
export function updateChosenLines(websiteCount = 0, appCount = 0) {
    const isAllow = getSelectedBlocklistModalMode() === 'allowlist';
    for (const [id, kind, count] of [['websites', 'Websites', websiteCount], ['apps', 'Apps', appCount]]) {
        const el = document.getElementById(`chosen-${id}-text`);
        if (!el) continue;
        const allowsAll = isAllow && count === 0;
        const meaning = !isAllow ? 'Block' : allowsAll ? 'AllowAll' : 'AllowOnly';
        const icon = !isAllow ? '' : allowsAll ? CHECK_ICON : LOCK_ICON;
        el.innerHTML = `${icon}${escapeHtml(tSettings(`chosen${meaning}${kind}`))}`;
        el.classList.toggle('chosen-text--all', allowsAll);
        el.parentElement.classList.toggle('hidden', !isAllow && count === 0);
    }
}

export function updateBlocklistModalModeLabels(mode) {
    const isAllow = mode === 'allowlist';
    const assignText = (id, text) => {
        const el = document.getElementById(id);
        if (el) el.textContent = text;
    };
    assignText('editor-section-what-title', tSettings(isAllow ? 'whatToAllow' : 'whatToBlock'));
    assignText('editor-section-when-title', tSettings(isAllow ? 'whenItRuns' : 'whenToBlock'));
    assignText('blocklist-websites-label', tSettings(isAllow ? 'websitesAllow' : 'websites'));
    assignText('blocklist-apps-label', tSettings(isAllow ? 'appsAllow' : 'apps'));
    assignText(
        'blocklist-websites-tooltip',
        tSettings(isAllow ? 'websitesAllowTooltip' : 'websitesTooltip'),
    );
    assignText(
        'blocklist-apps-tooltip',
        tSettings(isAllow ? 'appsAllowTooltip' : 'appsTooltip'),
    );
    assignText(
        'show-item-details-label',
        tSettings(isAllow ? 'listAllowedOnCard' : 'listBlockedOnCard'),
    );
    // "Editing": the titles name the outcome and hold in both modes, but what
    // counts as stricter does not mirror cleanly — allowing fewer things is
    // stricter, while adding a time still is — so each mode spells it out.
    assignText('strictness-option-committed-title', tSettings('allowEditsStrictLabel'));
    assignText('strictness-option-flexible-title', tSettings('allowEditsFlexibleLabel'));
    assignText(
        'strictness-option-committed-desc',
        tSettings(isAllow ? 'allowEditsStrictDescAllow' : 'allowEditsStrictDesc'),
    );
    assignText(
        'strictness-option-flexible-desc',
        tSettings(isAllow ? 'allowEditsFlexibleDescAllow' : 'allowEditsFlexibleDesc'),
    );
    const modeDesc = document.getElementById('blocklist-modal-mode-desc');
    if (modeDesc) {
        modeDesc.innerHTML = tSettings(
            isAllow ? 'createAllowlistDescHtml' : 'createBlocklistDescHtml',
        );
    }
    if (typeof window.getModalAllowlistScopeCounts === 'function') {
        const counts = window.getModalAllowlistScopeCounts();
        updateChosenLines(counts?.websites ?? 0, counts?.apps ?? 0);
    } else {
        updateChosenLines(0, 0);
    }
    const websiteInput = document.getElementById('modal-website-input');
    if (websiteInput) {
        syncModalWebsitePlaceholder();
    }
    const appInput = document.getElementById('modal-app-input');
    if (appInput) {
        syncModalAppPlaceholder();
    }
}

/** Blocklist modal: always show the example placeholder in the websites input row. */
export function syncModalWebsitePlaceholder() {
    const el = document.getElementById('modal-website-input');
    if (!el || el.classList.contains('input-error')) return;
    el.placeholder = tSettings(getSelectedBlocklistModalMode() === 'allowlist' ? 'placeholderWebsiteAllow' : 'placeholderWebsiteBlock');
}

/** Blocklist modal: always show the example placeholder in the apps input row. */
export function syncModalAppPlaceholder() {
    const el = document.getElementById('modal-app-input');
    if (!el || el.classList.contains('input-error')) return;
    el.placeholder = tSettings('placeholderAppExample');
}

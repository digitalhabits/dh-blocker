// "What Blocker can do": the short tour between the agreement and the permission
// screens. One thing per step, at the reader's own pace, with Back, the dots and
// Next in one place, as in Digital Habits: Mail. It only informs: titles say what
// people can do, never tell them to do it, and the last button leads to the setup.
import { state } from './state.js';
import { tSettings, tSettingsFmt } from './i18n.js';
import { showExclusiveOnboardingScreen } from './blocking-platform.js';
import tiktokUrl from './images/intro-tiktok.jpg';
import redditUrl from './images/intro-reddit.jpg';
import instagramUrl from './images/intro-instagram.jpg';
import wordUrl from './images/intro-word.jpg';
import wikipediaUrl from './images/intro-wikipedia.jpg';

const LINE = 'fill="none" stroke="#fff" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"';
const svg = (color, body) => `<svg viewBox="0 0 48 48" style="background:${color}">${body}</svg>`;
// Apple's own app icons may not be used, so these are drawn.
const DRAWN = {
    mail: svg('#2f8cf0', `<rect x="9" y="14" width="30" height="21" rx="3" ${LINE}/><path d="M10 16l14 11 14-11" ${LINE}/>`),
    calendar: svg('#fff', '<path d="M0 0h48v14H0z" fill="#e5483a"/><text x="24" y="38" text-anchor="middle" font-size="22" font-family="Arial" fill="#333">17</text>'),
    notes: svg('#fff', '<path d="M0 0h48v13H0z" fill="#f7c843"/><path d="M9 22h30M9 30h30M9 38h18" stroke="#b9b9b9" stroke-width="2.5"/>'),
};
const MARKS = `<span class="intro-mark"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3.2" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="M5.7 5.7l12.6 12.6"/></svg><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l5 5 9-10"/></svg></span>`;
const REDDIT = { name: 'reddit.com', src: redditUrl, site: true };

// `draw` gets the seconds since the step came up, `stills` the moments to show
// instead when motion is switched off. All but the pause play once and rest.
const STEPS = [
    { caption: () => 'introBlock', draw: (t) => drawApps(t, false), stills: [3] },
    { caption: () => 'introAllow', draw: (t) => drawApps(t, true), stills: [3] },
    { caption: () => 'introWhen', draw: drawWhen, stills: [3] },
    { caption: () => 'introHard', draw: drawHard, stills: [2.4, 6] },
    { caption: () => (state.isIOS ? 'introPauseIos' : 'introPause'), draw: drawPause, stills: [0.3, 3], needsPause: true },
];
const PAUSE_LOOP = 6.6;
const BREATH_SECONDS = 4.8;
const STILL_SECONDS = 4;
/** How fast the steps play; the times in the draw functions are for 1. */
const PACE = 0.8;
const WORDS = ['grass', 'ocean', 'table', 'light', 'river'];

const byId = (id) => document.getElementById(id);
const smooth = (x) => { const t = Math.max(0, Math.min(1, x)); return t * t * (3 - 2 * t); };

let steps = STEPS;
let current = 0;
let startedAt = 0;
let frame = 0;
/** The agreement is open again, with this tour waiting behind it. */
let behindAgreement = false;
let lastButtonKey = 'introSetUp';

/** The first and third are the distractions. */
function introApps() {
    return state.isIOS
        ? [{ name: 'TikTok', src: tiktokUrl }, { name: tSettings('introAppCalendar'), art: DRAWN.calendar }, REDDIT, { name: tSettings('introAppNotes'), art: DRAWN.notes }]
        : [{ name: tSettings('introAppMail'), art: DRAWN.mail }, { name: 'Word', src: wordUrl }, REDDIT, { name: 'wikipedia.org', src: wikipediaUrl, site: true }];
}

const tile = ({ name, src, art, site }) =>
    `<div class="intro-app${site ? ' is-site' : ''}">${art || `<img src="${src}" alt="">`}${MARKS}<small>${name}</small></div>`;

/** A picture of a front page button, with the symbol and name taken from the button itself so the two always match. */
function homeButton(id, labelId, look) {
    const icon = document.querySelector(`#${id} svg`)?.outerHTML ?? '';
    return `<div class="blocklists-create-btn ${look}"><span class="blocklists-create-btn-icon">${icon}</span><span>${byId(labelId)?.textContent ?? ''}</span></div>`;
}

/** The pause has a row on the front page wherever it works (not on older iPhones). */
function pauseIsAvailable() {
    const row = byId('opening-pause-row');
    return !!row && !row.classList.contains('hidden');
}

export function applyIntroLanguage() {
    const text = {
        'welcome-onboarding-title': 'introTitle',
        'intro-easy': 'introEasyEnd',
        'intro-difficult': 'introHardEnd',
        'intro-back-btn': 'eulaBackBtn',
    };
    for (const [id, key] of Object.entries(text)) {
        const el = byId(id);
        if (el) el.textContent = tSettings(key);
    }
    if (!byId('intro-apps')) return;
    byId('intro-apps').innerHTML = introApps().map(tile).join('');
    byId('intro-mode').innerHTML = homeButton('add-blocklist-btn', 'add-blocklist-btn-label', 'blocklists-create-btn--primary')
        + homeButton('allow-only-blocklist-btn', 'allow-only-blocklist-btn-label', 'blocklists-create-btn--secondary');
    byId('intro-pause').innerHTML = homeButton('opening-pause-row', 'opening-pause-title', 'blocklists-create-btn--secondary');
    byId('intro-open').innerHTML = tile(state.isIOS ? { name: 'Instagram', src: instagramUrl } : REDDIT);
    byId('intro-days').innerHTML = [...tSettings('introDays')].map((day) => `<b>${day}</b>`).join('');
    renderStep();
}

function renderStep() {
    byId('intro-caption').textContent = tSettings(steps[current].caption());
    byId('welcome-onboarding-continue-btn').textContent = tSettings(current === steps.length - 1 ? lastButtonKey : 'introNext');
    byId('intro-dots').innerHTML = steps.map((_, i) => `<i${i === current ? ' class="on"' : ''}></i>`).join('');
    byId('intro-dots').setAttribute('aria-label', tSettingsFmt('introStepFmt', { n: String(current + 1), total: String(steps.length) }));
}

function goTo(step) {
    current = step;
    startedAt = performance.now();
    renderStep();
    // Start clean: without this, a step seen before fades out of its end state.
    const art = document.querySelector('.intro-art');
    art.classList.add('resetting');
    steps[current].draw(0);
    void art.offsetWidth;
    art.classList.remove('resetting');
}

function show(scene) {
    document.querySelectorAll('.intro-scene').forEach((el) => el.classList.toggle('on', el.dataset.scene === scene));
}

function drawTyping(seconds) {
    const typed = Math.max(0, Math.floor(seconds / 0.1));
    // Like the real one: a word at a time on iPhone, all of them on a computer.
    let words = WORDS.join(' ');
    let count = Math.min(20, typed);
    if (state.isIOS) {
        const word = Math.min(3, Math.floor(typed / 7));
        words = WORDS[word];
        count = word < 3 ? Math.min(5, typed % 7) : 0;
    }
    byId('intro-reference').innerHTML = `<u>${words.slice(0, count)}</u>${words.slice(count)}${state.isIOS ? '' : ' …'}`;
    byId('intro-typed').textContent = words.slice(0, count);
    byId('intro-progress').style.width = state.isIOS ? '0' : `${count / 3}%`;
}

function drawApps(t, allow) {
    show('apps');
    byId('intro-mode').classList.toggle('allow', allow);
    [...byId('intro-apps').children].forEach((el, i) => {
        const marked = (i % 2 === 1) === allow && t > (i > 1 ? 0.65 : 0.35);
        el.classList.toggle('is-blocked', marked && !allow);
        el.classList.toggle('is-allowed', marked && allow);
        el.classList.toggle('is-off', allow ? t > 0.35 && !marked : marked);
    });
}

function drawWhen(t) {
    show('when');
    [...byId('intro-days').children].forEach((el, i) => el.classList.toggle('on', i < 5 && t > 0.3 + i * 0.1));
}

function drawHard(t) {
    show('hard');
    const words = 15 + 65 * smooth((t - 0.3) / 0.8) - 30 * smooth((t - 1.3) / 0.7);
    const line = tSettingsFmt('introWordsFmt', { n: String(Math.round(words)) });
    if (byId('intro-words').textContent !== line) byId('intro-words').textContent = line;
    byId('intro-fill').style.width = `${words}%`;
    byId('intro-knob').style.left = `${words}%`;
    document.querySelector('.intro-swap').classList.toggle('typing', t > 2.6);
    drawTyping(t - 3);
}

function drawPause(elapsed) {
    const t = elapsed % PAUSE_LOOP;
    show('pause');
    byId('intro-open').firstElementChild.classList.toggle('tapped', t > 0.5 && t < 1);
    document.querySelector('.intro-moments').classList.toggle('breathing', t >= 1.2);
    const seconds = Math.min(BREATH_SECONDS, Math.max(0, t - 1.3));
    const air = (elapsed) => {
        const x = Math.max(0, elapsed) / BREATH_SECONDS;
        const ease = (y) => (1 - Math.cos(Math.PI * y)) / 2;
        return x < 0.48 ? ease(Math.min(1, x / 0.42)) : 1 - ease((x - 0.48) / 0.52);
    };
    byId('intro-count').textContent = String(Math.ceil(10 - seconds * 10 / BREATH_SECONDS));
    document.querySelectorAll('.intro-rings i').forEach((ring, i) => {
        const size = (64 + i * 10 + air(seconds - i * 0.12) * (26 + i * 22 + i * i * 3)) * 0.74;
        ring.style.width = ring.style.height = `${size}px`;
    });
}

function tick() {
    const { draw, stills } = steps[current];
    const elapsed = (performance.now() - startedAt) / 1000;
    const still = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    draw(still ? stills[Math.floor(elapsed / STILL_SECONDS) % stills.length] : elapsed * PACE);
    frame = requestAnimationFrame(tick);
}

function open() {
    showExclusiveOnboardingScreen('welcome-onboarding');
    byId('main-content')?.classList.add('hidden');
    cancelAnimationFrame(frame);
    tick();
}

/** Back from the first step. Continue there comes back here (returnToIntro). */
function backToAgreement() {
    behindAgreement = true;
    cancelAnimationFrame(frame);
    const button = byId('eula-continue-btn');
    button.disabled = false;
    button.textContent = tSettings('eulaContinueBtn');
    byId('eula-agree-checkbox').checked = true;
    showExclusiveOnboardingScreen('eula-onboarding');
}

/** For the agreement's Continue: true if it only had to bring the tour back. */
export function returnToIntro() {
    if (!behindAgreement) return false;
    behindAgreement = false;
    goTo(0);
    open();
    return true;
}

/**
 * Shows the tour and resolves when people are through it. It stays up until the
 * caller hides it or opens the next screen, so the app never flashes in between.
 * `last` starts at the end, for people who come back from the screen after it.
 * Back on the first step opens the agreement, or with `closable` ends the tour.
 */
export async function presentIntro({ last = false, closable = false } = {}) {
    const pause = pauseIsAvailable();
    steps = STEPS.filter((step) => pause || !step.needsPause);
    current = last ? steps.length - 1 : 0;
    // New Windows installs need no permissions.
    lastButtonKey = closable ? 'introClose' : state.isWindowsDesktop ? 'introStart' : 'introSetUp';
    applyIntroLanguage();
    goTo(current);
    open();
    await new Promise((resolve) => {
        byId('welcome-onboarding-continue-btn').onclick = () => {
            if (current < steps.length - 1) goTo(current + 1);
            else resolve();
        };
        byId('intro-back-btn').onclick = () => {
            if (current > 0) goTo(current - 1);
            else if (closable) resolve();
            else backToAgreement();
        };
    });
    cancelAnimationFrame(frame);
}

export function hideIntro() {
    byId('welcome-onboarding')?.classList.add('hidden');
}

// "What Blocker can do": the one screen between the agreement and the permission
// screens. Two sides, blocking and "Pause before opening", each a short loop that
// shows one thing at a time.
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

const BLOCK_LOOP = 20.5;
const PAUSE_LOOP = 9.6;
// With motion switched off, each step is a still picture for a few seconds.
const STILLS = { block: [3, 6.6, 10, 14.8, 20], pause: [1, 5.4] };
const STILL_SECONDS = 4;
const WORDS = ['grass', 'ocean', 'table', 'light', 'river'];

const byId = (id) => document.getElementById(id);
const smooth = (x) => { const t = Math.max(0, Math.min(1, x)); return t * t * (3 - 2 * t); };

let side = 'block';
let startedAt = 0;
let frame = 0;

/** The first and third are the distractions. */
function introApps() {
    return state.isIOS
        ? [{ name: 'TikTok', src: tiktokUrl }, { name: tSettings('introAppCalendar'), art: DRAWN.calendar }, REDDIT, { name: tSettings('introAppNotes'), art: DRAWN.notes }]
        : [{ name: tSettings('introAppMail'), art: DRAWN.mail }, { name: 'Word', src: wordUrl }, REDDIT, { name: 'wikipedia.org', src: wikipediaUrl, site: true }];
}

const tile = ({ name, src, art, site }) =>
    `<div class="intro-app${site ? ' is-site' : ''}">${art || `<img src="${src}" alt="">`}${MARKS}<small>${name}</small></div>`;

/** The pause has a row on the front page wherever it works (not on older iPhones). */
function pauseIsAvailable() {
    const row = byId('opening-pause-row');
    return !!row && !row.classList.contains('hidden');
}

export function applyIntroLanguage() {
    const text = {
        'welcome-onboarding-title': 'introTitle',
        'intro-tab-block': 'introTabBlock',
        'intro-tab-pause': 'introTabPause',
        'intro-easy': 'introEasyEnd',
        'intro-difficult': 'introHardEnd',
        'welcome-onboarding-continue-btn': 'eulaContinueBtn',
    };
    for (const [id, key] of Object.entries(text)) {
        const el = byId(id);
        if (el) el.textContent = tSettings(key);
    }
    if (!byId('intro-apps')) return;
    byId('intro-apps').innerHTML = introApps().map(tile).join('');
    byId('intro-open').innerHTML = tile(state.isIOS ? { name: 'Instagram', src: instagramUrl } : REDDIT);
    byId('intro-days').innerHTML = [...tSettings('introDays')].map((day) => `<b>${day}</b>`).join('');
}

function show(scene, captionKey) {
    document.querySelectorAll('.intro-scene').forEach((el) => el.classList.toggle('on', el.dataset.scene === scene));
    const caption = byId('intro-caption');
    const text = tSettings(captionKey);
    if (caption.textContent !== text) caption.textContent = text;
}

function drawTyping(seconds) {
    const typed = Math.max(0, Math.floor(seconds / 0.16));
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

function drawBlock(t) {
    if (t < 7) {
        const allow = t >= 3.5;
        const since = t - (allow ? 4.1 : 0.7);
        show('apps', allow ? 'introAllow' : 'introBlock');
        [...byId('intro-apps').children].forEach((el, i) => {
            const marked = (i % 2 === 1) === allow && since > (i > 1 ? 0.7 : 0);
            el.classList.toggle('is-blocked', marked && !allow);
            el.classList.toggle('is-allowed', marked && allow);
            el.classList.toggle('is-off', allow ? since > 0 && !marked : marked);
        });
    } else if (t < 10.5) {
        show('when', 'introWhen');
        [...byId('intro-days').children].forEach((el, i) => el.classList.toggle('on', i < 5 && t - 7.6 > i * 0.22));
    } else {
        show('hard', 'introHard');
        const since = t - 10.5;
        const words = 15 + 65 * smooth((since - 0.8) / 1.3) - 30 * smooth(since - 2.9);
        const line = tSettingsFmt('introWordsFmt', { n: String(Math.round(words)) });
        if (byId('intro-words').textContent !== line) byId('intro-words').textContent = line;
        byId('intro-fill').style.width = `${words}%`;
        byId('intro-knob').style.left = `${words}%`;
        document.querySelector('.intro-swap').classList.toggle('typing', since > 4.8);
        drawTyping(since - 5.5);
    }
}

function drawPause(t) {
    if (t < 2.4) {
        show('open', state.isIOS ? 'introOpenIos' : 'introOpen');
        byId('intro-open').firstElementChild.classList.toggle('tapped', t > 1.3 && t < 2.1);
        return;
    }
    show('breathe', 'introCountdown');
    const seconds = Math.min(6.6, Math.max(0, t - 2.5));
    const air = (elapsed) => {
        const x = Math.max(0, elapsed) / 6.6;
        const ease = (y) => (1 - Math.cos(Math.PI * y)) / 2;
        return x < 0.48 ? ease(Math.min(1, x / 0.42)) : 1 - ease((x - 0.48) / 0.52);
    };
    byId('intro-count').textContent = String(Math.ceil(10 - seconds * 10 / 6.6));
    document.querySelectorAll('.intro-rings i').forEach((ring, i) => {
        const size = (64 + i * 10 + air(seconds - i * 0.12) * (26 + i * 22 + i * i * 3)) * 1.04;
        ring.style.width = ring.style.height = `${size}px`;
    });
}

export function drawIntro(seconds) {
    if (side === 'pause') drawPause(seconds % PAUSE_LOOP);
    else drawBlock(seconds % BLOCK_LOOP);
}

function tick() {
    const elapsed = (performance.now() - startedAt) / 1000;
    if (window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) {
        const stills = STILLS[side];
        drawIntro(stills[Math.floor(elapsed / STILL_SECONDS) % stills.length]);
    } else {
        drawIntro(elapsed);
    }
    frame = requestAnimationFrame(tick);
}

function selectSide(next) {
    side = next;
    startedAt = performance.now();
    for (const name of ['block', 'pause']) {
        const tab = byId(`intro-tab-${name}`);
        tab.classList.toggle('on', name === side);
        tab.setAttribute('aria-selected', String(name === side));
    }
}

/**
 * Shows the screen and resolves when people continue. It stays up until the
 * caller hides it or opens the next screen, so the app never flashes in between.
 */
export async function presentIntro() {
    const pause = pauseIsAvailable();
    applyIntroLanguage();
    byId('intro-tabs').classList.toggle('hidden', !pause);
    selectSide('block');
    showExclusiveOnboardingScreen('welcome-onboarding');
    byId('main-content')?.classList.add('hidden');
    byId('intro-tab-block').onclick = () => selectSide('block');
    byId('intro-tab-pause').onclick = () => selectSide('pause');
    cancelAnimationFrame(frame);
    tick();
    await new Promise((resolve) => {
        byId('welcome-onboarding-continue-btn').onclick = () => {
            // Nobody should miss the second side.
            if (pause && side === 'block') selectSide('pause');
            else resolve();
        };
    });
    cancelAnimationFrame(frame);
}

export function hideIntro() {
    byId('welcome-onboarding')?.classList.add('hidden');
}

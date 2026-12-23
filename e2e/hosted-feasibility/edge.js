import assert from 'node:assert/strict';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { command } from './native.js';
import { readFileSync } from 'node:fs';
import { chromium } from 'playwright';
import { requireHosted } from './helpers.js';

const day = 86_400_000;
const allowed = 'example.org';
const outside = 'https://example.com/article';
const id = 'windows-edge-allow';

export function checkRedirect(url, deadline) {
    const page = new URL(url);
    assert.equal(page.protocol, 'file:');
    assert(page.pathname.endsWith('/blocked/blocked.html'));
    assert.equal(page.searchParams.get('u'), outside);
    assert.equal(page.searchParams.get('id'), id);
    assert.equal(page.searchParams.get('mode'), 'allowlist');
    assert.equal(Number(page.searchParams.get('endsAt')), deadline);
}

// Only the app writes policy. Backdate the start instead of changing the
// runner clock or waiting a day. The requested end is deliberately too late.
async function startAllowlist(driver) {
    await driver.execute((ruleId, host, duration) => {
        const app = window.__REDDBLOCK_INTERNALS__;
        window.__edgeProbe = null;
        (async () => {
            await app.tauriAPI.setBlockingMethod('edge', 'automation');
            await app.tauriAPI.minimizeWindow();
            const deadline = Date.now() + 30_000;
            app.appData.blocklists.push({ id: ruleId, name: 'Edge test', mode: 'allowlist', websites: [host], apps: [] });
            app.appData.activeBlocks.push({
                id: ruleId, blocklistId: ruleId, startTime: deadline - duration,
                endTime: deadline + duration, isAlwaysOn: true,
            });
            await app.saveData();
            window.__edgeProbe = { deadline };
        })().catch(error => { window.__edgeProbe = { error: String(error) }; });
    }, id, allowed, day);
    await driver.waitUntil(() => driver.execute(() => !!window.__edgeProbe), { timeout: 10_000 });
    const result = await driver.execute(() => window.__edgeProbe);
    assert(!result.error, result.error);
    return result.deadline;
}

export async function testEdge(driver, profile, artifacts, event) {
    requireHosted();
    assert.equal(process.platform, 'win32');
    const edge = await chromium.launch({ channel: 'msedge', headless: false, args: ['--no-first-run', '--start-maximized'] });
    let page;
    try {
        page = await edge.newPage({ viewport: null });
        // Keep both origins offline. Playwright never supplies the block page
        // or initiates the return navigation.
        // Edge can interpret .invalid as a search when restoring via the omnibox.
        const permitted = 'https://' + allowed + '/study';
        await page.route(/^https?:/, route => {
            if (![outside, permitted].includes(route.request().url())) return route.abort();
            return route.fulfill({
                contentType: 'text/html', body: '<title>DH-Edge-Fixture</title><button>Read article</button>',
            });
        });
        await page.goto(permitted);
        await page.bringToFront();
        await page.getByRole('button').click();
        const session = await edge.newBrowserCDPSession();
        const { processInfo } = await session.send('SystemInfo.getProcessInfo');
        const owner = processInfo.find(p => p.type === 'browser');
        assert(owner?.id > 0, 'No Edge browser PID');
        const focus = fileURLToPath(new URL('./fixtures/focus-edge.ps1', import.meta.url));
        const deadline = await startAllowlist(driver);
        const saved = JSON.parse(readFileSync(profile.file, 'utf8'));
        assert.equal(saved.activeBlocks.find(b => b.id === id)?.endTime, deadline);
        event('edge-deadline-persisted', { deadline });
        const active = command('powershell.exe', ['-NoProfile', '-File', focus, '-BrowserPid', String(owner.id)]);
        event('edge-foreground', { active });
        await page.waitForTimeout(3500);
        assert.equal(page.url(), permitted);
        await page.goto(outside);
        await page.bringToFront();
        await page.waitForURL(url => url.protocol === 'file:', { timeout: 15_000 });
        checkRedirect(page.url(), deadline);
        await page.waitForFunction(() => document.title.includes('Digital Habits'), null, { timeout: 5000 });
        event('edge-redirect', { url: page.url() });
        await page.screenshot({ path: path.join(artifacts, 'edge-blocked.png') });
        await page.waitForURL(outside, { timeout: Math.max(1000, deadline - Date.now() + 15_000) });
        assert(Date.now() >= deadline, 'Edge was released before the 24-hour limit');
        await page.getByRole('button').waitFor({ timeout: 5000 });
        event('edge-restored', { url: page.url(), deadline });
        console.log('Edge allowed the permitted page, redirected the other page and restored it at expiry');
    } catch (error) {
        event('edge-failure', { url: page?.url(), message: error.message });
        await driver.execute(() => {
            window.__REDDBLOCK_INTERNALS__.tauriAPI.getSystemDiagnostics()
                .then(d => { window.__edgeHealth = d.automation; });
        });
        await driver.waitUntil(() => driver.execute(() => !!window.__edgeHealth), { timeout: 5000 }).catch(() => {});
        event('edge-health', await driver.execute(() => window.__edgeHealth || {}));
        await page?.screenshot({ path: path.join(artifacts, 'edge-failure.png'), timeout: 5000 }).catch(() => {});
        throw error;
    } finally {
        await edge.close();
    }
}

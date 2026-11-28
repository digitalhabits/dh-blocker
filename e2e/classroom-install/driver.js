import assert from 'node:assert/strict';
import { requireHosted, until } from '../hosted-feasibility/helpers.js';

// Attach to the auto-launched installed application. The WDIO service would
// launch a second copy, which the application's single-instance guard rejects.
async function request(route, method = 'GET', payload) {
    const response = await fetch(`http://127.0.0.1:4445${route}`, {
        method,
        headers: payload && { 'Content-Type': 'application/json' },
        body: payload && JSON.stringify(payload),
        signal: AbortSignal.timeout(15_000),
    });
    const { value } = await response.json();
    assert(response.ok, `${method} ${route}: ${JSON.stringify(value)}`);
    return value;
}

export async function connect() {
    requireHosted();
    await until(async () => {
        try { return (await request('/status')).ready; }
        catch (error) {
            if (error.cause?.code !== 'ECONNREFUSED') throw error;
            return false;
        }
    }, 30_000, 'Installed WebDriver did not become ready');
    const { sessionId } = await request('/session', 'POST', {
        capabilities: { alwaysMatch: { 'wdio:tauriServiceOptions': { windowLabel: 'main' } } },
    });
    const route = `/session/${sessionId}`;
    const execute = (script, args = []) => request(`${route}/execute/sync`, 'POST', { script, args });
    const executeAsync = (script, args = []) => request(`${route}/execute/async`, 'POST', { script, args });
    await until(() => execute('return !!window.__REDDBLOCK_INTERNALS__?.tauriAPI;'), 25_000, 'Installed app did not load');
    return {
        execute,
        executeAsync,
        async invoke(method, args = []) {
            const result = await executeAsync(`const [method, args, done] = arguments;
                    Promise.resolve(window.__REDDBLOCK_INTERNALS__.tauriAPI[method](...args))
                        .then(value => done({ value }), error => done({ error: String(error) }));`, [method, args]);
            assert(!result.error, `${method}: ${result.error}`);
            return result.value;
        },
        async uninstallMac() {
            // The backend intentionally exits shortly after the IPC returns.
            // Schedule the call after the WebDriver response has been queued.
            await execute(`setTimeout(() => {
                window.__REDDBLOCK_INTERNALS__.tauriAPI.uninstallSelfMacos(false);
            }, 250); return true;`);
        },
        disconnect: () => request(route, 'DELETE'),
    };
}

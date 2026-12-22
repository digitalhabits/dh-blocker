import assert from 'node:assert/strict';
import test from 'node:test';
import { checkRedirect } from './edge.js';

test('Edge must land on the bundled page for this rule, URL and deadline', () => {
    const url = new URL('file:///C:/test/blocked/blocked.html');
    url.search = new URLSearchParams({
        u: 'https://outside.dh-fixture.test/article', id: 'windows-edge-allow', mode: 'allowlist', endsAt: '1000',
    }).toString();
    checkRedirect(url.href, 1000);
    for (const key of ['u', 'id', 'mode', 'endsAt']) {
        const wrong = new URL(url);
        wrong.searchParams.delete(key);
        assert.throws(() => checkRedirect(wrong.href, 1000));
    }
    assert.throws(() => checkRedirect(url.href, 999));
    assert.throws(() => checkRedirect(url.href.replace('blocked.html', 'other.html'), 1000));
    assert.throws(() => checkRedirect('https://outside.dh-fixture.test/article', 1000));
});

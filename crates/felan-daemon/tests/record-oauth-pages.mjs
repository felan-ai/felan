import assert from 'node:assert/strict';
import { once } from 'node:events';
import { writeFileSync } from 'node:fs';
import { createConnection } from 'node:net';

const dist = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/', import.meta.url);
const { oauthSuccessHtml } = await import(new URL('utils/oauth-page.js', dist));
const { startOAuthCallbackServer } = await import(new URL('auth/oauth/callback-server.js', dist));
const output = new URL('fixtures/oauth-callback-pages.json', import.meta.url);
const reference = {};
const cases = {
  unknown: ['/other', 404],
  mismatch: ['/callback?state=wrong&code=fixture-code', 400],
  denied: ['/callback?state=expected&error=access_denied&error_description=No%20%3Caccess%3E%20%26%20%22no%22%20%27thanks%27', 400],
  success: ['/callback?state=expected&code=fixture-code', 200],
};
for (const [name, [path, status]] of Object.entries(cases)) {
  const callback = await startOAuthCallbackServer({
    providerName: 'Anthropic', host: '127.0.0.1', port: 0, path: '/callback', state: 'expected',
    complete(code) { assert.equal(code, 'fixture-code'); return true; },
  });
  const { port } = new URL(callback.redirectUri);
  const spare = name === 'success' ? createConnection({ host: '127.0.0.1', port: Number(port) }) : undefined;
  try {
    if (spare) await once(spare, 'connect', { signal: AbortSignal.timeout(8000) });
    const response = await fetch(new URL(path, callback.redirectUri));
    assert.equal(response.status, status);
    reference[name] = { path, status, contentType: response.headers.get('content-type'), body: await response.text() };
    if (spare) {
      assert.equal(spare.destroyed, false);
      const closed = once(spare, 'close', { signal: AbortSignal.timeout(8000) });
      callback.close();
      assert.deepEqual(await closed, [false]);
      const next = await startOAuthCallbackServer({
        providerName: 'Anthropic', host: '127.0.0.1', port: Number(port), path: '/callback', state: 'next',
        complete(code) { assert.equal(code, 'next-code'); return true; },
      });
      try {
        const response = await fetch(new URL('/callback?state=next&code=next-code', next.redirectUri));
        assert.equal(response.status, 200);
        assert.equal(await next.wait(), true);
        await response.arrayBuffer();
      } finally { next.close(); }
    }
  } finally {
    spare?.destroy();
    callback.close();
  }
}
writeFileSync(output, `${JSON.stringify(reference, null, 2)}\n`);

if (process.argv.includes('--template')) {
  const template = oauthSuccessHtml('{message}')
    .replaceAll('Authentication successful', '{title}')
    .replace('    \n  </main>', '    {details}\n  </main>');
  assert(template.includes('{details}'));
  writeFileSync(new URL('../src/provider/local/setup/oauth_page.html', import.meta.url), template);
}

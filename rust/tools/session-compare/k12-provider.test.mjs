import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { provider } from './provider.mjs';

test('K12 loopback fixtures return classifier, Decisions and image responses', async () => {
  const root = mkdtempSync(join(tmpdir(), 'felan-k12-provider-'));
  const i = { agent: root, env: {} }, records = [];
  const examples = [
    ['typesafe-system-one', 'systemone', { id: 'classification', answers: { verdict: { type: 'noul', noul: 0.8 } } }],
    ['openai-decisions', 'decisions', { answers: [{ name: 'verdict', type: 'predicate', probability: 0.8 }] }],
    ['openrouter-images', 'chat/completions', { id: 'image-output', choices: [{ message: { images: [{ image_url: 'data:image/png;base64,YQ==' }] } }] }],
  ];
  const scripts = examples.map(([fixtureApi, , fixtureResponse]) => ({ fixtureApi, fixtureResponse }));
  const fixture = await provider(i, scripts, records, 'k12');
  try {
    const config = JSON.parse(readFileSync(join(root, 'models.json'), 'utf8'));
    const base = config.providers.m1.baseUrl;
    assert.match(base, /^http:\/\/127\.0\.0\.1:\d+\/v1$/);
    for (const [, path, expected] of examples) {
      const response = await fetch(`${base}/${path}`, {
        method: 'POST', headers: { authorization: 'Bearer local-fixture', 'content-type': 'application/json' },
        body: JSON.stringify({ model: 'non-chat-fixture' }),
      });
      assert.equal(response.status, 200);
      assert.deepEqual(await response.json(), expected);
    }
    fixture.verify();
    assert.equal(records.length, examples.length);
  } finally {
    fixture.close();
    rmSync(root, { recursive: true, force: true });
  }
});

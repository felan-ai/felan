import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';

if (process.versions.node !== '22.23.4') throw new Error('Use Node 22.23.4.');

const origin = 'http://127.0.0.1:8000';
const templates = {
  'effort-fixture': { chat_template_caps: { reasoning_effort_levels: ['none', 'low', 'medium', 'xhigh'] } },
  'toggle-fixture': { chat_template: '{% if enable_thinking %}' },
};
globalThis.fetch = async (input, init) => {
  const url = new URL(input);
  assert.equal(url.origin, origin);
  assert.equal(init?.method ?? 'GET', 'GET');
  if (url.pathname === '/models') {
    return Response.json({ data: Object.keys(templates).map(id => ({ id, status: { value: 'loaded' } })) });
  }
  assert.equal(url.pathname, '/props');
  assert.equal(url.searchParams.get('autoload'), 'false');
  const props = templates[url.searchParams.get('model')];
  assert(props);
  return Response.json(props);
};

const pi = new URL('../../../original/apps/felan/node_modules/@earendil-works/pi-coding-agent/dist/extensions/llama/provider.js', import.meta.url);
const { createLlamaProvider } = await import(pi);
const { provider } = createLlamaProvider();
await provider.refreshModels({
  allowNetwork: true, signal: AbortSignal.timeout(2000),
  credential: { type: 'api_key', key: 'local-fixture', env: { LLAMA_BASE_URL: origin } },
  publish: ({ update }) => { update(); return true; },
});
const models = provider.getModels().map(({ id, name, reasoning, thinkingLevelMap }) => ({ id, name, reasoning, thinkingLevelMap }));
assert.equal(models.length, Object.keys(templates).length);
writeFileSync(new URL('./thinking-models.json', import.meta.url), JSON.stringify(models, null, 2) + '\n');
console.log(`Recorded ${models.length} llama.cpp models`);

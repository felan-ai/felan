import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

assert.equal(process.version, 'v22.23.4');
const temp = await mkdtemp('/tmp/felan-discretestack-overlays-');
try {
  for (const key of Object.keys(process.env)) {
    if (/^(PI_|FELAN_|DISCRETESTACK_)/.test(key)) delete process.env[key];
  }
  for (const [key, dir] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'felan', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(temp, dir);
    await mkdir(process.env[key]);
  }
  process.env.PI_OFFLINE = '1';
  globalThis.fetch = async () => { throw Error('Unexpected network request'); };
  const packages = new URL('../../../original/packages/', import.meta.url);
  const [{ default: activate }, { ModelRuntime }, { ModelRegistry }] = await Promise.all([
    import(new URL('ext-discretestack/dist/index.js', packages)),
    import(new URL('agent-core/dist/index.js', packages)),
    import(new URL('agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/model-registry.js', packages)),
  ]);
  const provider = 'discretestack';
  const baseUrl = 'http://127.0.0.1:12345/v1';
  const cases = [
    { name: 'native provider without models.json' },
    { name: 'provider base URL and compat plus a matching model override', overlay: {
      name: 'Overlay display name', baseUrl, compat: { supportsDeveloperRole: true },
      modelOverrides: { 'discretestack-max': { name: 'Overlay Max', maxTokens: 16384, cost: { output: 0.3 },
        thinkingLevelMap: { high: 'max' }, compat: { supportsDeveloperRole: false }, headers: { 'X-Model': 'fixture-model' } } },
    } },
    { name: 'custom model upserts precede overrides', overlay: {
      baseUrl, api: 'openai-completions', compat: { supportsStore: true },
      models: [{ id: 'discretestack-compact', name: 'Replacement' }, { id: 'local-extra', name: 'Extra', maxTokens: 2048 }],
      modelOverrides: { 'local-extra': { name: 'Final', maxTokens: 1024 }, 'missing': { name: 'No model created' } },
    } },
    { name: 'a malformed overlay falls back to native models', overlay: { oauth: 'radius' } },
  ];
  for (const [index, c] of cases.entries()) {
    const dir = join(temp, String(index));
    await mkdir(dir);
    const modelsPath = join(dir, 'models.json');
    if (c.overlay) await writeFile(modelsPath, JSON.stringify({ providers: { [provider]: c.overlay } }));
    const runtime = await ModelRuntime.create({ authPath: join(dir, 'auth.json'), modelsPath, refreshOnCreate: false });
    const registry = new ModelRegistry(runtime);
    await activate(registry);
    await registry.refresh({ allowNetwork: false, providers: [provider] });
    c.error = registry.getError() ?? null;
    c.models = registry.getAll().filter(m => m.provider === provider).map(m => project(m));
    assert.ok(c.models.length >= 2, c.name);
  }
  const path = new URL('overlays.json', import.meta.url);
  const bytes = JSON.stringify(cases, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(path, bytes);
  else assert.equal(await readFile(path, 'utf8'), bytes, 'DiscreteStack overlay recording changed');
  console.log(`DiscreteStack: ${cases.length} overlay cases, ${cases.reduce((n, c) => n + c.models.length, 0)} models.`);
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND') throw error;
  console.log('Skipping regeneration: built Felan or Pi 1.10.0 is missing.');
} finally {
  await rm(temp, { recursive: true, force: true });
}

function project(m) {
  const keys = ['id', 'name', 'api', 'provider', 'baseUrl', 'reasoning', 'thinkingLevelMap', 'input', 'inputLimits', 'cost', 'promptCache',
    'contextWindow', 'maxTokens', 'samplingParams', 'samplingParamsByThinkingLevel', 'headers', 'compat', 'type'];
  return Object.fromEntries(keys.map(key => [key, m[key]]));
}

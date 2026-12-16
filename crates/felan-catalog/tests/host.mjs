import { existsSync } from 'node:fs';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const [mode, agentDir] = process.argv.slice(2);
const app = new URL('../../../original/apps/felan/', import.meta.url);
const dist = new URL('dist/providers/', app);
const pi = new URL('node_modules/@earendil-works/pi-coding-agent/dist/core/', app);

function skip(path) {
  console.error(`Skipping host parity: required original dist is missing: ${path}`);
  process.exit(77);
}

async function load(path) {
  if (!existsSync(path)) skip(path.pathname);
  try {
    return await import(path.href);
  } catch (error) {
    if (error.code === 'ERR_MODULE_NOT_FOUND') skip(error.message);
    throw error;
  }
}

async function result(operation) {
  try {
    return { ok: await operation() };
  } catch (error) {
    return { error: error.message };
  }
}

const cost = {
  input: 1.25, output: 2, cacheRead: 0.1, cacheWrite: 0, imageOutput: 0.04,
  tiers: [{ input: 2, output: 3, cacheRead: 0, cacheWrite: 0, imageOutput: 99, inputTokensAbove: 100 }],
};
const makeModel = (provider, id, fields = {}) => ({
  id, name: id, api: 'fake-completions', provider, baseUrl: 'https://fake.invalid',
  input: ['text', 'image'], cost, headers: { 'X-Private': 'made-up' }, compat: { fake: false }, ...fields,
});
const makeText = (provider, id) => makeModel(provider, id, {
  reasoning: true, contextWindow: 2048, maxTokens: 103,
  thinkingLevelMap: { high: 'large', unknown: 'discard', off: null, minimal: 'tiny' },
});
const ref = ({ provider, id }) => ({ provider, id });

async function listing() {
  const { createLocalModelsService } = await load(new URL('models.js', dist));
  const { default: hostModels } = await load(new URL('host-models.js', dist));
  const text = [makeText('fake-a', 'vendor/shared'), makeText('fake-b', 'vendor/shared'), makeText('fake-a', 'other')];
  const images = [
    makeModel('fake-b', 'other-image', { type: 'image', output: ['image'] }),
    makeModel('fake-a', 'vendor/shared', { type: 'image', output: ['image'] }),
  ];
  const runtime = {
    getAvailable: async () => text,
    getAvailableOfType: async type => type === 'image' ? images : [],
    completeSimple: async model => ({ stopReason: 'stop', ...ref(model) }),
    generateImages: async model => ({ stopReason: 'stop', ...ref(model) }),
  };
  const scope = [ref(text[0]), ref(text[1])];
  const session = createLocalModelsService({ modelRuntime: runtime, sessionId: 'made-up', getAllowedModels: () => scope });
  const host = await hostModels.create({ signal: new AbortController().signal,
    services: { get: () => ({ agentDir, modelRuntime: runtime }) } });
  await host.activate();
  try {
    const models = host.implementations[0].value;
    const references = [ref(text[0]), ref(text[1]), ref(text[2]), { ...ref(text[0]), id: 'VENDOR/shared' }, { ...ref(text[0]), id: '\ufeff' }];
    const providers = [undefined, 'fake-a', 'fake-b', 'FAKE-A', ' ', '\u0085', '\ufeff'];
    return { text, images, scope, references, providers,
      cases: await Promise.all(providers.map(async provider => ({
        scopedText: await result(() => session.getAvailable(provider)),
        scopedImages: await result(() => session.getAvailableOfType('image', provider)),
        hostText: await result(() => models.getAvailable(provider)),
        hostImages: await result(() => models.getAvailableOfType('image', provider)),
      }))),
      resolved: await Promise.all(references.map(async reference => ({
        text: await result(async () => ref(await session.completeSimple(reference, {}))),
        image: await result(async () => ref(await session.generateImages(reference, {}))),
      }))),
    };
  } finally {
    await host.dispose();
  }
}

async function defaults() {
  const { FELAN_DEFAULT_MODEL_PER_PROVIDER, acquireFelanModelDefaults } = await load(new URL('model-defaults.js', dist));
  const { selectLocalClassifierModel } = await load(new URL('classifier.js', dist));
  const { findInitialModel } = await load(new URL('model-resolver.js', pi));
  const text = [makeText('unknown', 'one'), makeText('openai', 'gpt-5.6-sol'), makeText('anthropic', 'claude-opus-5'), makeText('fake-saved', 'two'),
    makeText('radius', 'gemini-4-carbon'), makeText('radius', 'deepseek-v4.1-flash'), makeText('radius', 'gpt-6.2-sol')];
  const settings = { defaultProvider: text[3].provider, defaultModelId: text[3].id, defaultThinkingLevel: 'high' };
  const levels = { 'fake-saved/two': 'low', 'unknown/one': 'minimal' };
  const options = [
    { scopedModels: [{ model: text[0], thinkingLevel: 'off' }], ...settings, modelThinkingLevels: levels },
    { scopedModels: [{ model: text[0] }], ...settings, modelThinkingLevels: levels },
    { scopedModels: [{ model: text[0] }], ...settings, modelThinkingLevels: levels, isContinuing: true },
    { ...settings },
    { ...settings, configuredAuth: false, available: [0, 1, 2] },
    { ...settings, defaultModelId: 'missing', available: [0, 1, 2] },
    { available: [0, 3] },
    { available: [] },
    { available: [4, 6, 5] },
  ];
  const classifiers = [
    makeModel('fake-a', 'jev/other'), makeModel('fake-b', 'other/JEV-beta'),
    makeModel('openrouter', 'typesafe/jev-1.13'), makeModel('typesafe', 'jev-latest'),
  ].map(model => ({ ...model, type: 'classifier' }));
  const classifierCases = [
    { configured: 'auto', indices: [0, 1, 2, 3] },
    { configured: 'auto', indices: [0, 1, 2] },
    { configured: 'auto', indices: [0, 1] },
    { configured: 'fake-a/jev/other', indices: [0, 1, 2, 3] },
    { configured: 'fake-a/missing', indices: [0, 1] },
    { configured: 'fake-a/missing', indices: [] },
  ];
  const release = await acquireFelanModelDefaults();
  try {
    const answers = await Promise.all(options.map(async input => {
      const { configuredAuth = true, available = [0, 1, 2], ...options } = input;
      const { model, thinkingLevel } = await findInitialModel({ scopedModels: [], ...options, modelRuntime: {
        getModel: (provider, id) => text.find(model => model.provider === provider && model.id === id),
        hasConfiguredAuth: () => configuredAuth,
        getAvailableSnapshot: () => available.map(index => text[index]),
      } });
      return { model: model ? ref(model) : null, thinkingLevel };
    }));
    const classifierAnswers = classifierCases.map(({ configured, indices }) => {
      const { model, warnings } = selectLocalClassifierModel(indices.map(index => classifiers[index]), configured);
      return { model: model ? ref(model) : null, warnings };
    });
    return { defaults: Object.entries(FELAN_DEFAULT_MODEL_PER_PROVIDER), text, options, answers, classifiers, classifierCases, classifierAnswers };
  } finally {
    release();
  }
}

async function cache() {
  const { FileModelsStore, InMemoryCodingAgentModelsStore } = await load(new URL('models-store.js', pi));
  const path = join(agentDir, 'models-store.json');
  const file = new FileModelsStore(path);
  const memory = new InMemoryCodingAgentModelsStore();
  const missing = (await file.read('absent')) ?? null;
  const created = await readFile(path, 'utf8');
  const one = { models: [makeText('fake-a', 'chat'), makeModel('fake-a', 'image', { type: 'image' })], lastModified: 1e15, etag: 'W/"demo"' };
  const two = { models: [makeModel('fake-b', 'judge', { type: 'classifier' })], checkedAt: 1e-7, unknown: { '12': 'a', '2': 'b', label: '雪' } };
  const seed = '\ufeff' + JSON.stringify({ 'fake-a': one, '12': two, keep: { models: [] } });
  await writeFile(path, seed);
  const fromBom = await file.read('fake-a');
  for (const store of [file, memory]) {
    await store.write('2', one);
    await store.write('12', two);
    await store.delete('fake-a');
  }
  const memoryResults = [(await memory.read('2')) ?? null, (await memory.read('12')) ?? null, (await memory.read('fake-a')) ?? null];
  const after = await readFile(path, 'utf8');
  return { missing, created, one, two, seed, fromBom, memoryResults, after };
}

console.log(JSON.stringify(await { listing, defaults, cache }[mode]()));

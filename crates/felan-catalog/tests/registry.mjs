import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { ai, core, inReferenceEnvironment } from '../scripts/reference.mjs';

await inReferenceEnvironment(async dir => {
  const { ModelRuntime } = await import(new URL('model-runtime.js', core));
  const { ModelRegistry } = await import(new URL('model-registry.js', core));
  const { AuthStorage } = await import(new URL('auth-storage.js', core));
  const { InMemoryCodingAgentModelsStore } = await import(new URL('models-store.js', core));
  const { builtinProviders, getBuiltinModelDataGeneratedAt } = await import(new URL('providers/all.js', ai));
  const openai = builtinProviders().find(p => p.id === 'openai');
  const firstClassifier = openai.getAllModels().find(m => m.type === 'classifier').id;
  const openrouter = builtinProviders().find(p => p.id === 'openrouter');
  const firstImage = openrouter.getAllModels().find(m => m.type === 'image').id;
  const gpt = openai.getModels().find(m => m.id === 'gpt-4.1');
  const copilot = builtinProviders().find(p => p.id === 'github-copilot');
  const copilotModel = copilot.getModels().find(m => m.headers?.['User-Agent']).id;
  const source = provider => JSON.stringify({ providers: provider });
  const simple = (patch = {}) => ({
    api: 'openai-completions', baseUrl: 'https://fixture.invalid/v1', models: [{ id: 'm' }], ...patch,
  });
  const cases = [
    {
      name: 'custom defaults, BOM, line comments, trailing commas and URL strings', providers: ['mine'],
      source: `\uFEFF{ // comment\n"providers": { "mine": { "api": "openai-completions", "baseUrl": "https://fixture.invalid/v1", "models": [{"id":"m",},],},},}`,
      refs: [['mine', 'm']],
    },
    {
      name: 'ordered upsert, fallback defaults, per-model endpoints and first definition headers', providers: ['mine'],
      source: source({ mine: { apiKey: 'fixture-key', models: [
        { id: 'm', api: 'openai-completions', baseUrl: 'https://first.invalid/v1', headers: { 'X-Which': 'first' } },
        { id: 'extra', name: 'Other model' },
        { id: 'm', name: 'Replaced', headers: { 'X-Which': 'last' } },
        { id: 'response', api: 'openai-responses', baseUrl: 'https://response.invalid/v1' },
        { id: 'same-api', api: 'openai-responses' },
        { id: 'fallback' },
      ] } }),
      refs: [['mine', 'm'], ['mine', 'extra'], ['mine', 'same-api'], ['mine', 'fallback']],
    },
    {
      name: 'built-in provider compat, non-chat behavior and replacement metadata', providers: ['openai', 'openrouter'],
      source: source({ openrouter: { baseUrl: 'https://openrouter.invalid/v9', compat: { supportsStore: true }, modelOverrides: { [firstImage]: { name: 'ignored-name' } } },
        openai: {
        name: 'Local OpenAI', api: 'openai-completions', baseUrl: 'https://openai.invalid/v9',
        compat: { supportsStore: false, chatTemplateArgs: { alpha: 1 } },
        models: [{ id: 'gpt-4.1', name: 'Replacement' }, { id: 'new', baseUrl: 'https://special.invalid' }],
        modelOverrides: { 'chat-latest': { maxTokens: 32, api: 'ignored-api', baseUrl: 'ignored-url', cost: { output: 13 } },
          [firstClassifier]: { name: 'ignored-name' }, [firstImage]: { name: 'ignored-name' },
          'gpt-4.1': { name: 'Override after replacement', reasoning: true } },
      } }),
      env: { OPENAI_API_KEY: 'fixture-ambient' },
      refs: [['openai', 'chat-latest'], ['openai', 'gpt-4.1'], ['openai', 'new'], ['openai', firstClassifier, 'classifier'], ['openrouter', firstImage, 'image']],
    },
    {
      name: 'inherited endpoint and adapter use matching built-in model first', providers: ['openrouter'],
      source: source({ openrouter: { models: [{ id: '~anthropic/claude-fable-latest' }, { id: 'fallback' }, { id: 'same-api', api: 'anthropic-messages' }] } }),
      refs: [['openrouter', '~anthropic/claude-fable-latest'], ['openrouter', 'fallback'], ['openrouter', 'same-api']],
    },
    {
      name: 'nested compatibility, sampling, input limits, pricing, thinking and cache merges', providers: ['mine'],
      source: source({ mine: simple({
        compat: { supportsStore: true, openRouterRouting: { order: ['provider'] }, chatTemplateArgs: { a: 1 } },
        models: [{ id: 'm', reasoning: true, input: ['text', 'image'], thinkingLevelMap: { high: 'hi', low: 'lo' },
          compat: { openRouterRouting: { only: ['model'] }, chatTemplateArgs: { b: 2 } },
          inputLimits: { images: { maxBytes: 150, resize: { maxWidth: 400, maxHeight: 500 } } },
          cost: { cacheWrite: 5, input: 1, output: 2, cacheRead: 3, imageOutput: 4 },
          promptCache: { maxDuration: '5m' }, samplingParams: { temperature: 0.9, stop: ['stop'] },
          samplingParamsByThinkingLevel: { low: { top_p: 1, a: 2 }, high: { nested: { old: 1 } } },
        }],
        modelOverrides: { m: { name: 'Merged', reasoning: false, thinkingLevelMap: { high: null, xhigh: 'extra' },
          cost: { input: 8, cacheRead: 0, tiers: [{ inputTokensAbove: 100, input: 7, output: 6, cacheRead: 2, cacheWrite: 5 }] },
          compat: { openRouterRouting: { order: ['override'] }, chatTemplateArgs: { b: 3, c: 4 } },
          inputLimits: { images: { maxCount: 2, resize: { maxHeight: 900 } } },
          promptCache: { maxDuration: '1h' }, contextWindow: 89, maxTokens: 40,
          samplingParams: { temperature: 0.2 },
          samplingParamsByThinkingLevel: { high: { nested: { new: 2 } }, low: { a: 6 }, minimal: { min: 0 } },
        } },
      }) }), refs: [['mine', 'm']],
    },
    {
      name: 'environment escaping, configured key and staged header precedence', providers: ['mine'],
      source: source({ mine: simple({ apiKey: 'a-${FIXTURE_KEY}-$FIXTURE_SECOND-$$-$!-\u2603', authHeader: true,
        headers: { 'X-First': 'provider', 'X-Case': 'provider-case', authorization: 'lowercase', Authorization: 'replaced', 'X-Empty': '' },
        models: [{ id: 'm', headers: { 'X-Which': 'definition', 'x-case': '${FIXTURE_HEADER}', 'X-Literal': '${invalid-name} $0 ${' } }],
        modelOverrides: { m: { headers: { 'X-Which': 'override', 'X-Extra': '$$A-$!foo' } } },
      }) }), env: { FIXTURE_KEY: 'key', FIXTURE_SECOND: 'second', FIXTURE_HEADER: 'header' }, refs: [['mine', 'm']],
    },
    {
      name: 'stored key and env win over configured key and ambient env', providers: ['openai'],
      source: source({ openai: { apiKey: '$MISSING_CONFIGURED_KEY', authHeader: true, headers: { 'X-Provider': '$TEST_VALUE' },
        modelOverrides: { 'gpt-4.1': { headers: { 'X-Model': '$TEST_VALUE' } } } } }),
      env: { OPENAI_API_KEY: 'fixture-ambient', TEST_VALUE: 'ambient' },
      credentials: { openai: { type: 'api_key', key: 'stored-${TEST_VALUE}', env: { TEST_VALUE: 'stored' } } },
      refs: [['openai', 'gpt-4.1']],
    },
    {
      name: 'explicit key and env override a stored key and credential env', providers: ['mine'],
      source: source({ mine: simple({ apiKey: '$MISSING_CONFIGURED_KEY', authHeader: true, headers: { 'X-Provider': '$TEST_VALUE' },
        modelOverrides: { m: { headers: { 'X-Model': '$TEST_VALUE' } } } }) }),
      env: { TEST_VALUE: 'ambient' }, credentials: { mine: { type: 'api_key', key: 'stored', env: { TEST_VALUE: 'stored' } } },
      overrides: { apiKey: 'explicit', env: { TEST_VALUE: 'request' } }, refs: [['mine', 'm']],
    },
    {
      name: 'stored credential type blocks configured and ambient fallback', providers: ['mine'],
      source: source({ mine: simple({ apiKey: 'configured', authHeader: true }) }),
      credentials: { mine: { type: 'oauth', access: 'fixture', refresh: 'fixture', expires: Number.MAX_SAFE_INTEGER } },
      refs: [['mine', 'm']],
    },
    {
      name: 'headers-only Anthropic auth and missing bearer injection key', providers: ['anthropic'],
      source: source({ anthropic: { authHeader: true } }), env: { ANTHROPIC_AUTH_TOKEN: 'fixture-token' },
      refs: [['anthropic', 'claude-haiku-4-5']],
    },
    {
      name: 'host-derived OAuth endpoint, provider headers and built-in model headers', providers: ['github-copilot'],
      source: source({ 'github-copilot': { authHeader: true,
        headers: { 'User-Agent': 'provider-only', 'X-Provider-Env': '$TEST_OAUTH' },
        modelOverrides: { [copilotModel]: { headers: { 'editor-version': 'model-only', 'X-Model-Env': '$TEST_OAUTH' } } },
      } }),
      credentials: { 'github-copilot': { type: 'oauth', access: 'fixture;proxy-ep=proxy.fixture.invalid;', refresh: 'unused',
        expires: Number.MAX_SAFE_INTEGER, env: { TEST_OAUTH: 'credential' } } },
      hostAuth: { apiKey: 'fixture;proxy-ep=proxy.fixture.invalid;', baseUrl: 'https://api.fixture.invalid' },
      env: { TEST_OAUTH: 'ambient' }, refs: [['github-copilot', copilotModel]],
    },
    {
      name: 'command errors follow Pi diagnostics even when no shell is available', providers: ['mine'],
      source: source({ mine: simple({ apiKey: '!' }) }), refs: [['mine', 'm']],
    },
    {
      name: 'compatibility fallback preserves header case and labels header errors as model errors', providers: ['mine', 'broken'],
      source: source({ mine: simple({ headers: { 'X-Test': 'provider' }, modelOverrides: { m: { headers: { 'x-test': 'model' } } } }),
        broken: simple({ authHeader: true, headers: { 'X-Required': '$NONE' } }) }),
      refs: [['mine', 'm'], ['broken', 'm']],
    },
    {
      name: 'different errors for missing environment in key, provider header and model header', providers: ['key', 'provider', 'model'],
      source: source({ key: simple({ apiKey: '$NONE-${MISSING}-$NONE' }), provider: simple({ apiKey: 'fixture', headers: { 'X-Need': '$NONE' } }),
        model: simple({ apiKey: 'fixture', modelOverrides: { m: { headers: { 'X-Need': '$NONE' } } } }) }),
      refs: [['key', 'm'], ['provider', 'm'], ['model', 'm']],
    },
    {
      name: 'bad providers fall back independently while valid providers survive', providers: ['base', 'api', 'openai', 'valid', 'oauth', 'empty'],
      source: source({ base: { api: 'openai-completions', models: [{ id: 'm' }] },
        api: { baseUrl: 'https://fixture.invalid', models: [{ id: 'm' }] },
        openai: { name: 'Rejected' }, valid: simple(), oauth: { oauth: 'radius' }, empty: { models: [], modelOverrides: {} } }),
      refs: [['base', 'm'], ['api', 'm'], ['openai', 'gpt-4.1'], ['valid', 'm']],
    },
    {
      name: 'custom Radius aliases precede other custom providers and inherit default gateway models', providers: ['mine', 'radius-default', 'radius-custom'],
      source: source({ mine: simple(), 'radius-default': { oauth: 'radius', baseUrl: 'https://radius.pi.dev/v1/', authHeader: true },
        'radius-custom': { name: 'Private Radius', oauth: 'radius', baseUrl: 'https://private.invalid/v1', models: [{ id: 'remote', api: 'pi-messages' }] } }),
      env: { RADIUS_API_KEY: 'fixture-radius-key' }, refs: [['radius-default', 'deepseek-v4.1-flash'], ['radius-default', 'balanced'], ['radius-custom', 'balanced'], ['radius-custom', 'remote']],
    },
    {
      name: 'retired Radius ID and exact lookup of new image and classifier models', providers: [], source: source({}),
      refs: [['radius', 'balanced'], ['radius', 'flux-3-1-image', 'image'], ['openrouter', 'cloudflare/clef-2', 'classifier'],
        ['openrouter', 'google/gemini-nano-banana-3', 'image'], ['openrouter', 'black-forest-labs/flux-3-1-image', 'image'],
        ['openrouter', 'liquid/d1.2-ultra', 'classifier']],
    },
    {
      name: 'OAuth-only built-in keeps OAuth unless a configured API key is supplied', providers: ['openai-codex'],
      source: source({ 'openai-codex': { baseUrl: 'https://codex.invalid' } }), refs: [],
    },
    {
      name: 'cache is the inherited base before applying overlays', providers: ['openai'],
      source: source({ openai: { modelOverrides: { 'cache-only': { name: 'Cached override' } }, models: [{ id: 'sequel', api: 'cache-api' }] } }),
      store: { openai: { lastModified: getBuiltinModelDataGeneratedAt() + 1, checkedAt: 1,
        models: [{ ...gpt, id: 'cache-only', api: 'cache-api', baseUrl: 'https://cache.invalid/v1' }] } },
      refs: [['openai', 'cache-only'], ['openai', 'sequel']],
    },
    {
      name: 'saved OpenRouter image APIs migrate before custom models are applied', providers: ['openrouter'],
      source: source({ openrouter: { models: [{ id: 'custom-image-api', api: 'openrouter-images', baseUrl: 'https://fixture.invalid/v1' }] } }),
      store: { openrouter: { models: [{ ...openrouter.getAllModels().find(m => m.type === 'image'), api: 'openrouter-images' }], checkedAt: 1 } },
      refs: [['openrouter', firstImage, 'image'], ['openrouter', 'custom-image-api']],
    },
    { name: 'schema errors discard the whole overlay', providers: ['openai', 'mine'],
      source: source({ openai: { baseUrl: 'https://not-applied.invalid' }, mine: simple({ models: [{ id: 'm', maxTokens: 0 }] }) }),
      refs: [['openai', 'gpt-4.1'], ['mine', 'm']], phaseOnly: true },
    { name: 'invalid JSON block comment is not a Pi extension', providers: ['openai'],
      source: '{ /* comment */ "providers": {} }', phaseOnly: true, refs: [] },
  ];
  for (const test of cases) {
    Object.assign(process.env, test.env);
    try {
      const modelsPath = join(dir, 'models.json');
      await writeFile(modelsPath, test.source);
      const modelsStore = new InMemoryCodingAgentModelsStore();
      for (const [id, entry] of Object.entries(test.store ?? {})) {
        await modelsStore.write(id, entry);
      }
      const runtime = await ModelRuntime.create({ modelsPath, modelsStore, credentials: AuthStorage.inMemory(test.credentials),
        allowModelNetwork: false, refreshOnCreate: Boolean(test.store) });
      const registry = new ModelRegistry(runtime);
      const selectedProviders = test.providers.map(id => {
        const p = registry.getProvider(id);
        return [id, p ? {
          definition: { id: p.id, name: p.name, baseUrl: p.baseUrl, headers: p.headers, auth: p.auth },
          order: (p.getAllModels?.() ?? p.getModels()).map(m => [m.type ?? 'chat', m.id]),
        } : null];
      });
      const results = [];
      for (const [p, id, type = 'chat'] of test.refs) {
        const model = registry.findOfType(type, p, id);
        let auth;
        if (model && type === 'chat') {
          if (test.overrides) {
            const result = await runtime.getAuth(model, test.overrides);
            auth = result ? { ok: true, ...result.auth, env: result.env } : null;
          } else {
            auth = await registry.getApiKeyAndHeaders(model);
          }
        }
        results.push({ model: model ?? null, auth });
      }
      const providerOrder = [...new Set(registry.getAll().map(m => m.provider))];
      test.expected = { selectedProviders, providerOrder, results, diagnostic: test.phaseOnly ? registry.getError().split(/[:\n]/u)[0] : registry.getError() ?? null };
    } finally {
      for (const key of Object.keys(test.env ?? {})) delete process.env[key];
    }
  }
  process.stdout.write(JSON.stringify(cases));
});

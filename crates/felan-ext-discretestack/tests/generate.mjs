import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';

const packages = new URL('../../../original/packages/', import.meta.url);
const extensionEntry = new URL('ext-discretestack/dist/index.js', packages);
const providerEntry = new URL('ext-discretestack/dist/provider.js', packages);
const coreEntry = new URL('agent-core/dist/index.js', packages);
const write = process.argv.includes('--write');

async function main() {
  const temp = await mkdtemp('/tmp/felan-discretestack-oracle-');
  try {
    for (const [key, dir] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'felan', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
      process.env[key] = `${temp}/${dir}`;
      await mkdir(process.env[key]);
    }
    process.env.PI_OFFLINE = '1';
    delete process.env.PI_CACHE_RETENTION;
    await Promise.all([extensionEntry, providerEntry, coreEntry].map((entry) => access(entry)));
    const fixture = await record(temp);
    const path = new URL('reference.json', import.meta.url);
    const bytes = JSON.stringify(fixture, null, 2) + '\n';
    if (write) await writeFile(path, bytes);
    else if (await readFile(path, 'utf8') !== bytes) throw Error(`Stale fixture: ${path.pathname}`);
    console.log(`DiscreteStack: ${fixture.entries.length} entries, ${fixture.authCases.length} auth cases, ${fixture.chatCases.length} chat cases, one login.`);
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
}

async function record(temp) {
  const unexpectedFetch = async () => { throw Error('Unexpected network request'); };
  globalThis.fetch = unexpectedFetch;
  const extension = await import(extensionEntry);
  const data = await import(providerEntry);
  const { ModelRuntime, getSupportedThinkingLevels } = await import(coreEntry);
  const {
    DISCRETESTACK_API_KEY_ENV: keyVar,
    DISCRETESTACK_BASE_URLS: baseUrls,
    DISCRETESTACK_KEY_TYPE_ENV: typeVar,
    DISCRETESTACK_MODELS: models,
    DISCRETESTACK_PROVIDER_ID: id,
    DISCRETESTACK_PROVIDER_NAME: name,
  } = data;
  const entries = [];
  for (const [entry, activate] of [['default', extension.default], ['factory', extension.createDiscreteStackExtension()]]) {
    const providers = [];
    await activate({ registerProvider: (provider) => providers.push({
      id: provider.id, name: provider.name, modelIds: provider.getModels().map(({ id }) => id), loginName: provider.auth.apiKey.name,
    }) });
    entries.push({ entry, providers });
  }
  let sequence = 0;
  const credential = (key, type) => ({ type: 'api_key', key, ...(type === undefined ? {} : { env: { [typeVar]: type } }) });
  const env = (key, type) => ({ [keyVar]: key, ...(type === undefined ? {} : { [typeVar]: type }) });
  const userEnv = env('fake-environment-key');
  const providerEnv = env('fake-environment-key', 'provider');
  const storedProvider = credential('fake-stored-key', 'provider');
  const setEnv = (values) => {
    for (const key of [keyVar, typeVar]) {
      if (key in values) process.env[key] = values[key];
      else delete process.env[key];
    }
  };
  async function runtimeFor(input, path = `${temp}/auth-${sequence++}.json`, writeCredential = true) {
    setEnv(input.env ?? {});
    if (input.credential && writeCredential) await writeFile(path, JSON.stringify({ [id]: input.credential }));
    const runtime = await ModelRuntime.create({ authPath: path, modelsPath: null, refreshOnCreate: false });
    runtime.registerNativeProvider(extension.createDiscreteStackProvider());
    if (input.runtimeKey !== undefined) await runtime.setRuntimeApiKey(id, input.runtimeKey);
    await runtime.refresh({ allowNetwork: false, providers: [id] });
    return runtime;
  }
  const authCases = [];
  for (const input of [
    { name: 'absent' },
    { name: 'empty environment key', env: env('', 'bogus') },
    { name: 'environment personal', env: userEnv },
    { name: 'explicit personal type', env: env('fake-environment-key', 'user') },
    { name: 'empty environment type', env: env('fake-environment-key', '') },
    { name: 'environment provider', env: providerEnv },
    { name: 'logged-in personal key', env: providerEnv, credential: credential('fake-stored-key') },
    { name: 'stored provider', env: userEnv, credential: storedProvider },
    { name: 'empty stored key blocks fallback', env: userEnv, credential: credential('', 'bogus') },
    { name: 'missing stored key blocks fallback', env: userEnv, credential: { type: 'api_key' } },
    { name: 'unsupported stored credential blocks fallback', env: userEnv, credential: { type: 'oauth', access: 'fake-oauth-key', refresh: 'fake-refresh-key', expires: 0 } },
    { name: 'runtime key wins', env: providerEnv, credential: storedProvider, runtimeKey: 'fake-runtime-key' },
    { name: 'invalid environment type stays available', env: env('fake-environment-key', 'personal') },
    { name: 'invalid stored type stays available', env: userEnv, credential: credential('fake-stored-key', 'personal') },
    { name: 'explicit key ignores stored and ambient type', env: providerEnv, credential: storedProvider, options: { apiKey: 'fake-explicit-key' } },
    { name: 'empty explicit key blocks fallback', env: providerEnv, credential: storedProvider, options: { apiKey: '' } },
    { name: 'explicit key with its own type', env: userEnv, options: { apiKey: 'fake-explicit-key', env: { [typeVar]: 'provider' } } },
    { name: 'stored type can be overridden per request', credential: storedProvider, options: { env: { [typeVar]: '' } } },
    { name: 'ambient request overlay', env: userEnv, options: { env: providerEnv } },
    { name: 'empty ambient overlay falls back', env: providerEnv, options: { env: env('', '') } },
  ]) {
    const runtime = await runtimeFor(input);
    const expected = {
      check: await runtime.checkAuth(id) ?? null,
      status: runtime.getProviderAuthStatus(id),
      available: (await runtime.getAvailable(id)).map(({ id }) => id),
    };
    try {
      expected.auth = await runtime.getAuth(id, input.options) ?? null;
    } catch (error) {
      expected.error = { message: error.message, cause: error.cause?.message };
    }
    authCases.push({ input, expected });
  }
  const pending = await runtimeFor({});
  setEnv(userEnv);
  await pending.refresh({ allowNetwork: false, providers: [id] });
  const afterRefresh = {
    check: await pending.checkAuth(id),
    status: pending.getProviderAuthStatus(id),
    auth: await pending.getAuth(id),
  };
  const loginPath = `${temp}/login.json`;
  const runtime = await runtimeFor({}, loginPath);
  const prompts = [];
  const loggedIn = await runtime.login(id, 'api_key', {
    prompt: async (prompt) => { prompts.push(prompt); return 'fake-login-key'; },
    notify() {},
  });
  const persisted = JSON.parse(await readFile(loginPath, 'utf8'))[id];
  const reopened = await runtimeFor({ env: providerEnv }, loginPath, false);
  const login = { prompts, credential: loggedIn, persisted, auth: await reopened.getAuth(id), status: reopened.getProviderAuthStatus(id) };
  const context = { messages: [{ role: 'user', content: 'Say OK', timestamp: 0 }] };
  const chunk = { choices: [{ index: 0, delta: { content: 'OK' }, finish_reason: 'stop' }] };
  const sse = `data: ${JSON.stringify(chunk)}\n\ndata: [DONE]\n\n`;
  const [max, compact] = models.map(({ id }) => id);
  const chatCases = [];
  for (const input of [
    { name: 'user endpoint', env: userEnv, model: max },
    { name: 'provider endpoint', env: providerEnv, model: max },
    { name: 'resolved credentials replay', credential: storedProvider, model: compact, replayAuth: true },
    { name: 'first session partition', env: providerEnv, model: max, options: { sessionId: 'session-a' } },
    { name: 'second session partition', env: providerEnv, model: max, options: { sessionId: 'session-b' } },
    { name: 'no cache partition when cache is disabled', env: providerEnv, model: max, options: { sessionId: 'session-a', cacheRetention: 'none' } },
    ...[max, compact].flatMap((model) => [undefined, 'minimal', 'high'].map((reasoning) => ({
      name: `${model} effort ${reasoning ?? 'default'}`, model, env: userEnv, options: { reasoning },
    }))),
    { name: 'no credential', model: max },
    { name: 'invalid credential type', model: max, env: env('fake-environment-key', 'personal') },
  ]) {
    const runtime = await runtimeFor(input);
    input.options = { maxTokens: 32, maxRetries: 0, ...input.options };
    const options = { ...input.options };
    if (input.replayAuth) {
      const resolved = await runtime.getAuth(id);
      Object.assign(options, { apiKey: resolved.auth.apiKey, env: resolved.env });
    }
    const requests = [];
    globalThis.fetch = async (...args) => {
      const request = new Request(...args);
      const headers = Object.fromEntries(['authorization', 'x-session-id', 'x-session-affinity', 'session_id'].map((key) => [key, request.headers.get(key)]));
      requests.push({ method: request.method, url: request.url, headers, body: await request.text() });
      return new Response(sse, { headers: { 'content-type': 'text/event-stream' } });
    };
    const result = await runtime.streamSimple(runtime.getModel(id, input.model), context, options).result();
    globalThis.fetch = unexpectedFetch;
    const { stopReason, content, errorMessage } = result;
    chatCases.push({ input, requests, result: { stopReason, content, errorMessage } });
  }
  return { data: { id, name, keyVar, typeVar, baseUrls, models, levels: models.map(getSupportedThinkingLevels) }, entries, login, authCases, afterRefresh, context, sse, chatCases };
}

try {
  await main();
} catch (error) {
  const missingDist = ['ENOENT', 'ERR_MODULE_NOT_FOUND'].includes(error.code) && error.message.includes('/dist/');
  if (write || !missingDist) throw error;
  console.log(`Skipping live DiscreteStack oracle: a built TypeScript package is missing. ${error.message}`);
}

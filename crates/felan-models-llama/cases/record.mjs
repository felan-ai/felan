import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdir, mkdtemp, readdir, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { cases } from './inputs.mjs';

assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22 to record.');
const packageRoot = fileURLToPath(new URL('../../../original/node_modules/.pnpm/', import.meta.url));
const pi = (await readdir(packageRoot)).find(name => name.startsWith('@earendil-works+pi-coding-agent@1.10.0_'));
assert.ok(pi, 'Install the existing workspace before recording.');
const piModules = join(packageRoot, pi, 'node_modules/@earendil-works');
const extension = join(piModules, 'pi-coding-agent/dist/extensions/llama');
const fixedTime = 1760000000456;
const defaultLlama = 'http://127.0.0.1:9931';
const nativeFetch = globalThis.fetch;
const oldNow = Date.now;
const root = await mkdtemp('/tmp/felan-llama-record-');
let active;
let origins;
let gone;

function rewrite(value, entries) {
  if (typeof value === 'string') {
    for (const [needle, replacement] of entries) value = value.replaceAll(needle, replacement);
  } else if (Array.isArray(value)) {
    return value.map(item => rewrite(item, entries));
  } else if (value !== null && typeof value === 'object') {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, rewrite(item, entries)]));
  }
  return value;
}

const bind = async (server) => {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return `http://127.0.0.1:${server.address().port}`;
};
const stop = async (server) => {
  if (!server.listening) return;
  server.closeAllConnections();
  await new Promise((ok, reject) => server.close(err => err ? reject(err) : ok()));
};
const wait = (ms, response) => new Promise(ok => {
  const finish = () => { clearTimeout(timer); response.off('close', finish); ok(); };
  const timer = setTimeout(finish, ms);
  response.once('close', finish);
});

async function handle(request, response) {
  let body = '';
  for await (const chunk of request) body += chunk.toString('utf8');
  const route = `${request.method} ${request.url}`;
  active.requests.push({ method: request.method, path: request.url, headers: Object.fromEntries(
    ['authorization', 'content-type'].filter(name => request.headers[name] !== undefined).map(name => [name, request.headers[name]])),
  body: body || null });
  if (active.requests.length === active.requestCount) active.allRequests.resolve();
  const script = active.routes[route]?.shift();
  if (!script) {
    active.unexpected.push(route);
    response.writeHead(500).end();
    return;
  }
  if (script.abort) { active.cancellation.abort(); return; }
  if (script.hang) return;
  if (script.afterProgress) await active.progress.promise;
  if (script.afterRequests) await active.allRequests.promise;
  if (script.delay) await wait(script.delay, response);
  const text = script.json === undefined ? script.text ?? '' : JSON.stringify(script.json);
  const headers = { ...script.headers };
  if (script.cut) headers['content-length'] = String(Buffer.byteLength(text) + 32);
  response.writeHead(script.status ?? 200, headers);
  if (script.cut) {
    response.write(text);
    await wait(100, response);
    response.destroy();
  } else if (script.chunks) {
    for (const text of script.chunks) response.write(text);
    response.end();
  } else {
    response.end(text);
  }
}

const server = () => createServer((request, response) => handle(request, response).catch(err => response.destroy(err)));
const llama = server();
const hf = server();
const closed = createServer();

try {
  const bin = join(root, 'bin');
  await mkdir(bin);
  for (const cli of ['claude', 'agy']) await writeFile(join(bin, cli), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
  for (const key of Object.keys(process.env)) delete process.env[key];
  Object.assign(process.env, {
    HOME: root, TMPDIR: root, PATH: bin, FELAN_DEPENDENCY_INSTALLS: 'deny', PI_OFFLINE: '1',
    FELAN_AGENT_DIR: join(root, 'felan'), PI_CODING_AGENT_DIR: join(root, 'pi'),
  });
  const llamaUrl = await bind(llama);
  const hfUrl = await bind(hf);
  gone = await bind(closed);
  await stop(closed);
  origins = new Map([['$LLAMA', llamaUrl], ['$HF', hfUrl], ['$GONE', gone]]);
  globalThis.fetch = (input, options) => {
    assert.ok(active, 'No fixture is running');
    const url = new URL(input);
    if (url.origin === defaultLlama) {
      assert.equal(active.name, 'login-default', 'Unexpected use of default llama.cpp address');
      return nativeFetch(`${llamaUrl}${url.pathname}${url.search}`, { ...options, redirect: 'error' });
    }
    if (![llamaUrl, hfUrl, gone].includes(url.origin)) {
      active?.unexpected.push(url.origin);
      throw new Error(`Blocked non-fixture destination: ${url.origin}`);
    }
    return nativeFetch(input, { ...options, redirect: 'error' });
  };
  Date.now = () => fixedTime;

  const load = name => import(pathToFileURL(join(extension, `${name}.js`)).href);
  const [{ LlamaClient, formatBytes, llamaInferenceUrl, normalizeLlamaServerUrl }, { HuggingFaceClient, findHuggingFaceToken }, { createLlamaProvider }, { getSupportedThinkingLevels }] =
    await Promise.all([...['client', 'huggingface', 'provider'].map(load), import(pathToFileURL(join(piModules, 'pi-ai/dist/models.js')).href)]);

  async function runCase(test, tokenHome) {
    const a = rewrite(test.args, origins);
    const updates = [];
    const requests = [];
    const unexpected = [];
    const routes = structuredClone(test.routes);
    const cancellation = new AbortController();
    const progress = Promise.withResolvers();
    const requestCount = Object.values(routes).reduce((count, replies) => count + replies.length, 0);
    active = { name: test.name, routes, requests, unexpected, cancellation, progress, requestCount, allRequests: Promise.withResolvers() };
    process.env.HOME = root;
    if (a.envUrl !== undefined) process.env.LLAMA_BASE_URL = a.envUrl;
    if (a.envKey !== undefined) process.env.LLAMA_API_KEY = a.envKey;
    if (a.aborted) cancellation.abort();
    const signal = cancellation.signal;
    const update = value => { updates.push(value); progress.resolve(); };
    const ctx = { env: async key => ({ LLAMA_BASE_URL: a.envUrl, LLAMA_API_KEY: a.envKey })[key] };
    async function run() {
      switch (test.op) {
        case 'normalize': return normalizeLlamaServerUrl(a.value);
        case 'inference': return llamaInferenceUrl(a.value);
        case 'bytes': return a.values.map(formatBytes);
        case 'token': {
          await mkdir(tokenHome, { recursive: true });
          for (const [path, content] of Object.entries(a.files)) {
            const fullPath = join(tokenHome, path);
            await mkdir(dirname(fullPath), { recursive: true });
            await writeFile(fullPath, content);
          }
          process.env.HOME = tokenHome;
          const env = Object.fromEntries(Object.entries(a.env).map(([key, value]) => [key, key === 'HF_TOKEN' ? value : resolve(tokenHome, value)]));
          return findHuggingFaceToken(env);
        }
        case 'search': case 'details': {
          const client = new HuggingFaceClient(a.token, a.base ?? `${hfUrl}/hf///`);
          return test.op === 'search' ? client.search(a.query, signal) : client.details(a.model, signal);
        }
        case 'set': case 'check': case 'resolve': case 'login': case 'refresh': {
          const { provider, setCatalog } = createLlamaProvider();
          const auth = provider.auth.apiKey;
          const snapshot = () => ({ chat: provider.getModels(), classifiers: provider.getAllModels().slice(provider.getModels().length) });
          switch (test.op) {
            case 'set':
              setCatalog(a.catalog, a.base, { routerAutoload: a.autoload });
              return snapshot();
            case 'check': return auth.check({ ctx, credential: a.credential });
            case 'resolve': return auth.resolve({ ctx, credential: a.credential });
            case 'login': return auth.login({ signal, prompt: async ({ type }) => type === 'secret' ? a.enteredKey : a.enteredUrl });
            default: {
              let stored = a.stored ? { models: a.stored } : undefined;
              for (let i = 0; i < (a.refreshes ?? 1); i++) {
                await provider.refreshModels({
                  signal, allowNetwork: !a.offline, credential: a.credential, stored,
                  publish: async ({ update: publish, persist }) => {
                    if (!persist && a.rejectRestore) return false;
                    publish();
                    update({ catalog: snapshot(), ...(persist ? { persist } : {}) });
                    if (persist) stored = persist;
                    return true;
                  },
                });
              }
              if (!a.requestLevels) return;
              const model = provider.getModels()[0];
              const payloads = [];
              for (const reasoning of a.requestLevels) {
                const marker = 'Captured payload before sending';
                const result = await provider.streamSimple(model, { messages: [] }, {
                  apiKey: 'fixture-inference-key', reasoning,
                  onPayload: payload => {
                    const { reasoning_effort, chat_template_kwargs } = payload;
                    payloads.push({ reasoning_effort, chat_template_kwargs });
                    throw new Error(marker);
                  },
                }).result();
                assert.equal(result.errorMessage, marker);
              }
              return { levels: getSupportedThinkingLevels(model), payloads };
            }
          }
        }
        default: {
          const client = new LlamaClient(a.base ?? `${llamaUrl}/llama/v1`, a.key);
          switch (test.op) {
            case 'list': return client.list({ reload: a.reload, signal });
            case 'props': return client.props({ model: a.model, signal });
            case 'watch': return client.watch(update, signal);
            case 'load_wait': return client.loadAndWait(a.model, update, signal);
            case 'unload_wait': return client.unloadAndWait(a.model, signal);
            case 'download_wait': return client.downloadAndWait(a.model, update, signal);
            default: return client[test.op](a.model, signal);
          }
        }
      }
    }
    let result;
    try { result = { value: (await run()) ?? null }; }
    catch (err) {
      if (err instanceof assert.AssertionError) throw err;
      result = { error: { name: err.name, message: err.message } };
    }
    finally {
      progress.resolve();
      delete process.env.LLAMA_BASE_URL;
      delete process.env.LLAMA_API_KEY;
    }
    assert.deepEqual(unexpected, [], `${test.name} sent unexpected requests`);
    for (const [route, unused] of Object.entries(routes)) assert.equal(unused.length, 0, `${test.name} left unused replies for ${route}`);
    const replacements = [...origins].map(([key, value]) => [value, key]);
    replacements.push([new URL(gone).host, '$GONE_HOST']);
    return { ...test, expected: rewrite({ requests, updates, ...result }, replacements) };
  }

  async function record(round) {
    const lines = [];
    for (const test of cases) lines.push(JSON.stringify(await runCase(test, join(root, round, test.name))));
    return `${lines.join('\n')}\n`;
  }
  const first = await record('first');
  const second = await record('second');
  assert.equal(first, second, 'recordings differ');
  await writeFile(new URL('./recorded.jsonl', import.meta.url), first);
  for (const module of new Set(cases.map(test => test.module))) console.log(`${module}: ${cases.filter(test => test.module === module).length} cases recorded twice`);
} finally {
  globalThis.fetch = nativeFetch;
  Date.now = oldNow;
  try { await Promise.all([stop(llama), stop(hf)]); }
  finally { await rm(root, { recursive: true, force: true }); }
}

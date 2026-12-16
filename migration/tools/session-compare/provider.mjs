import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { EventEmitter, once } from 'node:events';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { copyFileSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';
import { zstdDecompressSync } from 'node:zlib';
import { llamaFixture } from './llama-fixture.mjs';
import { proxyFixture } from './proxy-fixture.mjs';
import { anthropic, bedrock, google, mistral, responses } from './provider-streams.mjs';

const endpoints = {
  'openai-completions': '/v1/chat/completions',
  'openai-responses': '/v1/responses',
  'openai-codex-responses': '/v1/codex/responses',
  'anthropic-messages': '/v1/messages?beta=true',
  'google-generative-ai': model => `/v1/models/${encodeURIComponent(model)}:streamGenerateContent?alt=sse`,
  'google-vertex': model => `/v1/publishers/google/models/${encodeURIComponent(model)}:streamGenerateContent?alt=sse`,
  'bedrock-converse-stream': model => `/model/${encodeURIComponent(model)}/converse-stream`,
  'mistral-conversations': '/v1/chat/completions',
  'pi-messages': '/v1/messages',
  'typesafe-system-one': '/v1/systemone',
  'openai-decisions': '/v1/decisions',
  'openrouter-images': '/v1/chat/completions',
};
const binaryApi = 'bedrock-converse-stream';
const dotenvKey = 'FELAN_COMPARE_PROVIDER_KEY';
const googleApi = api => api === 'google-generative-ai' || api === 'google-vertex';
const syntheticEnvKey = {
  'google-generative-ai': 'GEMINI_API_KEY', 'google-vertex': 'GOOGLE_CLOUD_API_KEY',
  'bedrock-converse-stream': 'AWS_BEARER_TOKEN_BEDROCK', 'mistral-conversations': 'MISTRAL_API_KEY',
  'pi-messages': 'RADIUS_API_KEY',
};
const codexToken = ['e30', Buffer.from(JSON.stringify({
  'https://api.openai.com/auth': { chatgpt_account_id: 'fixture-account' },
})).toString('base64'), 'fixture'].join('.');
const k7Headers = [
  'content-encoding', 'anthropic-beta', 'anthropic-version', 'openai-beta', 'originator',
  'chatgpt-account-id', 'session-id', 'x-client-request-id',
];

export async function provider(i, scripts, records, host = 'm1', titles = [], {
  contextWindow = 128000, input = ['text'], inputLimits, settings = {}, providerName = 'm1', modelId = 'script', extraModels = [],
  api = 'openai-completions', extraProviders = {}, shellKey = false, refuseUpgrade = false, compat,
  reasoning = false, promptCache, cost = { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, fixtureAuth, catalogDiscovery, llama, stallUpgrade = false, proxy = false,
  hostConfig, cloudflareChat = false, discreteStackOverlay = false,
} = {}) {
  if (hostConfig !== undefined) {
    assert(hostConfig instanceof URL && hostConfig.protocol === 'file:', 'Expected an explicit fixture host file URL');
    copyFileSync(hostConfig, i.host);
  }
  const router = llama && llamaFixture(i, llama, records);
  const gateway = providerName === 'cloudflare-ai-gateway';
  const cloudflarePath = gateway ? '/fixture-account/fixture-gateway' : '/fixture-account';
  if (cloudflareChat) {
    assert(gateway || providerName === 'cloudflare-workers-ai');
    assert.equal(api, 'openai-completions');
    assert.deepEqual(extraProviders, {});
  }
  let failure, next = 0, titleIndex = 0;
  let connectionCount = 0, refusals = 0, requestCount = 0;
  const pending = scripts.slice();
  const catalogReplies = catalogDiscovery?.replies.slice() ?? [];
  const hasTitle = ['k4', 'k4-title', 'packaged'].includes(host);
  if (hasTitle) mkdirSync(join(i.agent, 'storage/agent/savings/v1'), { recursive: true, mode: 0o700 });
  const model = {
    id: modelId,
    name: 'Script',
    reasoning,
    input,
    ...(inputLimits === undefined ? {} : { inputLimits }),
    contextWindow,
    maxTokens: 4096,
    cost,
    ...(promptCache === undefined ? {} : { promptCache }),
    ...(compat === undefined ? {} : { compat }),
  };
  const configs = {
    [providerName]: { api, shellKey, fixtureAuth, models: [model, ...extraModels.map((extra) => ({ ...model, ...extra }))] },
    ...Object.fromEntries(Object.entries(extraProviders).map(([name, config]) => [name, {
      api: config.api, shellKey: config.shellKey, fixtureAuth: config.fixtureAuth, models: config.models.map((extra) => ({ ...model, ...extra })),
    }])),
  };
  for (const config of Object.values(configs)) assert(Object.hasOwn(endpoints, config.api), 'Unsupported fixture API');
  const apis = new Map(Object.values(configs).flatMap(config => config.models.map(m => [m.id, config.api])));
  const pathModels = new Map([...apis].flatMap(([model, api]) =>
    typeof endpoints[api] === 'function' ? [[endpoints[api](model), model]] : []));
  const gates = new EventEmitter(), released = new Set();
  const http = createServer((req, res) => {
    void serve(req, res).catch((e) => {
      failure = e;
      res.destroy();
    });
  });
  const connections = new Map();
  const stalled = new Set();
  let stalls = 0, tunnel;
  let ws;
  if (Object.values(configs).some(config => config.api === 'openai-codex-responses')) {
    const pi = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/package.json', import.meta.url);
    const { WebSocketServer } = createRequire(realpathSync(pi))('ws');
    ws = new WebSocketServer({ noServer: true });
    http.on('upgrade', (req, socket, head) => {
      try {
        assert.equal(req.url, endpoints['openai-codex-responses']);
        assert(req.headers.authorization === `Bearer ${codexToken}`, 'Unexpected fixture authentication for WebSocket');
        const headers = selectedHeaders(req);
        if (stallUpgrade) {
          stalls++;
          records.push({ method: req.method, path: req.url, headers, upgrade: 'stalled' });
          stalled.add(socket);
          const limit = setTimeout(() => {
            failure ??= Error('Provider WebSocket peer did not time out before the default connect timeout');
            socket.destroy();
          }, 10000);
          socket.on('error', () => socket.destroy());
          socket.on('close', () => { clearTimeout(limit); stalled.delete(socket); });
          socket.resume();
          return;
        }
        if (refuseUpgrade) {
          refusals++;
          records.push({ method: req.method, path: req.url, headers, upgrade: 'refused' });
          socket.end('HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n');
          return;
        }
        ws.handleUpgrade(req, socket, head, (connection) => {
          const ordinal = ++connectionCount;
          records.push({ method: req.method, path: req.url, headers, connection: ordinal });
          connections.set(ordinal, connection);
          connection.on('close', () => connections.delete(ordinal));
          connection.on('error', e => { failure ??= e; });
          connection.on('message', (buffer, binary) => {
            void serveFrame(connection, ordinal, buffer, binary).catch(e => {
              failure ??= e;
              connection.terminate();
            });
          });
        });
      } catch (e) {
        failure ??= e;
        socket.destroy();
      }
    });
  }
  function selectedHeaders(req) {
    return Object.fromEntries(
      ['accept', 'content-type', ...(host === 'k7' ? k7Headers : [])]
        .filter((k) => req.headers[k]).map((k) => [k, req.headers[k]]),
    );
  }
  function nextScript(model) {
    next++;
    const index = pending.findIndex(reply => reply.model === undefined || reply.model === model);
    return index >= 0 ? pending.splice(index, 1)[0] : undefined;
  }
  async function serveFrame(connection, ordinal, buffer, binary) {
    assert(!binary, 'Expected a WebSocket text frame');
    const body = buffer.toString('utf8');
    records.push({ connection: ordinal, body });
    const number = ++requestCount;
    const request = JSON.parse(body);
    assert.equal(request.type, 'response.create');
    assert.equal(apis.get(request.model), 'openai-codex-responses');
    const script = nextScript(request.model);
    assert.equal(script?.connection, ordinal, `Unexpected WebSocket connection for request ${next}`);
    assert.equal(request.previous_response_id, script.previousResponse, `Unexpected continuation for request ${next}`);
    gates.emit('request');
    const state = { get destroyed() { return connection.readyState !== connection.OPEN; } };
    if (script.startAfter !== undefined) await waitForRelease(script.startAfter, connection, state);
    if (state.destroyed) return;
    const parts = streamParts(script.parts, connection, state);
    await responses(state, request.model, number, parts, script.finish, script.usage, true,
      (type, data) => connection.send(JSON.stringify({ type, ...data })));
  }
  async function serve(req, res) {
    if (router && await router.serve(req, res)) return;
    if (catalogDiscovery && req.method === 'GET') {
      const path = new URL(req.url, 'http://127.0.0.1').pathname;
      assert(path === '/v1/config' || path === '/v1/models/user' || path === '/v1/key'
        || path.startsWith('/api/models/providers/'), 'Unexpected catalog endpoint');
      const reply = catalogReplies.shift();
      assert.equal(req.url, reply?.path, 'Unexpected catalog request');
      assert(req.headers.authorization === (reply.key ? `Bearer ${reply.key}` : undefined), 'Unexpected catalog authentication');
      records.push({ method: req.method, path: req.url, headers: selectedHeaders(req), body: '' });
      const { radiusModels, body, status = 200, headers } = reply;
      res.writeHead(status, { 'content-type': 'application/json', ...headers });
      res.end(JSON.stringify(radiusModels ? { baseUrl: 'http://127.0.0.1/v1', models: radiusModels } : body));
      return;
    }
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const bytes = Buffer.concat(chunks);
    const encoding = req.headers['content-encoding'];
    assert(encoding === undefined || encoding === 'zstd', 'Unexpected provider request encoding');
    const body = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true })
      .decode(encoding === 'zstd' ? zstdDecompressSync(bytes) : bytes);
    const headers = selectedHeaders(req);
    const request = JSON.parse(body);
    const responsesSystem = request.input?.[0]?.role === 'system' ? request.input[0].content : undefined;
    const title = hasTitle && [request.messages?.[0]?.content, request.instructions, responsesSystem]
      .some(text => typeof text === 'string' && text.startsWith('Generate a concise navigation title for this work session.'));
    const requestModel = pathModels.get(req.url) ?? request.model;
    let script;
    if (title) script = { parts: [{ text: titles[titleIndex++] ?? 'Scripted session title' }] };
    else script = nextScript(requestModel);
    const number = ++requestCount;
    records.push({ method: req.method, path: req.url, headers, body,
      ...(encoding === 'zstd' && { bodyBase64: bytes.toString('base64') }),
    });
    gates.emit('request');
    const requestApi = apis.get(requestModel) ?? (script?.fixtureApi || api);
    const route = endpoints[requestApi];
    const expectedRoute = typeof route === 'function' ? route(requestModel) : route;
    if (!script || script.connection !== undefined || req.method !== 'POST' || req.url !== (cloudflareChat ? cloudflarePath + expectedRoute : expectedRoute)) {
      throw Error(`Unexpected provider request ${number}: ${req.method} ${req.url} for model ${requestModel}`);
    }
    if (cloudflareChat) {
      assert.equal(req.headers.authorization, gateway ? undefined : 'Bearer local-fixture');
      assert.equal(req.headers['cf-aig-authorization'], gateway ? 'Bearer local-fixture' : undefined);
    }
    if (router && requestModel !== modelId) router.checkInference(req);
    if (fixtureAuth === 'dotenv') {
      assert(req.headers.authorization === 'Bearer local-fixture', 'Unexpected fixture .env authentication');
    }
    if (host === 'k7' || host === 'k12') {
      const key = requestApi === 'openai-codex-responses' ? codexToken : 'local-fixture';
      const valid = googleApi(requestApi) ? req.headers['x-goog-api-key'] === key
        : requestApi === 'anthropic-messages' ? req.headers['x-api-key'] === key : req.headers.authorization === `Bearer ${key}`;
      assert(valid,
        `Unexpected fixture authentication for request ${number}`);
    }
    if (script.offeredTools || script.absentTools) {
      const names = new Set((request.tools ?? []).map(tool => tool.function?.name ?? tool.name));
      for (const name of script.offeredTools ?? []) assert(names.has(name), `Expected tool ${name}`);
      for (const name of script.absentTools ?? []) assert(!names.has(name), `Unexpected tool ${name}`);
    }
    if (script.memorySummary !== undefined) {
      assert(request.messages?.some(message => message.role === 'user' && Array.isArray(message.content) &&
        message.content.some(part => part.type === 'text' && part.text.startsWith('<memory>\n') &&
          part.text.includes(`\n${script.memorySummary}\n`))), 'Expected the fixture summary in memory context');
    }
    if (script.startAfter !== undefined) await waitForRelease(script.startAfter, res);
    if (res.destroyed) return;
    if (script.providerError) {
      res.writeHead(400, { 'content-type': 'application/json', ...script.providerError.headers });
      res.end(JSON.stringify(script.providerError.body));
      return;
    }
    if (script.unauthorized) {
      res.writeHead(401, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: { message: script.unauthorized, type: 'invalid_request_error', code: 'invalid_api_key' } }));
      return;
    }
    if (script.error) {
      res.writeHead(400, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: { message: script.error, code: 'context_length_exceeded' } }));
      return;
    }
    if (script.startDelay !== undefined) {
      // The first byte makes the daemon start the assistant message. A reply that starts inside the
      // daemon's 25 ms projection interval records an order no real provider produces.
      assert(Number.isInteger(script.startDelay) && script.startDelay > 0 && script.startDelay <= 1000, 'Invalid start delay');
      await sleep(script.startDelay, undefined, { ref: false });
      if (res.destroyed) return;
    }
    if (['typesafe-system-one', 'openai-decisions', 'openrouter-images'].includes(requestApi)) {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify(script.fixtureResponse));
      return;
    }
    const parts = streamParts(script.parts, res);
    if (requestApi === binaryApi) {
      res.writeHead(200, { 'content-type': 'application/vnd.amazon.eventstream', 'x-amzn-requestid': `bedrock_fixture_${number}` });
      return bedrock(res, parts, script.finish, script.usage);
    }
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    if (requestApi === 'pi-messages') {
      const emit = value => res.write(`data: ${JSON.stringify(value)}\n\n`);
      emit({ type: 'start' });
      let index = 0;
      for await (const part of parts) {
        if (part.tool) {
          const toolCall = { type: 'toolCall', id: part.id, name: part.tool, arguments: part.args };
          emit({ type: 'toolcall_start', contentIndex: index, id: part.id, toolName: part.tool });
          emit({ type: 'toolcall_delta', contentIndex: index, delta: JSON.stringify(part.args) });
          emit({ type: 'toolcall_end', contentIndex: index, toolCall });
        } else {
          emit({ type: 'text_start', contentIndex: index });
          emit({ type: 'text_delta', contentIndex: index, delta: part.text });
          emit({ type: 'text_end', contentIndex: index, content: part.text });
        }
        index++;
      }
      if (!res.destroyed) {
        emit({ type: 'done', reason: script.finish === 'tool_calls' ? 'toolUse' : 'stop', usage: { input: 12, output: 3, cacheRead: 0, cacheWrite: 0, totalTokens: 15, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } } });
        res.end();
      }
      return;
    }
    if (googleApi(requestApi)) return google(res, requestModel, number, parts, script.finish, script.usage);
    if (requestApi === 'mistral-conversations') return mistral(res, requestModel, number, parts, script.finish, script.usage);
    if (requestApi === 'anthropic-messages') return anthropic(res, request.model, number, parts, script.finish, script.usage);
    if (requestApi !== 'openai-completions') {
      await responses(res, request.model, number, parts, script.finish, script.usage, requestApi === 'openai-codex-responses');
      if (!res.destroyed) res.end();
      return;
    }
    function emit(delta, finish_reason = null, usage) {
      res.write(
        'data: ' +
          JSON.stringify({
            id: 'm1-completion',
            object: 'chat.completion.chunk',
            created: 1,
            model: 'script',
            choices: [{ index: 0, delta, finish_reason }],
            ...(usage && { usage }),
          }) + '\n\n',
      );
    }
    emit({ role: 'assistant' });
    let toolIndex = 0;
    for await (const part of parts) {
      if (part.tool) {
        emit({
          tool_calls: [{
            index: toolIndex++,
            id: part.id,
            type: 'function',
            function: { name: part.tool, arguments: JSON.stringify(part.args) },
          }],
        });
      } else emit({ content: part.text });
    }
    if (res.destroyed) return;
    emit({}, script.finish ?? 'stop', script.usage ?? { prompt_tokens: 12, completion_tokens: 3, total_tokens: 15 });
    res.end('data: [DONE]\n\n');
  }
  async function waitForRelease(name, events, state = events) {
    assert(typeof name === 'string' && name.length > 0 && name !== 'request', 'Invalid provider release name');
    if (released.has(name) || state.destroyed) return;
    const abort = new AbortController();
    const close = () => abort.abort();
    events.once('close', close);
    try {
      await once(gates, name, { signal: abort.signal });
    } catch (e) {
      if (e.name !== 'AbortError') throw e;
    } finally {
      events.off('close', close);
    }
  }
  async function* streamParts(parts, events, state = events) {
    for (const part of parts) {
      if (part.after) await waitForRelease(part.after, events, state);
      if (part.delay) await sleep(part.delay, undefined, { ref: false });
      if (state.destroyed) return;
      yield part;
    }
  }
  http.listen(router?.port ?? 0, '127.0.0.1');
  await once(http, 'listening');
  function close() {
    for (const connection of connections.values()) connection.terminate();
    for (const socket of stalled) socket.destroy();
    tunnel?.close();
    ws?.close();
    http.close();
    http.closeAllConnections();
  }
  try {
    i.providerPort = http.address().port;
    const origin = `http://127.0.0.1:${i.providerPort}`;
    if (proxy) tunnel = await proxyFixture(origin, serve);
    const credentials = {};
    const providers = Object.fromEntries(Object.entries(configs).map(([name, config]) => {
      const { api, fixtureAuth } = config;
      const newApi = Object.hasOwn(syntheticEnvKey, api);
      if (fixtureAuth === 'dotenv') {
        assert(api === 'openai-completions');
        i.env[dotenvKey] = 'inherited-fixture';
      } else if (fixtureAuth !== undefined) assert(newApi && ['env', 'stored', 'missing'].includes(fixtureAuth));
      if (fixtureAuth === 'env') i.env[syntheticEnvKey[api]] = 'local-fixture';
      if (fixtureAuth === 'stored') credentials[name] = { type: 'api_key', key: 'local-fixture' };
      if (api === binaryApi) i.env.AWS_BEDROCK_FORCE_HTTP1 = '1';
      return [name, {
        baseUrl: ['anthropic-messages', binaryApi, 'mistral-conversations'].includes(api) ? origin : `${origin}/v1`,
        api,
        ...(fixtureAuth === 'dotenv' && { apiKey: '$' + dotenvKey }),
        ...(fixtureAuth === undefined && { apiKey: api === 'openai-codex-responses' ? codexToken : config.shellKey ? '!printf local-fixture' : 'local-fixture' }),
        ...(api === binaryApi && { headers: { accept: 'application/vnd.amazon.eventstream' } }),
        models: config.models,
      }];
    }));
    if (cloudflareChat) {
      providers[providerName].baseUrl = `${origin}/{CLOUDFLARE_ACCOUNT_ID}${gateway ? '/{CLOUDFLARE_GATEWAY_ID}' : ''}/v1`;
      delete providers[providerName].apiKey;
      if (gateway) {
        credentials[providerName] = { type: 'api_key', key: 'local-fixture', env: { CLOUDFLARE_ACCOUNT_ID: 'fixture-account' } };
        i.env.CLOUDFLARE_ACCOUNT_ID = 'not-the-stored-account';
        i.env.CLOUDFLARE_GATEWAY_ID = 'fixture-gateway';
      } else {
        i.env.CLOUDFLARE_ACCOUNT_ID = 'fixture-account';
        i.env.CLOUDFLARE_API_KEY = 'local-fixture';
      }
    }
    if (discreteStackOverlay) {
      assert(!Object.hasOwn(providers, 'discretestack'));
      const config = JSON.parse(readFileSync(i.host, 'utf8'));
      config.extensions.push({ package: '@felan-ai/ext-discretestack' });
      writeFileSync(i.host, JSON.stringify(config));
      providers.discretestack = {
        modelOverrides: { 'discretestack-max': { name: 'Overlay Max' } },
        models: [{ id: 'fixture-overlay', name: 'Overlay Model' }],
      };
      credentials.discretestack = { type: 'api_key', key: 'local-fixture' };
    }
    if (catalogDiscovery) {
      const alias = 'catalog-radius';
      assert(!Object.hasOwn(providers, alias), 'Radius catalog fixture owns its provider alias');
      providers[alias] = { oauth: 'radius', baseUrl: `${origin}/v1` };
      if (catalogDiscovery.offline) i.env.PI_OFFLINE = '';
      else delete i.env.PI_OFFLINE;
      if (catalogDiscovery.stored) {
        const cached = catalogDiscovery.stored.map(row => ({
          ...row, type: 'chat', provider: alias, api: 'pi-messages', baseUrl: 'http://127.0.0.1/v1',
        }));
        writeFileSync(join(i.agent, 'models-store.json'), JSON.stringify({ [alias]: { models: cached, checkedAt: 1 } }), { mode: 0o600, flag: 'wx' });
      }
    }
    if (router) router.seed(credentials);
    if (Object.keys(credentials).length) {
      writeFileSync(join(i.agent, 'auth.json'), JSON.stringify(credentials), { mode: 0o600, flag: 'wx' });
    }
    writeFileSync(join(i.agent, 'models.json'), JSON.stringify({ providers }));
    writeFileSync(join(i.agent, 'settings.json'), JSON.stringify({ defaultProvider: providerName, defaultModel: modelId, ...settings, ...(tunnel && { httpProxy: tunnel.url }) }));
  } catch (e) {
    close();
    throw e;
  }
  return {
    waitForRelease,
    async waitForRequests(count) {
      const signal = AbortSignal.timeout(20000);
      while (next < count) await once(gates, 'request', { signal });
    },
    release(name) {
      released.add(name);
      gates.emit(name);
    },
    async disconnect(ordinal) {
      const connection = connections.get(ordinal);
      assert(connection, `No open provider connection ${ordinal}`);
      const closed = once(connection, 'close', { signal: AbortSignal.timeout(20000) });
      connection.close();
      await closed;
    },
    close,
    verify() {
      if (failure) throw failure;
      router?.verify();
      tunnel?.verify();
      assert.equal(stalls, stallUpgrade ? 1 : 0, 'Unexpected number of stalled upgrades');
      assert.equal(catalogReplies.length, 0, 'Unused catalog replies');
      assert.equal(refusals, refuseUpgrade ? 1 : 0, 'Unexpected number of refused upgrades');
      assert.equal(connectionCount, Math.max(0, ...scripts.map(script => script.connection ?? 0)),
        'Unexpected number of open provider connections');
      if (next !== scripts.length) {
        throw Error(`Expected ${scripts.length} provider requests, received ${next}`);
      }
    },
  };
}

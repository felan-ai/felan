import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { EventEmitter, once } from 'node:events';
import { join } from 'node:path';
import { mkdirSync, writeFileSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';
import { zstdDecompressSync } from 'node:zlib';
import { anthropic, responses } from './provider-streams.mjs';

const endpoints = {
  'openai-completions': '/v1/chat/completions',
  'openai-responses': '/v1/responses',
  'openai-codex-responses': '/v1/codex/responses',
  'anthropic-messages': '/v1/messages?beta=true',
};
const codexToken = ['e30', Buffer.from(JSON.stringify({
  'https://api.openai.com/auth': { chatgpt_account_id: 'fixture-account' },
})).toString('base64'), 'fixture'].join('.');
const k7Headers = [
  'content-encoding', 'anthropic-beta', 'anthropic-version', 'openai-beta', 'originator',
  'chatgpt-account-id', 'session-id', 'x-client-request-id',
];

export async function provider(i, scripts, records, host = 'm1', titles = [], {
  contextWindow = 128000, settings = {}, providerName = 'm1', modelId = 'script', extraModels = [],
  api = 'openai-completions', extraProviders = {}, shellKey = false,
} = {}) {
  let failure, next = 0, titleIndex = 0;
  const pending = scripts.slice();
  if (host === 'k4' || host === 'k4-title') mkdirSync(join(i.agent, 'storage/agent/savings/v1'), { recursive: true, mode: 0o700 });
  const model = {
    id: modelId,
    name: 'Script',
    reasoning: false,
    input: ['text'],
    contextWindow,
    maxTokens: 4096,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
  };
  const configs = {
    [providerName]: { api, shellKey, models: [model, ...extraModels.map((extra) => ({ ...model, ...extra }))] },
    ...Object.fromEntries(Object.entries(extraProviders).map(([name, config]) => [name, {
      api: config.api, shellKey: config.shellKey, models: config.models.map((extra) => ({ ...model, ...extra })),
    }])),
  };
  for (const config of Object.values(configs)) assert(Object.hasOwn(endpoints, config.api), 'Unsupported fixture API');
  const apis = new Map(Object.values(configs).flatMap(config => config.models.map(m => [m.id, config.api])));
  const gates = new EventEmitter(), released = new Set();
  const http = createServer((req, res) => {
    void serve(req, res).catch((e) => {
      failure = e;
      res.destroy();
    });
  });
  async function serve(req, res) {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const bytes = Buffer.concat(chunks);
    const encoding = req.headers['content-encoding'];
    assert(encoding === undefined || encoding === 'zstd', 'Unexpected provider request encoding');
    const body = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true })
      .decode(encoding === 'zstd' ? zstdDecompressSync(bytes) : bytes);
    const headers = Object.fromEntries(
      ['accept', 'content-type', ...(host === 'k7' ? k7Headers : [])]
        .filter((k) => req.headers[k]).map((k) => [k, req.headers[k]]),
    );
    const request = JSON.parse(body);
    const responsesSystem = request.input?.[0]?.role === 'system' ? request.input[0].content : undefined;
    const title = ['k4', 'k4-title'].includes(host) && [request.messages?.[0]?.content, request.instructions, responsesSystem]
      .some(text => typeof text === 'string' && text.startsWith('Generate a concise navigation title for this work session.'));
    let script;
    if (title) script = { parts: [{ text: titles[titleIndex++] ?? 'Scripted session title' }] };
    else {
      next++;
      const index = pending.findIndex(reply => reply.model === undefined || reply.model === request.model);
      if (index >= 0) [script] = pending.splice(index, 1);
    }
    const number = records.length + 1;
    records.push({ method: req.method, path: req.url, headers, body,
      ...(encoding === 'zstd' && { bodyBase64: bytes.toString('base64') }),
    });
    gates.emit('request');
    const requestApi = apis.get(request.model) ?? api;
    if (!script || req.method !== 'POST' || req.url !== endpoints[requestApi]) {
      throw Error(`Unexpected provider request ${number}: ${req.method} ${req.url} for model ${request.model}`);
    }
    if (host === 'k7') {
      const key = requestApi === 'openai-codex-responses' ? codexToken : 'local-fixture';
      assert(requestApi === 'anthropic-messages' ? req.headers['x-api-key'] === key : req.headers.authorization === `Bearer ${key}`,
        `Unexpected fixture authentication for request ${number}`);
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
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    const parts = streamParts(script.parts, res);
    if (requestApi === 'anthropic-messages') return anthropic(res, request.model, number, parts, script.finish, script.usage);
    if (requestApi !== 'openai-completions') {
      return responses(res, request.model, number, parts, script.finish, script.usage, requestApi === 'openai-codex-responses');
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
  async function* streamParts(parts, res) {
    for (const part of parts) {
      if (part.after && !released.has(part.after)) {
        const abort = new AbortController();
        const close = () => abort.abort();
        res.once('close', close);
        try {
          await once(gates, part.after, { signal: abort.signal });
        } catch (e) {
          if (e.name !== 'AbortError') throw e;
        } finally {
          res.off('close', close);
        }
      }
      if (part.delay) await sleep(part.delay, undefined, { ref: false });
      if (res.destroyed) return;
      yield part;
    }
  }
  http.listen(0, '127.0.0.1');
  await once(http, 'listening');
  function close() {
    http.close();
    http.closeAllConnections();
  }
  try {
    const origin = `http://127.0.0.1:${http.address().port}`;
    const providers = Object.fromEntries(Object.entries(configs).map(([name, config]) => [name, {
      baseUrl: config.api === 'anthropic-messages' ? origin : `${origin}/v1`,
      api: config.api,
      apiKey: config.api === 'openai-codex-responses' ? codexToken : config.shellKey ? '!printf local-fixture' : 'local-fixture',
      models: config.models,
    }]));
    writeFileSync(join(i.agent, 'models.json'), JSON.stringify({ providers }));
    writeFileSync(join(i.agent, 'settings.json'), JSON.stringify({ defaultProvider: providerName, defaultModel: modelId, ...settings }));
  } catch (e) {
    close();
    throw e;
  }
  return {
    async waitForRequests(count) {
      const signal = AbortSignal.timeout(20000);
      while (next < count) await once(gates, 'request', { signal });
    },
    release(name) {
      released.add(name);
      gates.emit(name);
    },
    close,
    verify() {
      if (failure) throw failure;
      if (next !== scripts.length) {
        throw Error(`Expected ${scripts.length} provider requests, received ${next}`);
      }
    },
  };
}

import { createServer } from 'node:http';
import { EventEmitter, once } from 'node:events';
import { join } from 'node:path';
import { mkdirSync, writeFileSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';

export async function provider(i, scripts, records, host = 'm1', titles = [], {
  contextWindow = 128000, settings = {}, providerName = 'm1', modelId = 'script', extraModels = [],
} = {}) {
  let failure, next = 0, titleIndex = 0;
  const pending = scripts.slice();
  if (host !== 'm1') mkdirSync(join(i.agent, 'storage/agent/savings/v1'), { recursive: true, mode: 0o700 });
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
    const bytes = Buffer.concat(chunks),
      body = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
    const headers = Object.fromEntries(
      ['accept', 'content-type'].filter((k) => req.headers[k]).map((k) => [k, req.headers[k]]),
    );
    const request = JSON.parse(body);
    const title = ['k4', 'k4-title'].includes(host) && request.messages?.[0]?.content?.startsWith?.('Generate a concise navigation title for this work session.');
    let script;
    if (title) script = { parts: [{ text: titles[titleIndex++] ?? 'Scripted session title' }] };
    else {
      next++;
      const index = pending.findIndex(reply => reply.model === undefined || reply.model === request.model);
      if (index >= 0) [script] = pending.splice(index, 1);
    }
    records.push({ method: req.method, path: req.url, headers, body });
    gates.emit('request');
    if (!script || req.method !== 'POST' || req.url !== '/v1/chat/completions') {
      throw Error(`Unexpected provider request ${records.length}: ${req.method} ${req.url} for model ${request.model}`);
    }
    if (script.error) {
      res.writeHead(400, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: { message: script.error, code: 'context_length_exceeded' } }));
      return;
    }
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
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
    for (const part of script.parts) {
      if (part.after && !released.has(part.after)) {
        const abort = new AbortController();
        res.once('close', () => abort.abort());
        await once(gates, part.after, { signal: abort.signal }).catch((e) => {
          if (e.name !== 'AbortError') throw e;
        });
      }
      if (part.delay) await sleep(part.delay, undefined, { ref: false });
      if (res.destroyed) return;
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
    emit({}, script.finish ?? 'stop', script.usage ?? { prompt_tokens: 12, completion_tokens: 3, total_tokens: 15 });
    res.end('data: [DONE]\n\n');
  }
  http.listen(0, '127.0.0.1');
  await once(http, 'listening');
  const model = {
    id: modelId,
    name: 'Script',
    reasoning: false,
    input: ['text'],
    contextWindow,
    maxTokens: 4096,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
  };
  writeFileSync(
    join(i.agent, 'models.json'),
    JSON.stringify({
      providers: {
        [providerName]: {
          baseUrl: `http://127.0.0.1:${http.address().port}/v1`,
          api: 'openai-completions',
          apiKey: 'local-fixture',
          models: [model, ...extraModels.map((extra) => ({ ...model, ...extra }))],
        },
      },
    }),
  );
  writeFileSync(join(i.agent, 'settings.json'), JSON.stringify({ defaultProvider: providerName, defaultModel: modelId, ...settings }));
  return {
    async waitForRequests(count) {
      const signal = AbortSignal.timeout(20000);
      while (next < count) await once(gates, 'request', { signal });
    },
    release(name) {
      released.add(name);
      gates.emit(name);
    },
    close() {
      http.closeAllConnections();
      http.close();
    },
    verify() {
      if (failure) throw failure;
      if (next !== scripts.length) {
        throw Error(`Expected ${scripts.length} provider requests, received ${next}`);
      }
    },
  };
}

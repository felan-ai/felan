import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdirSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setImmediate as yieldIo, setTimeout as sleep } from 'node:timers/promises';
import { zstdDecompressSync } from 'node:zlib';
import { bounded, startChild } from './isolation.mjs';

export const providerName = 'm1';
export const burstSize = 64;
export const nowMs = () => Number(process.hrtime.bigint()) / 1e6;

async function serveFixture(agent, host, scripts, pace = 'shared') {
  const pending = scripts.slice(), timings = {}, shortStamps = [], overlaps = {};
  const gates = new Map();
  const completed = new Map();
  let failure;
  for (const script of scripts) {
    if (script.short !== undefined) shortStamps[script.short] = [];
    if (!script.stream || gates.has(script.model)) continue;
    if (pace === 'bytes' && script.stream.timed) completed.set(script.model, Promise.withResolvers());
    const { promise, resolve } = Promise.withResolvers();
    gates.set(script.model, { promise, resolve, arrived: 0, active: 0, peak: 0 });
  }
  const server = createServer((req, res) => {
    void serve(req, res).catch((error) => {
      failure ??= error;
      res.destroy();
    });
  });
  async function serve(req, res) {
    assert.equal(req.method, 'POST');
    assert.equal(req.url, '/v1/chat/completions');
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const bytes = Buffer.concat(chunks);
    const encoding = req.headers['content-encoding'];
    assert(encoding === undefined || encoding === 'zstd', 'Unexpected provider request encoding');
    const request = JSON.parse(new TextDecoder('utf-8', { fatal: true, ignoreBOM: true })
      .decode(encoding === 'zstd' ? zstdDecompressSync(bytes) : bytes));
    const title = host === 'packaged' && typeof request.messages?.[0]?.content === 'string'
      && request.messages[0].content.startsWith('Generate a concise navigation title for this work session.');
    const index = pending.findIndex((script) => script.model === request.model);
    const script = title ? { parts: [{ text: 'Scripted session title' }] } : index < 0 ? undefined : pending.splice(index, 1)[0];
    assert(script, `Unexpected provider request for model ${request.model}`);
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    function emit(delta, finish_reason = null, usage) {
      return res.write('data: ' + JSON.stringify({
        id: 'm1-completion', object: 'chat.completion.chunk', created: 1, model: 'script',
        choices: [{ index: 0, delta, finish_reason }], ...(usage && { usage }),
      }) + '\n\n');
    }
    emit({ role: 'assistant' });
    if (script.stream) {
      const { deltas, sessions, pause, timed } = script.stream;
      const gate = gates.get(script.model);
      if (++gate.arrived === sessions) gate.resolve();
      if (sessions > 1) await gate.promise;
      gate.peak = Math.max(gate.peak, ++gate.active);
      const trace = timed ? { writes: [], pauses: [], yieldMs: 0, writeFalse: 0, blockedAtPauseEnd: 0 } : undefined;
      let drainStart;
      if (trace) {
        trace.drainMs = 0;
        res.on('drain', () => {
          if (drainStart !== undefined) trace.drainMs += nowMs() - drainStart;
          drainStart = undefined;
        });
      }
      async function* deltasInOrder() {
        for (let i = 0; i < deltas; i++) {
          if (pause && i && i % burstSize === 0) {
            const began = nowMs();
            if (pace === 'busy' && timed) {
              // Return to the poll phase so the preceding HTTP burst can flush.
              await yieldIo();
              const spinStart = nowMs();
              trace.yieldMs += spinStart - began;
              while (nowMs() - spinStart < pause) {}
              trace.pauses.push(nowMs() - spinStart);
            } else {
              await sleep(pause, undefined, { ref: false });
              if (trace) trace.pauses.push(nowMs() - began);
            }
            if (trace && res.writableNeedDrain) trace.blockedAtPauseEnd++;
          }
          if (res.destroyed) return;
          yield i;
        }
      }
      for await (const i of deltasInOrder()) {
        const canWrite = emit({ content: 'x' });
        if (trace) {
          if (i === 0 || (i + 1) % burstSize === 0 || i === deltas - 1) trace.writes.push({ end: i + 1, at: nowMs() });
          if (!canWrite) {
            trace.writeFalse++;
            drainStart ??= nowMs();
          }
        }
      }
      if (res.destroyed) return;
      gate.active--;
      overlaps[script.model] = gate.peak;
      if (trace) timings[script.model] = trace;
    } else {
      let toolIndex = 0;
      for await (const part of script.parts) {
        if (part.delay) await sleep(part.delay, undefined, { ref: false });
        if (res.destroyed) return;
        if (part.tool) {
          emit({
            tool_calls: [{
              index: toolIndex++, id: part.id, type: 'function',
              function: { name: part.tool, arguments: JSON.stringify(part.args) },
            }],
          });
        } else {
          if (script.short !== undefined) shortStamps[script.short].push(nowMs());
          emit({ content: part.text });
        }
      }
    }
    emit({}, script.finish ?? 'stop', script.usage ?? { prompt_tokens: 12, completion_tokens: 3, total_tokens: 15 });
    res.end('data: [DONE]\n\n');
    if (pace === 'bytes') completed.get(script.model)?.resolve();
  }
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const port = server.address().port;
  const close = () => {
    server.close();
    server.closeAllConnections();
  };
  try {
    if (host === 'packaged') mkdirSync(join(agent, 'storage/agent/savings/v1'), { recursive: true, mode: 0o700 });
    const model = { name: 'Script', reasoning: false, input: ['text'], contextWindow: 128000,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } };
    const ids = [...new Set(scripts.map((script) => script.model))].filter((id) => id !== 'script');
    writeFileSync(join(agent, 'models.json'), JSON.stringify({ providers: { [providerName]: {
      baseUrl: `http://127.0.0.1:${port}/v1`, api: 'openai-completions', apiKey: 'local-fixture',
      models: [{ id: 'script', ...model, maxTokens: 4096 }, ...ids.map((id) => ({ id, ...model, maxTokens: 32_000 }))],
    } } }));
    writeFileSync(join(agent, 'settings.json'), JSON.stringify({
      defaultProvider: providerName, defaultModel: 'script', builtinExtensions: { powerline: false },
      compaction: { enabled: false, keepRecentTokens: 20 },
    }));
  } catch (error) {
    close();
    throw error;
  }
  return {
    port, close, shortStamps,
    waitForStream: (model) => completed.get(model).promise,
    read(model) {
      if (failure) throw failure;
      return { peak: overlaps[model], trace: timings[model] };
    },
    verify() {
      if (failure) throw failure;
      assert.equal(pending.length, 0, `Unused provider scripts: ${pending.map(({ model }) => model).join(', ')}`);
    },
  };
}

export async function makeProvider(fixture, host, scripts, pace) {
  if (pace !== 'process') return serveFixture(fixture.agent, host, scripts, pace);
  const child = startChild(fixture, process.execPath, [fileURLToPath(new URL('./provider-child.mjs', import.meta.url))],
    ['ignore', 'ignore', 'ignore', 'ipc']);
  const ask = (message) => bounded(Promise.race([
    once(child, 'message').then(([reply]) => {
      if (reply.error) throw new Error(reply.error);
      return reply.value;
    }),
    child.done.then((exit) => { throw new Error(`Provider child exited: ${JSON.stringify(exit)}`); }),
    new Promise((_, reject) => child.send(message, (error) => { if (error) reject(error); })),
  ]), 5000, 'Provider child reply');
  const port = await ask({ op: 'start', agent: fixture.agent, host, scripts });
  return {
    port, read: (model) => ask({ op: 'read', model }), verify: () => ask({ op: 'verify' }),
  };
}

export { serveFixture };

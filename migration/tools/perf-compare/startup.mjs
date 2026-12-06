import assert from 'node:assert/strict';
import { readFileSync, realpathSync } from 'node:fs';
import { loadavg } from 'node:os';
import { join } from 'node:path';
import { parseArgs } from 'node:util';
import { launch, resources } from './daemon.mjs';
import { bounded, cleanup, isolate } from './isolation.mjs';
import { provider } from '../session-compare/provider.mjs';
import { create, full } from './workloads.mjs';

const { values } = parseArgs({ options: {
  rust: { type: 'string' },
  baseline: { type: 'string' },
  host: { type: 'string', multiple: true },
  'create-only': { type: 'boolean' },
  'startup-spans': { type: 'boolean' },
  'warm-git': { type: 'boolean' },
  trials: { type: 'string', default: '10' },
} });
assert.equal(process.platform, 'darwin');
assert.equal(process.versions.node.split('.')[0], '22');
const binary = (path) => {
  assert(path?.startsWith('/'), 'Pass the absolute daemon path with --rust or --baseline');
  return realpathSync(path);
};
const engines = [['typescript', undefined], ['rust', binary(values.rust)]];
if (values.baseline) engines.splice(1, 0, ['baseline', binary(values.baseline)]);
const hosts = values.host ?? ['m1', 'packaged'];
assert(hosts.every((host) => ['m1', 'packaged'].includes(host)), 'Unknown host');
const markers = Array.from({ length: full.shortDeltas }, (_, index) => `zz${String(index).padStart(5, '0')}zz `);
const trials = Number(values.trials);
assert(Number.isSafeInteger(trials) && trials > 0);
const controller = new AbortController();
const { signal } = controller;
for (const name of ['SIGINT', 'SIGTERM']) process.on(name, () => controller.abort(new Error(`Interrupted by ${name}`)));

async function firstPrompt(client, session) {
  let first, final, resolve, reject, text = '';
  const completed = new Promise((ok, error) => { resolve = ok; reject = error; });
  completed.catch(() => {});
  const idle = new Set();
  let run;
  const finish = () => { if (final !== undefined && idle.has(run)) resolve(); };
  const unsubscribe = client.onFrame({
    reject,
    frame(frame) {
      if (frame.session !== session) return;
      try {
        assert.notEqual(frame.event, 'resync_required');
        if (frame.stream?.kind === 'assistant' && frame.text) {
          first ??= performance.now() - start;
          assert.equal(frame.stream.offset, text.length);
          text += frame.text;
        } else if (frame.change?.type === 'message.completed' && frame.change.message.role === 'assistant') {
          final = frame.change.message.content.filter((part) => part.type === 'text').map((part) => part.text).join('');
        } else if (frame.change?.type === 'run.updated' && frame.change.run.state === 'idle') {
          idle.add(frame.change.run.id);
        }
        finish();
      } catch (error) {
        reject(error);
      }
    },
  });
  const start = performance.now();
  try {
    const { ms, result } = await client.request('prompt', { text: 'Run turn-1.' }, session);
    run = result.runId;
    assert(run);
    finish();
    await bounded(completed, 30_000, 'First prompt completion');
    const expected = markers.join('');
    assert.equal(text, expected);
    assert.equal(final, expected);
    assert(Number.isFinite(first));
    return { ackMs: ms, firstMs: first };
  } finally {
    unsubscribe();
  }
}

async function measure(host, engine, executable, trial) {
  const fixture = isolate(host);
  let fake, daemon;
  try {
    const scripts = values['create-only'] ? [] : [{ parts: markers.map((text) => ({ delay: 5, text })) }];
    fake = await provider(fixture, scripts, [], host, [], {
      providerName: 'm1',
      settings: { builtinExtensions: { powerline: false }, compaction: { enabled: false, keepRecentTokens: 20 } },
    });
    const url = new URL(JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8')).providers.m1.baseUrl);
    assert.equal(url.hostname, '127.0.0.1');
    assert.equal(url.protocol, 'http:');
    const port = Number(url.port);
    daemon = await launch(fixture, executable, port, signal, { warmTools: Boolean(values['warm-git']) });
    const { client, pid, identity } = daemon;
    const { ms, result: { sessionId } } = await create(fixture, client);
    assert(sessionId);
    const row = { host, engine, trial, createMs: ms };
    if (!values['create-only']) {
      const { ms, result } = await client.request('attach', { expected: identity }, sessionId);
      assert.equal(result.snapshot.history.entries.filter(({ role }) => role !== 'system').length, 0);
      row.attachMs = ms;
      Object.assign(row, await firstPrompt(client, sessionId));
    } else {
      row.createRssBytes = resources(pid).rss;
    }
    if (engine === 'rust' && values['startup-spans']) {
      row.spans = readFileSync(join(fixture.root, 'startup-spans'), 'utf8').trim().split('\n').map((line) => {
        const [name, ms] = line.split('\t');
        return { name, ms: Number(ms) };
      });
    }
    client.close();
    row.peakRssBytes = await daemon.stop();
    fake.verify();
    return row;
  } finally {
    daemon?.client.close();
    fake?.close();
    await cleanup(fixture);
  }
}

console.log(JSON.stringify({
  node: process.version, loadStart: loadavg(), trials,
  createOnly: Boolean(values['create-only']), warmGit: Boolean(values['warm-git']),
}));
for (let trial = 0; trial <= trials; trial++) {
  for (const host of trial % 2 ? [...hosts].reverse() : hosts) {
    for (const [engine, executable] of trial % 2 ? [...engines].reverse() : engines) {
      signal.throwIfAborted();
      console.log(JSON.stringify(await measure(host, engine, executable, trial)));
    }
  }
}
console.log(JSON.stringify({ loadEnd: loadavg() }));

import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, utimesSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { transcript } from '../../../perf/fixtures.mjs';
import { provider } from '../session-compare/provider.mjs';
import { openClient, resources } from './daemon.mjs';
import { bounded } from './isolation.mjs';
import { statistics } from './report.mjs';

export const full = { turns: 300, deltas: 20_000, concurrentDeltas: 1600, fanout: 4, tools: 32, shortDeltas: 40 };
export const smoke = { turns: 40, deltas: 1000, concurrentDeltas: 256, fanout: 4, tools: 4, shortDeltas: 12 };
const providerName = 'm1';
const compaction = JSON.parse(
  readFileSync(new URL('../../session-cases/scenarios-native-compaction/compact-manual.json', import.meta.url), 'utf8'),
);
const compactionReplies = compaction.provider.map((reply) => reply.parts[0].text);
const compactionPrompts = compaction.steps.filter((step) => step.send?.op === 'prompt').map((step) => step.send.params.text);
const sha256 = (value) => createHash('sha256').update(value).digest('hex');
const attach = (client, daemon, session) => client.request('attach', { expected: daemon.identity }, session);
const counts = [1, 4, 16];
const firstEpoch = 1_700_000_000_000;

function seed(fixture, name, turns) {
  const timestamp = new Date(firstEpoch).toISOString();
  const folder = join(fixture.agent, 'sessions', `--${fixture.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const path = join(folder, `${name}.jsonl`);
  const rows = [{ type: 'session', id: name, version: 3, timestamp, cwd: fixture.work }];
  let parentId = null, forkEntry;
  function add(type, metadata) {
    const id = rows.length.toString(16).padStart(8, '0');
    const at = firstEpoch + rows.length;
    rows.push({ type, id, parentId, timestamp: new Date(at).toISOString(), ...metadata });
    parentId = id;
  }
  add('model_change', { provider: providerName, modelId: 'script' });
  add('thinking_level_change', { thinkingLevel: 'off' });
  for (const { role, content, timestamp } of transcript(turns)) {
    const message = { role, timestamp, content };
    if (role === 'assistant') {
      Object.assign(message, {
        api: 'openai-completions',
        provider: providerName,
        model: 'script',
        usage: {
          input: 50,
          output: 20,
          cacheRead: 0,
          cacheWrite: 0,
          totalTokens: 70,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
        },
        stopReason: content.some((part) => part.type === 'tool_call') ? 'toolUse' : 'stop',
        content: content.map((part) =>
          part.type === 'tool_call'
            ? { ...part, type: 'toolCall' }
            : part.type === 'thinking'
            ? { type: 'thinking', thinking: part.text }
            : part
        ),
      });
    } else if (role === 'tool') {
      const part = content[0];
      Object.assign(message, {
        role: 'toolResult',
        toolCallId: part.id,
        toolName: 'read',
        isError: false,
        content: [{ type: 'text', text: part.text }],
      });
    }
    add('message', { message });
    if (role === 'user') forkEntry = parentId;
  }
  writeFileSync(path, rows.map((row) => JSON.stringify(row) + '\n').join(''), { flag: 'wx', mode: 0o600 });
  utimesSync(path, new Date(firstEpoch), new Date(firstEpoch));
  return { name, branch: parentId, forkEntry };
}

export async function makeFixtureProvider(fixture, host, config, profile) {
  const scripts = [], models = new Set(), shortStamps = [], overlaps = {};
  const reply = (model, parts, finish, completionTokens = 3) => {
    if (model !== 'script') models.add(model);
    scripts.push({
      model,
      parts,
      finish,
      usage: { prompt_tokens: 12, completion_tokens: completionTokens, total_tokens: 12 + completionTokens },
    });
  };
  function stream(model, deltas, sessions = 1, pause = 1) {
    let inFlight = 0, peak = 0, arrived = 0;
    Object.defineProperty(overlaps, model, { get: () => peak });
    for (let run = 0; run < sessions; run++) {
      let waiting = false;
      reply(
        model,
        Array.from({ length: deltas }, (_, index) => ({
          ...(pause && index && index % 64 === 0 ? { delay: pause } : {}),
          get after() {
            if (index !== 0 || sessions === 1) return undefined;
            if (!waiting) {
              waiting = true;
              if (++arrived === sessions) queueMicrotask(() => instance.release(model));
            }
            return model;
          },
          get text() {
            if (index === 0) peak = Math.max(peak, ++inFlight);
            if (index === deltas - 1) inFlight--;
            return 'x';
          },
        })),
        undefined,
        deltas,
      );
    }
  }
  if (!profile || profile === 'long') stream('long', config.deltas);
  if (!profile) {
    for (let turn = 0; turn < 3; turn++) {
      const stamps = [];
      shortStamps.push(stamps);
      reply(
        'script',
        Array.from({ length: config.shortDeltas }, (_, index) => ({
          delay: 5,
          get text() {
            stamps[index] = performance.now();
            return `zz${String(index).padStart(5, '0')}zz `;
          },
        })),
        undefined,
        config.shortDeltas,
      );
    }
    stream('fanout', config.deltas);
    stream('burst', config.deltas, 1, 0);
    reply(
      'tools',
      Array.from({ length: config.tools }, (_, n) => ({ tool: 'read', args: { path: 'fixture.txt' }, id: `perf-read-${n}` })),
      'tool_calls',
    );
    reply('tools', [{ text: 'Finished reading the fixture.' }]);
    for (const text of compactionReplies) reply('compaction', [{ text }]);
  }
  for (const n of profile === 'concurrent-16' ? [16] : profile ? [] : counts) stream(`concurrent-${n}`, config.concurrentDeltas, n);
  const records = [];
  const instance = await provider(fixture, scripts, records, host, [], {
    providerName,
    extraModels: [...models].map((id) => ({ id, maxTokens: 32_000 })),
    settings: { builtinExtensions: { powerline: false }, compaction: { enabled: false, keepRecentTokens: 20 } },
  });
  try {
    const url = new URL(JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8')).providers[providerName].baseUrl);
    assert.equal(url.hostname, '127.0.0.1');
    assert.equal(url.protocol, 'http:');
    return { ...instance, port: Number(url.port), shortStamps, overlaps, requests: () => records.length };
  } catch (error) {
    instance.close();
    throw error;
  }
}

export async function makeIdleProvider(fixture, host) {
  const instance = await provider(fixture, [], [], host, [], { settings: { builtinExtensions: { powerline: false } } });
  try {
    const url = new URL(JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8')).providers[providerName].baseUrl);
    assert.equal(url.hostname, '127.0.0.1');
    return { ...instance, port: Number(url.port) };
  } catch (error) {
    instance.close();
    throw error;
  }
}

export function create(fixture, client, model) {
  return client.request('sessions.create', {
    cwd: fixture.work,
    source: 'headless',
    ...(model && { model: { provider: providerName, id: model } }),
  });
}

function observe(client, session, { expected, runOp, markers, tools }) {
  const hashes = new Map(), pendingIdle = new Map();
  const expectedHash = sha256(expected);
  let started, first, completed, run, end, frameCount = 0, offsetGaps = 0, completeOnly = 0;
  const toolIds = new Set(), markerLatencies = [];
  let resolve, reject;
  const finished = new Promise((ok, error) => {
    resolve = ok;
    reject = error;
  });
  finished.catch(() => {});
  const finish = () => {
    if (!pendingIdle.has(run) || !completed) return;
    end = Math.max(pendingIdle.get(run), completed.at);
    resolve();
  };
  const unsubscribe = client.onFrame({
    reject,
    frame(frame) {
      if (frame.session !== session) return;
      try {
        const at = performance.now(), change = frame.change;
        if (frame.event === 'resync_required' || frame.type === 'resync_required' || frame.resync) {
          throw new Error('Client received resync_required');
        }
        if (frame.stream?.kind === 'assistant' && frame.text) {
          first ??= at;
          frameCount++;
          const id = frame.stream.message;
          let state = hashes.get(id);
          if (!state) hashes.set(id, state = { hash: createHash('sha256'), length: 0 });
          if (state.length !== frame.stream.offset) offsetGaps++;
          state.length = frame.stream.offset + frame.text.length;
          state.hash.update(frame.text);
          if (markers) {
            for (const match of frame.text.matchAll(/zz(\d{5})zz /g)) markerLatencies.push(at - markers[Number(match[1])]);
          }
        } else if (change?.type === 'run.updated' && change.run.state === 'idle' && change.run.id) {
          pendingIdle.set(change.run.id, at);
        } else if (change?.type === 'stream.completion_only') completeOnly++;
        else if (change?.type === 'message.completed') {
          const message = change.message;
          if (message.role === 'tool') {
            for (const part of message.content.filter((part) => part.type === 'tool_result')) {
              assert.equal(part.isError, false, `Tool ${part.id} failed: ${part.text}`);
              assert.equal(part.text, 'A violet bicycle.\n');
              toolIds.add(part.id);
            }
          }
          if (runOp === 'compact' ? message.customType === 'felan.compaction.v1' : message.role === 'assistant') {
            const text = message.content.filter((part) => part.type === 'text').map((part) => part.text).join('');
            if (text) {
              completed = { at, hash: sha256(text), id: message.id, ...(runOp === 'compact' && { text, method: message.details?.method }) };
            }
          }
        }
        finish();
      } catch (error) {
        reject(error);
      }
    },
  });
  return {
    get first() {
      return first;
    },
    start(at) {
      started = at;
    },
    async result(id) {
      if (!id) throw new Error(`${runOp} did not return a run ID`);
      run = id;
      finish();
      await bounded(
        finished,
        30_000,
        `${runOp} completion (run=${run}, idle=${pendingIdle.has(run)}, frames=${frameCount}, final=${Boolean(completed)})`,
      );
      if (runOp === 'compact') {
        assert(completed.text.includes(expected), `Compaction summary omitted the scripted text: ${completed.text.slice(0, 300)}`);
      } else assert.equal(completed.hash, expectedHash, 'Final text differs from scripted reply');
      assert.equal(toolIds.size, tools ?? 0, 'Wrong number of successful tool calls');
      if (runOp !== 'compact') {
        assert.equal(completeOnly, 0, 'Received completion-only stream');
        assert.equal(offsetGaps, 0, 'Noncontiguous text stream');
        assert(first !== undefined, 'No assistant text frame');
        const state = hashes.get(completed.id);
        assert(state, 'Final message had no text stream');
        assert.equal(state.hash.digest('hex'), expectedHash, 'Stream text is incomplete or differs from final text');
        if (markers) assert.equal(markerLatencies.length, markers.length, 'Wrong count of provider latency marks');
      }
      return {
        end,
        firstMs: first === undefined ? undefined : first - started,
        frames: frameCount,
        textHash: completed.hash,
        method: completed.method,
        tools: toolIds.size,
        markerLatencies,
      };
    },
    unsubscribe,
  };
}

async function runGroup(daemon, groups, { label, text, op = 'prompt', expected, markers, tools }) {
  const observers = groups.map(({ clients, session }) => clients.map((c) => observe(c, session, { expected, runOp: op, markers, tools })));
  const cpu = resources(daemon.pid).cpu;
  const start = performance.now();
  observers.flat().forEach((observer) => observer.start(start));
  try {
    const replies = await Promise.all(groups.map(async ({ clients, session }, index) => {
      const params = op === 'compact' ? { instructions: 'Retain the synthetic history facts.' } : { text: text ?? `Run ${label}.` };
      const { result, ms } = await clients[0].request(op, params, session);
      return { ackMs: ms, observers: await Promise.all(observers[index].map((observer) => observer.result(result.runId))) };
    }));
    const readings = replies.flatMap((reply) => reply.observers);
    return {
      wallMs: Math.max(...readings.map((reading) => reading.end)) - start,
      cpuSeconds: resources(daemon.pid).cpu - cpu,
      replies,
      readings,
    };
  } finally {
    observers.flat().forEach((observer) => observer.unsubscribe());
  }
}

export async function streamWorkload({ fixture, daemon, signal, config, fake }, label, before) {
  const concurrent = label.startsWith('concurrent-');
  const sessions = concurrent ? Number(label.slice('concurrent-'.length)) : 1;
  const clients = label === 'fanout' ? config.fanout : 1;
  const deltaCount = concurrent ? config.concurrentDeltas : config.deltas;
  const groups = [];
  const opened = new Set();
  try {
    for (let n = 0; n < sessions; n++) {
      const { result } = await create(fixture, daemon.client, label);
      const group = { session: result.sessionId, clients: [] };
      groups.push(group);
      for (let i = 0; i < clients; i++) {
        const client = await openClient(fixture, daemon.identity, signal);
        opened.add(client);
        await attach(client, daemon, group.session);
        group.clients.push(client);
      }
    }
    await before?.();
    const stream = await runGroup(daemon, groups, { label, expected: 'x'.repeat(deltaCount) });
    const peak = fake.overlaps[label];
    assert.equal(peak, sessions, `${label} reached only ${peak} of ${sessions} concurrent provider streams`);
    return stream;
  } finally {
    for (const client of opened) client.close();
  }
}

const metric = (value, unit = 'ms') => ({ value, unit });
const median = (values) => statistics(values).median;
const lastMessage = (snapshot) => snapshot.history.entries.findLast((entry) => entry.role !== 'system')?.entryId;
const historyCheck = (snapshot, tip) => ({
  tip,
  entries: snapshot.history.entries.length,
  roles: sha256(JSON.stringify(snapshot.history.entries.map((entry) => entry.role))),
  branchAtTip: snapshot.branch === tip,
  hasCursor: Boolean(snapshot.history.cursor),
});

export const caseNames = [
  'hello',
  'host.status',
  'sessions.list',
  'sessions.create',
  'attach.empty',
  'e2e.prompt',
  'set_thinking',
  'attach.after-three-turns',
  'stream.long',
  'stream.fanout',
  'stream.burst',
  'tools.many',
  ...counts.map((n) => `stream.concurrent-${n}`),
  'attach.short',
  'attach.long',
  'fork.large',
  'resume.large',
  'compact',
  'provider.verify',
  'daemon.peak-rss',
];

export async function exercise(context, record) {
  const { fixture, daemon, signal, config, fake } = context;
  let primary, large, largeAttached;
  const { client } = daemon;
  const cwd = fixture.work;
  await record(
    'hello',
    () => ({ metrics: { 'wall': metric(daemon.helloMs), 'rss': metric(resources(daemon.pid).rss, 'bytes') }, check: 'accepted' }),
  );
  for (const op of ['host.status', 'sessions.list']) {
    await record(op, async () => {
      const samples = [];
      for (let n = -3; n < 20; n++) {
        const { result, ms } = await client.request(op, op === 'sessions.list' ? { cwd } : {});
        if (op === 'sessions.list') assert.equal(result.entries.length, 0);
        else assert.deepEqual(result.identity, daemon.identity);
        if (n >= 0) samples.push(ms);
      }
      return { metrics: { rtt: metric(median(samples)) }, check: 'accepted' };
    });
  }
  await record('sessions.create', async () => {
    const { result, ms } = await create(fixture, client);
    primary = result.sessionId;
    assert(primary, 'No created session ID');
    return { metrics: { wall: metric(ms), rss: metric(resources(daemon.pid).rss, 'bytes') }, check: 'created' };
  });
  await record('attach.empty', async () => {
    assert(primary, 'sessions.create failed');
    const { result, ms } = await attach(client, daemon, primary);
    return {
      metrics: { wall: metric(ms), snapshot: metric(Buffer.byteLength(JSON.stringify(result.snapshot)), 'bytes') },
      check: result.snapshot.history.entries.filter((entry) => entry.role !== 'system').length,
    };
  });
  await record('e2e.prompt', async () => {
    assert(primary, 'sessions.create failed');
    const expected = Array.from({ length: config.shortDeltas }, (_, index) => `zz${String(index).padStart(5, '0')}zz `).join('');
    const runs = [];
    for (let turn = 0; turn < 3; turn++) {
      runs.push(
        await runGroup(daemon, [{ clients: [client], session: primary }], {
          label: `turn-${turn + 1}`,
          expected,
          markers: fake.shortStamps[turn],
        }),
      );
    }
    return {
      metrics: {
        ack: metric(median(runs.map((run) => run.replies[0].ackMs))),
        first: metric(median(runs.map((run) => run.readings[0].firstMs))),
        'provider-to-wire': metric(median(runs.flatMap((run) => run.readings[0].markerLatencies))),
      },
      check: runs.map((run) => run.readings[0].textHash),
    };
  });
  await record('set_thinking', async () => {
    assert(primary, 'sessions.create failed');
    const timings = [];
    for (const thinking of ['low', 'medium', 'high', 'low']) timings.push((await client.request('set_thinking', { thinking }, primary)).ms);
    return { metrics: { rtt: metric(median(timings)) }, check: 'accepted' };
  });
  await record('attach.after-three-turns', async () => {
    assert(primary, 'sessions.create failed');
    const fresh = await openClient(fixture, daemon.identity, signal);
    try {
      const { result, ms } = await attach(fresh, daemon, primary);
      const entries = result.snapshot.history.entries.filter((entry) => entry.role !== 'system').length;
      assert.equal(entries, 6, 'Did not reattach after three complete turns');
      return {
        metrics: { wall: metric(ms), snapshot: metric(Buffer.byteLength(JSON.stringify(result.snapshot)), 'bytes') },
        check: entries,
      };
    } finally {
      fresh.close();
    }
  });
  for (const label of ['long', 'fanout', 'burst', ...counts.map((n) => `concurrent-${n}`)]) {
    await record(`stream.${label}`, async () => {
      const result = await streamWorkload(context, label);
      return {
        metrics: {
          wall: metric(result.wallMs),
          cpu: metric(result.cpuSeconds, 's'),
          frames: metric(result.readings.reduce((sum, item) => sum + item.frames, 0), 'frames'),
          ...(label === 'long' && { rss: metric(resources(daemon.pid).rss, 'bytes') }),
        },
        check: result.readings.map((reading) => reading.textHash),
      };
    });
  }
  await record('tools.many', async () => {
    const { result } = await create(fixture, client, 'tools');
    await attach(client, daemon, result.sessionId);
    const run = await runGroup(daemon, [{ clients: [client], session: result.sessionId }], {
      label: 'tool calls',
      expected: 'Finished reading the fixture.',
      tools: config.tools,
    });
    return { metrics: { wall: metric(run.wallMs), cpu: metric(run.cpuSeconds, 's') }, check: run.readings[0].tools };
  });
  for (const [label, turns] of [['short', 3], ['long', config.turns]]) {
    await record(`attach.${label}`, async () => {
      const seedData = seed(fixture, `perf-${label}`, turns);
      const { result, ms } = await attach(client, daemon, seedData.name);
      assert.equal(lastMessage(result.snapshot), seedData.branch, 'History did not reach the seeded tip');
      const history = historyCheck(result.snapshot, seedData.branch);
      if (turns * 4 > 256) assert(history.hasCursor, 'A paged history did not return a cursor');
      if (label === 'long') {
        large = seedData;
        largeAttached = result.attachmentId;
      }
      return {
        metrics: { wall: metric(ms), snapshot: metric(Buffer.byteLength(JSON.stringify(result.snapshot)), 'bytes') },
        check: history,
      };
    });
  }
  await record('fork.large', async () => {
    assert(large, 'attach.long failed');
    const { result, ms } = await client.request('fork', { from: { kind: 'entry', entryId: large.forkEntry } }, large.name);
    assert(result.sessionId && result.sessionId !== large.name);
    const fresh = await openClient(fixture, daemon.identity, signal);
    try {
      const snapshot = (await attach(fresh, daemon, result.sessionId)).result.snapshot;
      const tip = (Number.parseInt(large.forkEntry, 16) - 1).toString(16).padStart(8, '0');
      assert.equal(lastMessage(snapshot), tip, 'Fork did not end at the entry before the requested boundary');
      return { metrics: { wall: metric(ms) }, check: historyCheck(snapshot, tip) };
    } finally {
      fresh.close();
    }
  });
  await record('resume.large', async () => {
    assert(large && largeAttached, 'attach.long failed');
    await client.request('detach', { attachmentId: largeAttached }, large.name);
    const fresh = await openClient(fixture, daemon.identity, signal);
    try {
      const reload = await fresh.request('session.reload', {}, large.name);
      const { result, ms } = await attach(fresh, daemon, large.name);
      assert.equal(lastMessage(result.snapshot), large.branch, 'Resume did not restore the seeded tip');
      return { metrics: { reload: metric(reload.ms), attach: metric(ms) }, check: historyCheck(result.snapshot, large.branch) };
    } finally {
      fresh.close();
    }
  });
  await record('compact', async () => {
    const { result } = await create(fixture, client, 'compaction');
    await attach(client, daemon, result.sessionId);
    const group = [{ clients: [client], session: result.sessionId }];
    for (const [index, text] of compactionPrompts.entries()) {
      await runGroup(daemon, group, { text, expected: compactionReplies[index] });
    }
    const run = await runGroup(daemon, group, { op: 'compact', expected: compactionReplies.at(-1) });
    return {
      metrics: { wall: metric(run.wallMs), cpu: metric(run.cpuSeconds, 's') },
      check: { hash: run.readings[0].textHash, method: run.readings[0].method ?? null },
    };
  });
  await record('provider.verify', () => {
    fake.verify();
    return { metrics: {}, check: 'all scripted requests consumed' };
  });
}

import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { launch } from '../../tools/perf-compare/daemon.mjs';
import { cleanup, isolate } from '../../tools/perf-compare/isolation.mjs';
import { create } from '../../tools/perf-compare/workloads.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';

const cases = [
  { name: 'root-and-child' },
  { name: 'root-and-child-acknowledged', waitForReceipt: true },
];
const scripts = [
  { model: 'root', startAfter: 'root-prompt-observed', parts: [{ tool: 'Agent', id: 'agent_one', args: {
    prompt: 'Read the note.', description: 'Read the note', subagent_type: 'general', model: 'm1/child',
  } }], finish: 'tool_calls' },
  { model: 'root', startAfter: 'agent-result-observed', parts: [{ text: 'Started the child.' }] },
  { model: 'child', startAfter: 'child-attached', parts: [{ tool: 'read', id: 'read_one', args: {
    path: 'fixture.txt',
  } }], finish: 'tool_calls' },
  { model: 'child', parts: [{ text: 'The note is about a violet bicycle.' }] },
  { model: 'root', startAfter: 'notice-observed', parts: [{ text: 'Recorded the child answer.' }] },
];

const message = (role) => (frame) => frame.change?.type === 'message.completed' && frame.change.message.role === role;
const idle = (frame) => frame.change?.type === 'run.updated' && frame.change.run.id && frame.change.run.state === 'idle';
const notice = (frame) => frame.change?.type === 'message.completed' &&
  frame.change.message.customType === 'felan-execution-completion';

function watch(client, signal) {
  const frames = [];
  const changed = new EventTarget();
  let failure;
  const end = client.onFrame({
    frame(frame) { frames.push(frame); changed.dispatchEvent(new Event('ready')); },
    reject(error) { failure = error; changed.dispatchEvent(new Event('ready')); },
  });
  return { frames, end, async wait(label, session, predicate, start = 0) {
    const stop = AbortSignal.any([signal, AbortSignal.timeout(12_000)]);
    for (;;) {
      if (failure) throw failure;
      const index = frames.findIndex((f, index) => index >= start && f.session === session && predicate(f));
      if (index >= 0) return index;
      try {
        await once(changed, 'ready', { signal: stop });
      } catch (error) {
        throw new Error(`Waiting for ${label}. Received ${frames.map(f => f.change?.type ?? f.stream?.kind).join(', ')}`, { cause: error });
      }
    }
  } };
}

function storedRows(fixture) {
  const db = new DatabaseSync(join(fixture.agent, 'daemon-control/control.sqlite'), { readOnly: true });
  try { return db.prepare('SELECT data FROM sessions ORDER BY ord').all().map(row => JSON.parse(row.data)); }
  finally { db.close(); }
}

function capture(fixture, root, child, initial, frames, rows) {
  assert.deepEqual(rows.map(row => row.id), [root, child]);
  const ids = new Map([[root, '<root>'], [child, '<child>']]);
  const alias = (id) => {
    if (!ids.has(id)) ids.set(id, `<id:${ids.size - 1}>`);
    return ids.get(id);
  };
  for (const row of rows) {
    const entries = readFileSync(row.piPath, 'utf8').trimEnd().split('\n').map(line => JSON.parse(line));
    for (const entry of entries) if (entry.id) alias(entry.id);
  }
  const timeFields = new Set(['timestamp', 'createdAt', 'startedAt', 'updatedAt', 'finishedAt', 'settledAt', 'completedAt', 'closedAt', 'activityAt']);
  function normalize(value, key) {
    if (Array.isArray(value)) return value.map(value => normalize(value));
    if (value !== null && typeof value === 'object') {
      return Object.fromEntries(Object.entries(value).map(([key, value]) => [key, normalize(value, key)]));
    }
    if (timeFields.has(key) && (typeof value === 'number' || typeof value === 'string')) return '<time>';
    if (typeof value !== 'string') return value;
    if (['generation', 'executionsGeneration'].includes(key) && /^[a-f0-9]{64}$/.test(value)) return alias(value);
    if (key === 'piPath') value = value.replace(/\/\d{4}-\d{2}-\d{2}T\d{2}-\d{2}-\d{2}-\d{3}Z_([\da-f-]{36})\.jsonl$/,
      (_, id) => `/<time>_${alias(id)}.jsonl`);
    if (ids.has(value)) return ids.get(value);
    return value.replaceAll(fixture.root, '<fixture>').replaceAll(fixture.work.replaceAll('/', '-'), '<work-key>')
      .replace(/\b[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}\b/gi, alias);
  }
  const attachments = [root, child].map((id, i) => {
    const snapshot = initial[i];
    const received = frames.filter(f => f.session === id);
    let rev = snapshot.revision;
    for (const frame of received) if (frame.change) assert.equal(frame.rev, ++rev, `${frame.change.type} revision`);
    return { snapshot, frames: received };
  });
  return normalize({ root: attachments[0], child: attachments[1], rows });
}

async function run({ waitForReceipt }, binary, signal) {
  const fixture = isolate('m1');
  let fake, daemon, wire;
  try {
    fixture.env.FELAN_DAEMON_THREADS = '1';
    const host = JSON.parse(readFileSync(fixture.hostConfig, 'utf8'));
    host.extensions.push({ package: '@felan-ai/ext-subagents' });
    writeFileSync(fixture.hostConfig, JSON.stringify(host));
    fake = await provider(fixture, scripts, [], 'm1', [], {
      extraModels: [{ id: 'root' }, { id: 'child' }],
      settings: { builtinExtensions: { powerline: false, memory: false, sessionTitle: false }, compaction: { enabled: false } },
    });
    const models = JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8'));
    daemon = await launch(fixture, binary, Number(new URL(models.providers.m1.baseUrl).port), signal);
    const client = daemon.client;
    wire = watch(client, signal);
    const { result: { sessionId: root } } = await create(fixture, client, 'root');
    const attach = async (id) => (await client.request('attach', { expected: daemon.identity }, id)).result.snapshot;
    const rootInitial = await attach(root);
    await client.request('prompt', { text: 'Start a child to read a note.' }, root);
    await wire.wait('root prompt', root, message('user'));
    fake.release('root-prompt-observed');
    await wire.wait('Agent result', root, (f) => f.change?.type === 'tool.updated' && f.change.tool.state === 'completed');
    fake.release('agent-result-observed');
    const firstIdle = await wire.wait('first root idle', root, idle);
    const { result: { items: [{ id: child }] } } = await client.request('executions.list', {}, root);
    const childInitial = await attach(child);
    fake.release('child-attached');
    await wire.wait('completion notice', root, notice, firstIdle);
    if (waitForReceipt) {
      const completionRun = await wire.wait('completion run', root,
        (f) => f.change?.type === 'run.updated' && f.change.run.state === 'running', firstIdle + 1);
      await wire.wait('completion receipt', root, (f) => f.change?.type === 'executions.changed', completionRun + 1);
    }
    fake.release('notice-observed');
    await wire.wait('second root idle', root, idle, firstIdle + 1);
    const { result: finished } = await client.request('executions.read', { executionId: child }, root);
    assert.equal(finished.state, 'completed');
    assert.equal(finished.result.text, 'The note is about a violet bicycle.');
    await client.request('close', {}, root);
    const closed = (f) => f.change?.type === 'metadata.updated' && f.change.state === 'closed';
    await wire.wait('closed child', child, closed);
    await wire.wait('closed root', root, closed);
    const actual = capture(fixture, root, child, [rootInitial, childInitial], wire.frames, storedRows(fixture));
    fake.verify();
    wire.end();
    client.close();
    await daemon.stop();
    return actual;
  } catch (error) {
    if (daemon) console.error(daemon.diagnostics());
    throw error;
  } finally {
    wire?.end();
    daemon?.client.close();
    fake?.close();
    await cleanup(fixture);
  }
}

function difference(expected, actual, path = '') {
  if (expected === actual) return;
  if (expected && actual && typeof expected === 'object' && typeof actual === 'object') {
    const keys = Object.keys(expected), other = Object.keys(actual);
    for (let i = 0; i < Math.max(keys.length, other.length); i++) {
      const key = keys[i];
      if (key !== other[i]) {
        if (Array.isArray(expected)) return { path: `${path}[${i}]`, expected: expected[i], actual: actual[i] };
        return { path: `${path} key ${i}`, expected: key, actual: other[i] };
      }
      const diff = difference(expected[key], actual[key], Array.isArray(expected) ? `${path}[${i}]` : `${path}.${key}`);
      if (diff) return diff;
    }
    return;
  }
  return { path, expected, actual };
}

const [mode, selected] = process.argv.slice(2);
assert((mode === 'record' && selected === 'ts' || mode === 'compare' && selected) && process.argv.length === 4,
  'Use record ts or compare ts|<binary>.');
assert.equal(process.versions.node, '22.23.4');
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const controller = new AbortController();
const stop = (signal) => controller.abort(new Error(signal));
process.on('SIGINT', stop);
process.on('SIGTERM', stop);
const only = process.env.FELAN_COMPARE_ONLY?.split(',');
for (const name of only ?? []) assert(cases.some((scenario) => scenario.name === name), `Unknown case: ${name}`);
try {
  const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(90_000)]);
  for (const scenario of cases) {
    const { name } = scenario;
    if (only && !only.includes(name)) continue;
    const reference = new URL(`${name}.json`, import.meta.url);
    const expected = mode === 'record' ? await run(scenario, undefined, signal) : JSON.parse(readFileSync(reference, 'utf8'));
    const actual = await run(scenario, binary, signal);
    if (process.env.FELAN_COMPARE_DUMP === '1') console.log(JSON.stringify({ name, expected, actual }, null, 2));
    if (JSON.stringify(expected) !== JSON.stringify(actual)) {
      console.error(`${name}: ${JSON.stringify(difference(expected, actual))}`);
      for (const side of ['root', 'child']) {
        const order = (capture) => capture[side].frames.map(f => `${f.rev ?? 'text'}:${f.change?.type ?? f.stream?.kind}`).join(' ');
        console.error(`${side} expected: ${order(expected)}\n${side} actual:   ${order(actual)}`);
      }
      process.exitCode = 1;
    } else {
      if (mode === 'record') writeFileSync(reference, JSON.stringify(expected, null, 2) + '\n', { flag: 'wx' });
      console.log(`${name}: ${mode === 'record' ? 'recorded twice' : 'matched'} (${actual.root.frames.length} root frames, ${actual.child.frames.length} child frames, ${actual.rows.length} rows)`);
    }
  }
} finally {
  process.off('SIGINT', stop);
  process.off('SIGTERM', stop);
}

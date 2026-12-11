import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { protocolTarget } from '../../../apps/daemon/dist/daemon/target.js';
import { FELAN_VERSION } from '../../../apps/felan/dist/version.js';
import { cleanup, daemon, isolate, stop } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || mode === 'compare' && selected,
  'Use record ts or compare ts|<binary>.');
assert.equal(process.versions.node, '22.23.4');
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const watchdog = setTimeout(() => {
  console.error('The comparison exceeded 100 seconds.');
  process.exit(124);
}, 100_000);
watchdog.unref();
const root = 'e9d47b12-56da-409c-889e-5fff6d841008';
const child = '53b7f422-50c6-479a-b7c3-70326763a079';
const stamp = '2022-01-03T00:00:00.000Z';
const timestamp = Date.parse(stamp);
const model = { provider: 'm1', id: 'script' };
const summaryName = 'legacy-session-summaries.json';
const savingsRoot = 'storage/agent/savings/v1';
const writers = Object.fromEntries(['expired', 'empty-snapshot', 'empty-directory', 'live', 'with-sidecar']
  .map((label, index) => [label, `a0000000-0000-4000-8000-00000000000${index}`]));
const aliases = Object.fromEntries(Object.entries(writers).map(([label, id]) => [id, label]));
const sha256 = value => createHash('sha256').update(value).digest('hex');

async function until(read, timeout) {
  const deadline = performance.now() + timeout;
  do {
    if (read()) return true;
    await sleep(40);
  } while (performance.now() < deadline);
  return false;
}

async function waitForComparisonSlot() {
  const runner = /^\s*(\d+)\s+\S*(?:node|bash|sh)\s+.*(?:migration\/tools\/(?:(?:session|cli|acp|tui)-compare\/run\.mjs|(?:verify|linux-check)\/run\.sh)|session-cases\/[^ ]*\/record\.mjs)(?:\s|$)/u;
  assert(await until(() => {
    const ps = execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8' });
    return !ps.split('\n').some(line => {
      const match = runner.exec(line);
      return match && Number(match[1]) !== process.pid;
    }) && !existsSync('/tmp/felan-session-compare-m1');
  }, 60_000), 'Other comparisons did not finish in 60 seconds.');
}

function put(path, data) {
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  writeFileSync(path, data, { mode: 0o600, flag: 'wx' });
}

function transcript(i, session, { execution = false, legacy = false } = {}) {
  const path = join(i.agent, 'sessions', `--${i.work.slice(1).replaceAll('/', '-')}--`, `${session}.jsonl`);
  const rows = [{ type: 'session', id: session, version: 3, cwd: i.work, timestamp: stamp }];
  function append(type, fields) {
    rows.push({ type, id: rows.length.toString(16).padStart(8, '0'), parentId: rows.at(-1).id === session ? null : rows.at(-1).id,
      timestamp: stamp, ...fields });
  }
  append('model_change', { provider: model.provider, modelId: model.id });
  append('thinking_level_change', { thinkingLevel: 'off' });
  append('message', { message: { role: 'user', content: 'Inspect the violet bicycle.', timestamp } });
  append('message', { message: { role: 'assistant', api: 'openai-completions', provider: model.provider, model: model.id,
    content: [{ type: 'text', text: 'It is violet.' }], timestamp, stopReason: 'stop',
    usage: { input: 12, output: 3, cacheRead: 4, cacheWrite: 5, totalTokens: 24,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } } } });
  append('session_info', { name: execution ? 'Fixture child' : 'Fixture bicycle' });
  put(path, rows.map(row => JSON.stringify(row) + '\n').join(''));
  if (legacy) return path;
  const row = { id: session, root, cwd: i.work, piPath: path, title: '', revision: 1, updatedAt: timestamp, activityAt: timestamp,
    state: 'open', residency: 'evicted', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 },
    branch: rows.at(-1).id, observedTip: rows.at(-1).id, model, thinking: 'off',
    ...(execution ? { parent: root, execution: { request: { prompt: 'Inspect the bicycle.', description: 'Inspect the bicycle', label: 'explore' },
      createdAt: stamp, startedAt: stamp, completedAt: stamp, outcome: 'completed', deliveryId: 'fixture-delivery', completionPending: false } } : {}) };
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'));
  try {
    db.prepare('INSERT INTO sessions (id, ord, data) SELECT ?, COALESCE(MAX(ord), 0) + 1, ? FROM sessions').run(session, JSON.stringify(row));
  } finally { db.close(); }
  return path;
}

function seedWriters(i) {
  const bucket = { day: stamp.slice(0, 10), sessionId: root, projectKey: 'fixture-project', producerId: 'optimizer',
    category: 'other', basis: { kind: 'observed-comparison', method: 'fixture' }, calls: 1,
    baseline: { costUsd: 1, priceSource: 'producer-reported' }, actual: { costUsd: 0, priceSource: 'producer-reported' } };
  for (const [label, id] of Object.entries(writers)) {
    const directory = join(i.agent, savingsRoot, 'writers', id);
    mkdirSync(directory, { recursive: true, mode: 0o700 });
    if (label === 'empty-directory') continue;
    const updatedAt = label === 'live' ? '2099-01-03T00:00:00.000Z' : stamp;
    const generations = label === 'expired' ? [1, 2] : [1];
    for (const sequence of generations) {
      put(join(directory, `${sequence}.json`), JSON.stringify({ version: 1, writerId: id, sequence, updatedAt,
        buckets: label === 'empty-snapshot' ? [] : [bucket] }));
    }
    if (label === 'with-sidecar') put(join(directory, 'note.txt'), 'Keep this file.\n');
  }
}

function tree(path, content) {
  if (!existsSync(path)) return null;
  const entries = readdirSync(path, { recursive: true, withFileTypes: true });
  return Object.fromEntries(entries.map(entry => {
    const file = join(entry.parentPath, entry.name);
    return [relative(path, file), entry.isDirectory() ? 'directory' : content(file)];
  }).sort(([left], [right]) => left.localeCompare(right, 'en')));
}

function exploreFiles(i) {
  const files = tree(join(i.agent, 'storage/sessions', root, 'savings'), file => JSON.parse(readFileSync(file, 'utf8')));
  return files && Object.fromEntries(Object.entries(files).map(([name, value]) => {
    if (value?.entry?.executionId === child) value.entry.executionId = '<child>';
    return [name.replace(child, '<child>'), value];
  }));
}

function writerFiles(i) {
  const files = tree(join(i.agent, savingsRoot), file => file.endsWith('.json') ? JSON.parse(readFileSync(file, 'utf8')) : readFileSync(file, 'utf8'));
  function entry(row) {
    row.writerId = aliases[row.writerId] ?? row.writerId;
    for (const bucket of row.buckets) if (bucket.sessionId === root) bucket.sessionId = '<root>';
  }
  return Object.fromEntries(Object.entries(files).map(([name, value]) => {
    if (value?.kind === 'archive') {
      if (typeof value.createdAt === 'string' && new Date(value.createdAt).toJSON() === value.createdAt) value.createdAt = '<timestamp>';
      value.writers.forEach(entry);
      name = name.replace(/_[a-f0-9-]{36}\.json$/u, '_<archive>.json');
    } else if (value?.writerId) entry(value);
    name = name.replace(/^writers\/([^/]+)/u, (whole, id) => aliases[id] ? `writers/${aliases[id]}` : whole);
    return [name, value];
  }));
}

function cache(i, transcriptPath) {
  const data = JSON.parse(readFileSync(join(i.agent, summaryName), 'utf8'));
  if (data.namespace === i.target.namespaceId) data.namespace = '<namespace>';
  if (data.agentDir === i.agent) data.agentDir = '<agent>';
  const info = statSync(transcriptPath);
  const version = `${info.dev}:${info.ino}:${info.size}:${info.mtimeMs}`;
  for (const row of data.entries) {
    if (row.id === root) row.id = '<root>';
    if (row.key === sha256(transcriptPath)) row.key = '<path-hash>';
    if (row.version === version) row.version = '<file-version>';
  }
  return data;
}

async function capture(name) {
  await waitForComparisonSlot();
  const i = isolate('jsonl', 'packaged', {});
  let fixture, peer;
  try {
    const extensionConfig = { rtkOptimizer: { trackSavings: true } };
    const builtinExtensions = { rtkOptimizer: true, powerline: name === 'writer-compaction',
      memory: false, codebaseMemory: false, sessionTitle: false };
    fixture = await provider(i, [], [], 'packaged', [], { settings: { builtinExtensions, extensionConfig } });
    const legacy = name === 'legacy-cache';
    if (!legacy) await stop((await daemon(i)).child);
    const path = transcript(i, root, { legacy });
    if (name === 'explore-receipt') transcript(i, child, { execution: true });
    if (name === 'writer-compaction') seedWriters(i);
    if (legacy) put(join(i.agent, summaryName), JSON.stringify({ format: 1, namespace: 'foreign-namespace', agentDir: i.agent,
      entries: ['old-one', 'old-two'].map(id => ({ id, version: '1:2:3:4', key: sha256(id), summary: { title: id, preview: '' } })) }));

    const live = await daemon(i, binary);
    const startupRewroteCache = legacy && await until(() => cache(i, path).namespace === '<namespace>', 3500);
    peer = await connect(i.resolved.endpoint, AbortSignal.timeout(10_000));
    async function send(op, params, session) {
      const reply = await peer.request(op, params, session);
      assert.equal(reply.outcome, 'accepted', `${op}: ${JSON.stringify(reply.error)}`);
      return reply.result;
    }
    await send('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
    const { attachmentId } = await send('attach', { expected: live.identity }, root);
    if (name === 'explore-receipt') {
      const { items } = await send('executions.list', {}, root);
      assert.equal(items.length, 1);
      assert.equal(items[0].label, 'explore');
      assert.equal(items[0].state, 'completed');
      assert(items[0].usage?.input > 0);
    }
    if (name === 'writer-compaction') assert(await until(() => !existsSync(join(i.agent, savingsRoot,
      'writers', writers.expired, '1.json')) && !existsSync(join(i.agent, savingsRoot, 'writers', writers['with-sidecar'], '1.json')), 5000),
    'The usage refresh did not compact expired generations.');
    await send('detach', { attachmentId }, root);
    peer.close();
    await stop(live.child);
    fixture.verify();
    if (name === 'explore-receipt') return { 'storage/sessions/<root>/savings': exploreFiles(i) };
    if (name === 'writer-compaction') return { [savingsRoot]: writerFiles(i) };
    const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly: true });
    try {
      return { startupRewroteCache, registeredAfterAttach: Boolean(db.prepare('SELECT id FROM sessions WHERE id = ?').get(root)),
        [summaryName]: cache(i, path) };
    } finally { db.close(); }
  } finally {
    peer?.close();
    fixture?.close();
    await cleanup(i);
  }
}

const cases = ['explore-receipt', 'writer-compaction', 'legacy-cache'];
const only = process.env.FELAN_COMPARE_ONLY?.split(',') ?? cases;
assert(only.length > 0 && only.every(name => cases.includes(name)));
let matches = 0;
for (const name of cases.filter(name => only.includes(name))) {
  const path = new URL(`${name}.json`, import.meta.url);
  try {
    const actual = await capture(name);
    if (mode === 'record') {
      assert.deepEqual(await capture(name), actual, 'The original did not reproduce its first capture.');
      writeFileSync(path, `${JSON.stringify(actual, null, 2)}\n`, { flag: 'wx' });
    } else {
      assert.deepEqual(actual, JSON.parse(readFileSync(path, 'utf8')));
    }
    console.log(`${name}: ${mode === 'record' ? 'recorded twice' : 'matched'}`);
    matches++;
  } catch (error) {
    console.error(`${name}: ${error.stack}`);
    process.exitCode = 1;
  }
}
console.log(`${matches}/${new Set(only).size} cases ${mode === 'record' ? 'recorded' : 'matched'}.`);

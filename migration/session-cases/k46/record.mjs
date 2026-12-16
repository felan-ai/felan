import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { ownProcesses } from '../own-processes.mjs';
import { compareSlot } from '../../tools/compare-slot.mjs';
import { createHash } from 'node:crypto';
import { chmodSync, existsSync, linkSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { cleanup, daemon, isolate, stop } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || mode === 'compare' && selected,
  'Use record ts or compare ts|<binary>.');
assert.equal(process.versions.node, '22.23.4');
const binary = selected === 'ts' ? undefined : realpathSync(selected);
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

async function until(read, timeout, interval = 40) {
  const deadline = performance.now() + timeout;
  do {
    if (read()) return true;
    await sleep(interval);
  } while (performance.now() < deadline);
  return false;
}

async function waitForComparisonSlot() {
  if (compareSlot()) return;
  const runner = /^\s*(\d+)\s+(?:\S*\/)?(?:node|bash|sh)\s+(?:\S*\/)?(?:node|bash|sh)\s+(?:--?[^\s]+\s+)*(?:[^\s]*\/)?(?:migration\/tools\/(?:(?:(?:session|cli|acp|tui)-compare|verify)\/run\.mjs|(?:verify|linux-check)\/run\.sh)|migration\/session-cases\/[^\s]*\.mjs)(?:\s|$)/u;
  assert(await until(() => {
    const ps = execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8', maxBuffer: 64 << 20 });
    const own = ownProcesses();
    return !ps.split('\n').some(line => {
      const match = runner.exec(line);
      return match && !own.has(Number(match[1]));
    }) && !existsSync('/tmp/felan-session-compare-m1');
  }, 20 * 60_000, 1000), 'Other comparisons did not finish in 20 minutes.');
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

function rootState(i) {
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly: true });
  try {
    const { residency, revision } = JSON.parse(db.prepare('SELECT data FROM sessions WHERE id = ?').get(root).data);
    return { residency, revision };
  } finally { db.close(); }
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

function fileVersion(path) {
  const info = statSync(path);
  return `${info.dev}:${info.ino}:${info.size}:${info.mtimeMs}`;
}

function cache(i, transcriptPath) {
  const filename = join(i.agent, summaryName);
  const info = lstatSync(filename, { throwIfNoEntry: false });
  if (!info?.isFile() && !info?.isSymbolicLink()) return null;
  const data = JSON.parse(readFileSync(filename, 'utf8'));
  if (data.namespace === i.target.namespaceId) data.namespace = '<namespace>';
  if (data.agentDir === i.agent) data.agentDir = '<agent>';
  const version = fileVersion(transcriptPath);
  for (const row of data.entries) {
    if (row.id === root) row.id = '<root>';
    if (row.key === sha256(transcriptPath)) row.key = '<path-hash>';
    if (row.version === version) row.version = '<file-version>';
  }
  return data;
}

const hintCases = {
  missing: () => {},
  json: () => '{',
  shape: () => 'null',
  format: data => { data.format = 2; },
  'agent-dir': data => { data.agentDir = '/foreign-agent'; },
  entries: data => { data.entries = {}; },
  'entry-limit': (data, hint, orphan) => { data.entries = [hint, ...Array(2048).fill(orphan)]; },
  'byte-limit': data => { data.extra = 'z'.repeat(2 * 1024 * 1024); },
  'entry-shape': data => { data.entries[1] = null; },
  'key-syntax': (_, __, orphan) => { orphan.key = 'z'.repeat(64); },
  'key-length': (_, __, orphan) => { orphan.key = 'a'.repeat(63); },
  'version-syntax': (_, __, orphan) => { orphan.version = '1:2:-3:4'; },
  'version-length': (_, __, orphan) => { orphan.version = '1'.repeat(201); },
  'id-syntax': (_, __, orphan) => { orphan.id = 'bad-id.'; },
  'id-length': (_, __, orphan) => { orphan.id = 'a'.repeat(129); },
  'summary-shape': (_, __, orphan) => { delete orphan.summary; },
  'title-type': (_, __, orphan) => { orphan.summary.title = 1; },
  'preview-type': (_, __, orphan) => { orphan.summary.preview = null; },
  'snippet-length': (_, __, orphan) => { orphan.summary.title = 'a'.repeat(121); },
  'snippet-utf16-length': (_, __, orphan) => { orphan.summary.preview = '🚲'.repeat(121); },
  'snippet-control': (_, __, orphan) => { orphan.summary.preview = 'before\tset'; },
  'snippet-format': (_, __, orphan) => { orphan.summary.title = 'before\u200bset'; },
  'stale-path': (_, hint) => { hint.key = sha256('wrong path'); },
  'stale-version': (_, hint) => { hint.version = '1:2:3:4'; },
  'stale-id': (_, hint) => { hint.id = 'wrong-id'; },
  'valid-orphan': () => {},
  'duplicate-key': (data, hint) => { data.entries.push({ ...hint, summary: { title: 'Last hint', preview: '' } }); },
  'capacity-eviction': (data, hint, orphan) => {
    data.entries = [hint, ...Array.from({ length: 2047 }, (_, index) => ({ ...orphan, key: sha256(`stale ${index}`) }))];
    hint.key = sha256('first hint');
  },
  mode: () => {},
  'hard-link': () => {},
  symlink: () => {},
  fifo: () => {},
  'attach-does-not-save': () => {},
};

const hintGroups = {
  'legacy-cache-document': ['json', 'shape', 'format', 'agent-dir', 'entries'],
  'legacy-cache-limits': ['entry-limit', 'byte-limit', 'capacity-eviction'],
  'legacy-cache-entry': ['entry-shape', 'key-syntax', 'key-length', 'version-syntax', 'version-length', 'id-syntax', 'id-length'],
  'legacy-cache-summary': ['summary-shape', 'title-type', 'preview-type', 'snippet-length', 'snippet-utf16-length', 'snippet-control', 'snippet-format'],
  'legacy-cache-stale': ['stale-path', 'stale-version', 'stale-id'],
  'legacy-cache-valid': ['valid-orphan', 'duplicate-key'],
  'legacy-cache-filesystem': ['missing', 'mode', 'hard-link', 'symlink', 'fifo'],
  'legacy-cache-late-attach': ['attach-does-not-save'],
};
const unchanged = new Set(['valid-orphan', 'duplicate-key', 'symlink']);

function seedHints(i, path, kind) {
  const filename = join(i.agent, summaryName);
  if (kind === 'missing' || kind === 'attach-does-not-save') return;
  if (kind === 'fifo') {
    execFileSync('/usr/bin/mkfifo', ['-m', '600', filename], { timeout: 1000 });
    return;
  }
  const hint = { key: sha256(path), version: fileVersion(path), id: root,
    summary: { title: 'Cached title', preview: 'Cached preview' } };
  const orphan = { ...hint, key: sha256('orphan'), id: 'old-one', version: '1:2:3:4',
    summary: { title: 'Other entry', preview: '' } };
  const data = { format: 1, namespace: i.target.namespaceId, agentDir: i.agent, entries: [hint, orphan] };
  const bytes = hintCases[kind](data, hint, orphan) ?? JSON.stringify(data);
  if (kind === 'symlink') {
    put(`${filename}.other`, bytes);
    symlinkSync(`${filename}.other`, filename);
  } else {
    put(filename, bytes);
    if (kind === 'mode') chmodSync(filename, 0o644);
    if (kind === 'hard-link') linkSync(filename, `${filename}.other`);
  }
}

function firstDifference(expected, actual, path = '$') {
  if (Object.is(expected, actual)) return null;
  if (expected === null || actual === null || typeof expected !== 'object' || typeof actual !== 'object'
      || Array.isArray(expected) !== Array.isArray(actual)) return path;
  for (const key of new Set([...Object.keys(expected), ...Object.keys(actual)])) {
    const childPath = `${path}[${JSON.stringify(key)}]`;
    if (Object.hasOwn(expected, key) !== Object.hasOwn(actual, key)) return childPath;
    const diff = firstDifference(expected[key], actual[key], childPath);
    if (diff) return diff;
  }
  return null;
}

async function capture(name, kind) {
  const i = isolate('jsonl', 'packaged', {});
  let fixture, peer;
  try {
    const withoutRtk = name === 'explore-receipt-no-rtk';
    const recordListing = name === 'child-first-listing';
    const childFirst = name === 'explore-receipt-child-first' || recordListing;
    const extensionConfig = { rtkOptimizer: { trackSavings: !withoutRtk } };
    const builtinExtensions = { rtkOptimizer: true, powerline: name === 'writer-compaction',
      memory: false, sessionTitle: false };
    fixture = await provider(i, [], [], 'packaged', [], { settings: { builtinExtensions, extensionConfig },
      extraModels: withoutRtk ? [{ id: 'large-script', cost: { input: 10, output: 20, cacheRead: 4, cacheWrite: 5 } }] : [] });
    const legacy = name === 'legacy-cache' || kind !== undefined;
    if (!legacy) await stop((await daemon(i)).child);
    const path = transcript(i, root, { legacy });
    if (name === 'explore-receipt' || withoutRtk || childFirst) transcript(i, child, { execution: true });
    if (withoutRtk) put(join(i.agent, 'storage/sessions', root, 'savings/explore-routing', `${child}.json`),
      JSON.stringify({ version: 1, entry: { executionId: child, parentModel: { provider: 'm1', id: 'large-script' } } }));
    if (name === 'writer-compaction') seedWriters(i);
    if (kind) seedHints(i, path, kind);
    else if (legacy) put(join(i.agent, summaryName), JSON.stringify({ format: 1, namespace: 'foreign-namespace', agentDir: i.agent,
      entries: ['old-one', 'old-two'].map(id => ({ id, version: '1:2:3:4', key: sha256(id), summary: { title: id, preview: '' } })) }));

    const filename = join(i.agent, summaryName);
    const inode = () => existsSync(filename) ? lstatSync(filename).ino : undefined;
    const before = inode();
    const live = await daemon(i, binary);
    const rewritten = () => inode() !== before;
    const startupRewroteCache = kind
      ? !unchanged.has(kind) && await until(rewritten, 3500)
      : legacy && await until(() => cache(i, path).namespace === '<namespace>', 3500);
    const afterWarmup = inode();
    peer = await connect(i.resolved.endpoint, AbortSignal.timeout(10_000));
    async function send(op, params, session) {
      const reply = await peer.request(op, params, session);
      assert.equal(reply.outcome, 'accepted', `${op}: ${JSON.stringify(reply.error)}`);
      return reply.result;
    }
    await send('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
    const listingNames = new Map([[root, '<root>'], [child, '<child>'], [i.work, '<cwd>']]);
    async function residency() {
      const { entries } = await send('sessions.list', { cwd: i.work });
      const listing = JSON.parse(JSON.stringify(entries, (_, value) => listingNames.get(value) ?? value));
      return { root: rootState(i), listing };
    }
    const beforeAttach = recordListing && await residency();
    const listed = kind && (await send('sessions.list', { cwd: i.work })).entries.find(row => row.session === root);
    const late = 'late-legacy';
    const attaching = childFirst ? child : kind === 'attach-does-not-save' ? late : root;
    if (attaching === late) transcript(i, late, { legacy: true });
    const { attachmentId } = await send('attach', { expected: live.identity }, attaching);
    const afterAttach = recordListing && await residency();
    if (name === 'explore-receipt' || withoutRtk) {
      const { items } = await send('executions.list', {}, root);
      assert.equal(items.length, 1);
      assert.equal(items[0].label, 'explore');
      assert.equal(items[0].state, 'completed');
      assert(items[0].usage?.input > 0);
    }
    const rootResidency = name === 'explore-receipt-child-first'
      && (await send('sessions.list', { root })).entries.find(row => row.session === root)?.residency;
    if (name === 'writer-compaction') assert(await until(() => !existsSync(join(i.agent, savingsRoot,
      'writers', writers.expired, '1.json')) && !existsSync(join(i.agent, savingsRoot, 'writers', writers['with-sidecar'], '1.json')), 5000),
    'The usage refresh did not compact expired generations.');
    await send('detach', { attachmentId }, attaching);
    const afterDetach = recordListing && await residency();
    peer.close();
    await stop(live.child);
    fixture.verify();
    if (recordListing) return { beforeAttach, afterAttach, afterDetach };
    if (childFirst) return { 'storage/sessions/<root>/savings': exploreFiles(i), rootResidency };
    if (name === 'explore-receipt' || withoutRtk) {
      const files = { 'storage/sessions/<root>/savings': exploreFiles(i) };
      if (withoutRtk) {
        const writers = join(i.agent, savingsRoot, 'writers');
        files[savingsRoot] = Object.values(tree(writers, file => JSON.parse(readFileSync(file, 'utf8'))) ?? {})
          .filter(row => row?.writerId).map(row => {
            row.writerId = '<writer>';
            if (new Date(row.updatedAt).toJSON() === row.updatedAt) row.updatedAt = '<timestamp>';
            for (const bucket of row.buckets) {
              if (bucket.sessionId === root) bucket.sessionId = '<root>';
              if (bucket.projectKey === sha256(i.work)) bucket.projectKey = '<project>';
              if (bucket.day === new Date().toISOString().slice(0, 10)) bucket.day = '<today>';
            }
            return row;
          });
      }
      return files;
    }
    if (name === 'writer-compaction') return { [savingsRoot]: writerFiles(i) };
    if (kind) {
      let summaryCache = cache(i, path);
      if (kind === 'capacity-eviction' && Array.isArray(summaryCache?.entries)) {
        const entries = summaryCache.entries;
        summaryCache = { count: entries.length, keptFirstHint: entries.some(row => row.key === sha256('first hint')),
          oldest: entries[0], newest: entries.at(-1) };
      }
      assert(listed, 'The daemon did not list the legacy transcript.');
      const { title, preview } = listed;
      return { startupRewroteCache, rewritten: rewritten(), rewrittenAfterWarmup: inode() !== afterWarmup,
        listed: { title, ...(preview === undefined ? {} : { preview }) },
        symlink: lstatSync(filename, { throwIfNoEntry: false })?.isSymbolicLink() ?? false, [summaryName]: summaryCache };
    }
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

const cases = ['explore-receipt', 'explore-receipt-no-rtk', 'explore-receipt-child-first', 'child-first-listing', 'writer-compaction', 'legacy-cache', ...Object.keys(hintGroups)];
const only = process.env.FELAN_COMPARE_ONLY?.split(',') ?? cases;
assert(only.length > 0 && only.every(name => cases.includes(name)));
await waitForComparisonSlot();
const watchdog = setTimeout(() => {
  console.error('The comparison exceeded 220 seconds.');
  process.exit(124);
}, 220_000);
watchdog.unref();

async function captureCase(name) {
  const variants = hintGroups[name];
  if (!variants) return capture(name);
  const captures = {};
  for (const kind of variants) {
    try {
      captures[kind] = await capture(name, kind);
    } catch (error) {
      throw new Error(`${name}/${kind}: ${error.message}`, { cause: error });
    }
  }
  return captures;
}

let matches = 0;
for (const name of cases.filter(name => only.includes(name))) {
  const path = new URL(`${name}.json`, import.meta.url);
  try {
    const actual = await captureCase(name);
    if (mode === 'record') {
      assert.deepEqual(await captureCase(name), actual, 'The original did not reproduce its first capture.');
      writeFileSync(path, `${JSON.stringify(actual, null, 2)}\n`, { flag: 'wx' });
    } else {
      const expected = JSON.parse(readFileSync(path, 'utf8'));
      assert.deepEqual(actual, expected, `First differing path: ${firstDifference(expected, actual)}`);
    }
    console.log(`${name}: ${mode === 'record' ? 'recorded twice' : 'matched'}`);
    matches++;
  } catch (error) {
    console.error(`${name}: ${error.stack}`);
    process.exitCode = 1;
  }
}
console.log(`${matches}/${new Set(only).size} cases ${mode === 'record' ? 'recorded' : 'matched'}.`);

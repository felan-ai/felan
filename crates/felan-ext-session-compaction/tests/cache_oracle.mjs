import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { pruneCases } from './prune_oracle.mjs';
import { expiryCases } from './expiry_oracle.mjs';

const dist = new URL('../../../original/packages/ext-session-compaction/dist/', import.meta.url);
const at = Date.parse('2026-01-01T00:00:00.000Z');

function model(promptCache) {
  return {
    id: 'test', name: 'Test', api: 'openai-responses', provider: 'test', baseUrl: 'https://example.test',
    input: ['text'], reasoning: false, contextWindow: 100_000, maxTokens: 1_000,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    ...(promptCache === undefined ? {} : { promptCache }),
  };
}

function assistant(usage = { cacheRead: 1 }, patch = {}) {
  return {
    type: 'message', id: 'reply', parentId: null, timestamp: new Date(at).toISOString(),
    message: {
      role: 'assistant', timestamp: at, stopReason: 'stop',
      usage: { cacheRead: 0, cacheWrite: 0, ...usage }, ...patch,
    },
  };
}

function warm(delta) {
  return { type: 'usage', id: 'warm', parentId: 'reply', kind: 'cache_warm', timestamp: new Date(at + delta).toISOString() };
}

function cacheCases(promptCacheState) {
  const read = assistant();
  const miss = assistant({});
  const write = assistant({ cacheWrite: 1 });
  const short = assistant({ cacheWrite: 1, cacheWrite1h: 0 });
  const long = assistant({ cacheWrite: 1, cacheWrite1h: 1 });
  const declared = model({ short: 60, long: 120 });
  const compact = { type: 'compaction' };
  const inputs = [];
  const add = (name, entries, model) => inputs.push({ name, entries, model });
  for (const [name, usage] of [['read', { cacheRead: 1 }], ['write', { cacheWrite: 1 }]]) {
    add(name, [assistant(usage)]);
    add(`${name} at zero`, [assistant(usage, { timestamp: 0 })]);
  }
  add('latest success', [read, assistant({ cacheRead: 2 }, { timestamp: at + 20_000 })]);
  add('miss clears refresh', [read, miss]);
  add('compaction resets both fields', [long, compact, warm(1_000)]);
  add('read after compaction', [long, compact, read]);
  add('declared short after compaction', [long, compact], declared);
  for (const stopReason of ['error', 'aborted']) {
    for (const usage of [{ cacheRead: 0 }, { cacheWrite: 1 }]) {
      const failed = assistant(usage, { stopReason, timestamp: at + 10_000 });
      add(`${stopReason} alone ${JSON.stringify(usage)}`, [failed]);
      add(`${stopReason} after read ${JSON.stringify(usage)}`, [read, failed]);
    }
  }
  add('failed write still reports tier', [read, assistant({ cacheWrite: 1, cacheWrite1h: 1 }, { stopReason: 'error', timestamp: at + 10_000 })]);
  add('warm on empty cache', [warm(30_000)]);
  add('warm never moves backwards', [read, warm(30_000), warm(0)]);
  add('warm after miss', [read, miss, warm(30_000)]);
  add('warm extends declared expiry', [read, warm(30_000)], declared);
  for (const [name, entry] of Object.entries({ read, write, short, long, readWithTier: assistant({ cacheRead: 1, cacheWrite1h: 1 }) })) {
    add(`declared ${name}`, [entry], declared);
  }
  add('reported short', [short]);
  add('reported long', [long]);
  add('read retains tier', [long, read]);
  add('next report changes tier', [long, short]);
  add('reported fallback', [long], model({ short: 60 }));
  add('declared zero', [read], model({ short: 0 }));
  add('invalid entries', [read, null, 1, 'message', [], {}, { type: 'message' }, { type: 'message', message: null },
    assistant({}, { role: 'user' }), { ...warm(100_000), kind: 'other' }, { ...warm(0), timestamp: 'invalid' },
    ...[null, [], {}, { cacheRead: '1', cacheWrite: 0 }, { cacheRead: -1, cacheWrite: 0 }, { cacheRead: 0, cacheWrite: 1, cacheWrite1h: null }]
      .map((usage) => assistant({}, { usage })), ...['later', null].map((timestamp) => assistant({}, { timestamp })),
    assistant({}, { stopReason: null })]);
  for (const short of [-1, null, '60', 1e308]) add(`invalid declaration ${short}`, [read], model({ short }));
  return inputs.map((input) => ({ ...input, expected: promptCacheState(input.model, input.entries) }));
}

async function record(name, value) {
  const file = new URL(name, import.meta.url);
  const data = JSON.stringify(value, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, data);
  else if (await readFile(file, 'utf8') !== data) throw new Error(`Stale fixture: ${name}`);
}

const temp = await mkdtemp('/tmp/felan-compaction-oracles-');
try {
  for (const [key, dir] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = `${temp}/${dir}`;
    await mkdir(process.env[key]);
  }
  const files = ['internal/cache-state.js', 'expiry.js', 'prune.js'].map((file) => new URL(file, dist));
  if (!(await Promise.all(files.map((file) => access(file).then(() => true, () => false)))).every(Boolean)) {
    console.warn('SKIP: ext-session-compaction dist is missing.');
  } else {
    const [{ promptCacheState }, { registerCacheExpiryCompaction }, { pruneEvidence }] = await Promise.all(files.map((file) => import(file)));
    await record('cache_cases.json', cacheCases(promptCacheState));
    await record('expiry_cases.json', expiryCases(registerCacheExpiryCompaction, { at, model, assistant, warm }));
    await record('prune_cases.json', await pruneCases(pruneEvidence));
  }
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND' || !error.message.includes('/dist/')) throw error;
  console.warn(`SKIP: built TypeScript dependency is missing. ${error.message}`);
} finally {
  await rm(temp, { recursive: true, force: true });
}

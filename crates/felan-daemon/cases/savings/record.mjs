import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';

const [mode, ...rest] = process.argv.slice(2);
assert(['record', 'compare'].includes(mode) && rest.length === 0);
const reference = new URL('./reference.json', import.meta.url);
const now = '2026-03-31T12:00:00.000Z';
const cwd = '/work/felan';
const day = '2026-03-30';
const oldDay = '2026-03-01';
const writer = digit => `${digit.repeat(8)}-${digit.repeat(4)}-4${digit.repeat(3)}-8${digit.repeat(3)}-${digit.repeat(12)}`;
const root = 'savings/v1';
const generation = (id, seq) => `writers/${writer(id)}/${seq}.json`;
const archive = (min, max, id) => `archive/${min}_${max}_${writer(id)}.json`;
const bucket = (date, cost, sessionId) => ({ day: date, sessionId, projectKey: 'project', producerId: 'optimizer',
  category: 'other', basis: { kind: 'observed-comparison', method: 'fixture' }, calls: 1,
  baseline: { costUsd: cost, priceSource: 'producer-reported' }, actual: { costUsd: 0, priceSource: 'producer-reported' } });
const entry = (id, sequence, buckets, updatedAt = '2026-03-01T12:00:00.000Z') => ({ writerId: writer(id), sequence, updatedAt, buckets });
const snapshot = (...args) => JSON.stringify({ version: 1, ...entry(...args) });
const archived = (...writers) => JSON.stringify({ version: 1, kind: 'archive', createdAt: now, writers });
const files = {
  [generation('1', 3)]: snapshot('1', 3, [bucket(day, 8, 'resumed')], now),
  [generation('2', 1)]: snapshot('2', 1, [bucket(day, 1, 'archived-newer')]),
  [generation('3', 2)]: 'invalid',
  [generation('3', 1)]: snapshot('3', 1, [bucket(day, 4, 'fallback')]),
  [archive(day, day, '8')]: archived(
    entry('1', 2, [bucket(day, 6, 'resumed')]),
    entry('2', 2, [bucket(day, 3, 'archived-newer')]),
    { writerId: writer('9') },
    entry('4', 1, [bucket(day, 2, 'archive-only')]),
  ),
  [archive(oldDay, oldDay, '9')]: 'invalid',
};
const compactFiles = {
  [generation('1', 1)]: snapshot('1', 1, [bucket(oldDay, 1, 'resumed')]),
  [generation('1', 2)]: snapshot('1', 2, [bucket(oldDay, 2, 'resumed')]),
  [generation('2', 1)]: snapshot('2', 1, [bucket(day, 1, 'live')], now),
  [generation('3', 2)]: 'invalid',
  [generation('3', 1)]: snapshot('3', 1, [bucket(oldDay, 4, 'fallback')]),
  [generation('4', 1)]: snapshot('4', 1, []),
  [generation('5', 1)]: snapshot('5', 1, [bucket('2026-03-02', 3, 'archived')]),
  [generation('6', 1)]: snapshot('6', 1, [bucket('2026-03-24', 3, 'cutoff')], '2026-03-24T12:00:00.000Z'),
  [generation('7', 1)]: snapshot('7', 1, [bucket('2026-03-24', 3, 'expired')], '2026-03-24T11:59:59.999Z'),
};

async function install(directory, input) {
  for (const [file, bytes] of Object.entries(input)) {
    const path = join(directory, root, file);
    await mkdir(dirname(path), { recursive: true });
    await writeFile(path, bytes);
  }
}

const scratch = await mkdtemp('/tmp/felan-savings-reference-');
process.env.HOME = join(scratch, 'home');
process.env.FELAN_AGENT_DIR = join(scratch, 'agent');
try {
  await mkdir(process.env.HOME);
  await mkdir(process.env.FELAN_AGENT_DIR);
  const { HostAgentRuntime } = await import('../../../../original/packages/agent-core/dist/index.js');
  const { SavingsService, SavingsUsageCache, compactSavings } = await import('../../../../original/apps/felan/dist/providers/savings.js');
  const { createSavingsExtension } = await import('../../../../original/apps/felan/dist/savings-command.js');
  let captures = 0;
  async function capture() {
    const dir = join(scratch, String(captures++));
    const runtimeAt = agentStorageRoot => new HostAgentRuntime(dir, {
      agentStorageRoot, sessionStorageRoot: join(dir, 'session'), agentDir: process.env.FELAN_AGENT_DIR, pathAccess: 'host',
    });
    await install(dir, files);
    const runtime = runtimeAt(dir);
    const service = new SavingsService({ runtime, rootSessionId: 'resumed', projectKey: 'project', writerId: writer('7') });
    let command, document;
    await createSavingsExtension(service)({
      runtime: { cwd },
      on() {},
      registerCommand(name, binding) { assert.equal(name, 'savings'); command = binding; },
      services: { get() {} },
      ui: { async present(value) { document = value; return { async close() {} }; } },
    });
    const RealDate = globalThis.Date;
    globalThis.Date = class extends RealDate {
      constructor(...args) { super(...(args.length ? args : [now])); }
    };
    try { await command.handler('all details', {}); } finally { globalThis.Date = RealDate; }
    const reads = [];
    const storage = runtime.storage('agent');
    const usage = await new SavingsUsageCache().query({
      root: storage.root,
      listFiles: storage.listFiles.bind(storage),
      readFile(path, options) { reads.push(path); return storage.readFile(path, options); },
    }, new Date(`${day}T08:00:00Z`), new Date(`${day}T10:00:00Z`));

    async function compact(name, interrupt) {
      const compactDir = join(dir, name);
      await install(compactDir, compactFiles);
      const compactRuntime = runtimeAt(compactDir);
      const compactStore = compactRuntime.storage('agent');
      const reader = new SavingsService({ runtime: compactRuntime, rootSessionId: 'resumed', projectKey: 'project', writerId: writer('9') });
      const summary = async () => {
        const { savedCostUsd, hasUnpricedMeasurements } = await reader.query();
        return { savedCostUsd, hasUnpricedMeasurements };
      };
      const before = await summary();
      const controller = new AbortController();
      const actions = [];
      const normalize = file => file.startsWith('archive/') ? file.replace(/_[a-f0-9-]{36}\.json$/, '.json') : file;
      const wrapped = {
        listFiles: compactStore.listFiles.bind(compactStore),
        readFile: compactStore.readFile.bind(compactStore),
        mkdir: compactStore.mkdir.bind(compactStore),
        async writeFile(path, bytes) {
          await compactStore.writeFile(path, bytes);
          actions.push(['write', normalize(path.slice(root.length + 1))]);
          if (interrupt) controller.abort();
        },
        async remove(path, options) {
          await compactStore.remove(path, options);
          if (path.endsWith('.json')) actions.push(['remove', path.slice(root.length + 1)]);
        },
      };
      const work = compactSavings(wrapped, { now: new Date(now), signal: controller.signal });
      if (interrupt) await assert.rejects(work, { name: 'AbortError' }); else await work;
      const jsonRoot = join(compactDir, root);
      const remaining = (await readdir(jsonRoot, { recursive: true })).filter(file => file.endsWith('.json')).sort();
      const files = {};
      for (const file of remaining) files[normalize(file)] = await readFile(join(jsonRoot, file), 'utf8');
      return { before, after: await summary(), actions, files };
    }
    const compaction = await compact('compaction', false);
    const interruption = await compact('compaction-interrupted', true);
    return { now, day, cwd, files, compactFiles, document, usage, reads, compaction, interruption };
  }
  const actual = await capture();
  if (mode === 'record') {
    assert.deepEqual(actual, await capture());
    await writeFile(reference, JSON.stringify(actual, null, 2) + '\n', { flag: 'wx' });
  } else {
    assert.deepEqual(actual, JSON.parse(await readFile(reference, 'utf8')));
  }
  console.log(mode === 'record' ? 'Savings command, bounded usage, compaction and interrupted compaction recorded twice.' : '4 savings cases matched the TypeScript original.');
} finally {
  await rm(scratch, { recursive: true, force: true });
}

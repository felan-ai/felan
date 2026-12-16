import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { networkInterfaces, userInfo } from 'node:os';
import { isAbsolute, join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { provider as scriptedProvider } from '../../session-compare/provider.mjs';
import { openClient, readiness } from './wire.mjs';
import { bounded, cleanup, isolate, sandboxProfile, startChild } from '../isolation.mjs';
import { fastSweepSizes, mixedSweepCheckpoints, mixedSweepPlan, registerChildren, registerMixed, registerRoots, seed } from './fixture.mjs';
import { scan } from './scan.mjs';

const { values } = parseArgs({ options: {
  rust: { type: 'string' }, engine: { type: 'string', default: 'both' },
  host: { type: 'string', default: 'packaged' }, output: { type: 'string' },
  sizes: { type: 'string', default: '100,1024,10240,51200' },
  cohort: { type: 'string', default: '8' }, 'cohort-size': { type: 'string', default: '10240' },
  sweep: { type: 'string', default: '0' },
  'fast-sweep': { type: 'boolean' }, 'mixed-sweep': { type: 'string' },
  'diagnostic-counts': { type: 'boolean' }, 'jemalloc-decay-ms': { type: 'string' },
  payload: { type: 'string', default: '16384' }, profile: { type: 'string' },
  'high-water': { type: 'boolean' },
  probe: { type: 'string' }, gc: { type: 'boolean' }, reclaim: { type: 'boolean' },
  variant: { type: 'string' }, 'one-round': { type: 'boolean' }, 'fresh-second': { type: 'boolean' }, 'store-stats': { type: 'boolean' },
} });
const engines = values.engine === 'both' ? ['ts', 'rust'] : [values.engine];
assert(engines.every(e => ['ts', 'rust'].includes(e)));
assert(!engines.includes('rust') || (values.rust && isAbsolute(values.rust)));
assert(values.output && isAbsolute(values.output));
assert(['darwin', 'linux'].includes(process.platform));
if (process.platform === 'linux') {
  const addresses = Object.values(networkInterfaces()).flat();
  const routes = readFileSync('/proc/net/route', 'utf8').trim().split('\n').slice(1);
  assert(existsSync('/.dockerenv') && addresses.length && addresses.every(addr => addr.internal)
    && routes.every(line => /^lo\s/.test(line)), 'Use a container with --network none.');
}
assert(!values.profile || (process.platform === 'darwin' && isAbsolute(values.profile)));
assert(!values['high-water'] || (values.profile && values.engine === 'rust'), 'Use --high-water with --engine rust and --profile');
assert(!values.probe || isAbsolute(values.probe));
assert(!values.variant || (values.engine === 'rust' && ['omit-agent-history', 'clear-page-cache', 'share-catalog',
  'prune-memory-attachments'].includes(values.variant)));
assert(!(values.gc || values.reclaim) || values.probe, 'GC and reclaim need the allocator probe');
assert(!(values['fresh-second'] && values['one-round']));
assert.equal(process.versions.node, '22.23.4');
const integer = (text, min, max) => {
  const n = Number(text);
  assert(Number.isSafeInteger(n) && n >= min && n <= max, `Invalid number: ${text}`);
  return n;
};
const sizes = values.sizes === '' ? [] : values.sizes.split(',').map(n => integer(n, 32, 51200));
const cohort = integer(values.cohort, 0, 100), cohortSize = integer(values['cohort-size'], 32, 51200);
const sweep = integer(values.sweep, 0, 200);
const fast = values['fast-sweep'];
const mixed = values['mixed-sweep'] === undefined ? 0 : integer(values['mixed-sweep'], 1, 4000);
const jemallocDecay = values['jemalloc-decay-ms'] === undefined ? undefined : integer(values['jemalloc-decay-ms'], 0, 120_000);
assert(jemallocDecay === undefined || (fast && values.engine === 'rust'), 'Decay is for a Rust jemalloc fast sweep');
assert(!fast || !(sweep || values.probe || values.profile || values['one-round'] || values['fresh-second'] || values['store-stats']),
  'The fast sweep runs without pacing, probes or diagnostic options');
assert(!mixed || !(fast || sweep || values.profile || values.reclaim || values['fresh-second']),
  'The mixed sweep replaces size, cohort and other sweep cases and does not request reclaim');
assert(!values['diagnostic-counts'] || (mixed && values.engine === 'rust' && values.probe),
  'Diagnostic counts need the instrumented Rust binary and the probe');
const payload = integer(values.payload, 1024, 65536);
const importPath = relative => fileURLToPath(new URL(relative, import.meta.url));
const signaler = new AbortController();
const { signal } = signaler;
for (const name of ['SIGINT', 'SIGTERM']) process.once(name, () => signaler.abort(new Error(name)));

async function launch(fixture, engine, port) {
  const executable = engine === 'rust' ? [values.rust] : [
    process.execPath, '--import', importPath('../target-hook.mjs'),
    ...(values.probe ? ['--expose-gc', '--import', importPath('./v8-probe.mjs')] : []),
    importPath('../../../../original/apps/felan/dist/daemon-host.js'),
  ];
  const env = [];
  if (values.profile) env.push(`MallocStackLogging=${values['high-water'] ? 'malloc' : 'lite'}`,
    `MallocStackLoggingDirectory=${fixture.env.TMPDIR}`);
  if (values.variant) env.push(`FELAN_MEMORY_VARIANT=${values.variant}`);
  if (jemallocDecay !== undefined) env.push(`_RJEM_MALLOC_CONF=dirty_decay_ms:${jemallocDecay},muzzy_decay_ms:${jemallocDecay}`);
  if (values.probe) {
    env.push(`FELAN_MEMORY_PROBE=${join(fixture.root, 'sample')}`, `FELAN_MEMORY_GC=${Number(values.gc ?? false)}`,
      `${process.platform === 'darwin' ? 'DYLD_INSERT_LIBRARIES' : 'LD_PRELOAD'}=${values.probe}`);
  }
  const macSandbox = () => sandboxProfile(fixture, port) + `
(deny file-read* file-write*
  (subpath ${JSON.stringify(join(userInfo().homedir, '.felan-rust-trial'))})
  (regex #"^/(private/)?tmp/felan-store-copy[^/]*(/|$)"))`;
  const [file, ...args] = [
    ...(process.platform === 'darwin' ? ['/usr/bin/sandbox-exec', '-p', macSandbox()] : []),
    '/usr/bin/env', ...env, ...executable, JSON.stringify(fixture.target), '--host-config', fixture.hostConfig,
  ];
  const child = startChild(fixture, file, args, ['ignore', 'ignore', 'pipe', 'pipe']);
  let stderr = '';
  child.stderr.setEncoding('utf8').on('data', data => { stderr = (stderr + data).slice(-4096); });
  const channel = child.stdio[3];
  channel.on('error', () => {});
  try {
    const ready = await Promise.race([bounded(readiness(channel), 20_000, 'Daemon readiness'), child.done.then(exit => {
      throw new Error(`Launcher exited: ${JSON.stringify(exit)}`);
    })]);
    assert.equal(ready.re, 'launch');
    assert.equal(ready.state, 'ready');
    assert.equal(ready.outcome, 'accepted');
    assert.equal(ready.identity.agentDir, fixture.agent);
    assert.equal(ready.identity.namespaceId, fixture.target.namespaceId);
    assert.deepEqual(ready.identity.rootSet, [fixture.directory]);
    const client = await openClient(fixture, ready.identity, signal);
    await new Promise((resolve, reject) => channel.write(Buffer.from([1]), error => error ? reject(error) : resolve()));
    channel.end();
    return { child, client, identity: ready.identity, async stop() {
      client.close();
      assert(child.kill('SIGTERM'), 'The fixture daemon exited before teardown');
      const exit = await bounded(child.done, 8000, 'Daemon stop');
      assert.equal(exit.code, 0, `Daemon stop ${JSON.stringify(exit)}: ${stderr}`);
    } };
  } catch (error) {
    channel.destroy();
    let log = '';
    try { log = readFileSync(join(fixture.directory, 'runtime/stderr.log'), 'utf8').slice(-4000); }
    catch (e) { if (e.code !== 'ENOENT') throw e; }
    throw new Error(`${error.message}: ${stderr} ${log}`, { cause: error });
  }
}

function rss(pid) {
  const kb = process.platform === 'darwin' ? execFileSync('/bin/ps', ['-o', 'rss=', '-p', String(pid)], { encoding: 'utf8', timeout: 5000 }).trim()
    : readFileSync(`/proc/${pid}/status`, 'utf8').match(/^VmRSS:\s+(\d+) kB$/m)?.[1];
  assert.match(kb, /^\d+$/);
  return Number(kb) * 1024;
}

async function awaitFile(path, tag) {
  const end = performance.now() + 5000;
  for (;;) {
    try {
      const sample = JSON.parse(readFileSync(path, 'utf8'));
      if (sample.tag === tag) return sample;
    } catch (error) { if (error.code !== 'ENOENT') throw error; }
    assert(performance.now() < end, `Probe did not write ${path}`);
    await delay(50, undefined, { signal });
  }
}

async function storeStats(fixture) {
  const { DatabaseSync } = await import('node:sqlite');
  const db = new DatabaseSync(join(fixture.agent, 'daemon-control/control.sqlite'), { readOnly: true });
  try {
    return Object.fromEntries(['sessions', 'projections', 'requests', 'interactions', 'continuations', 'resources'].map(name => [name,
      db.prepare(`SELECT count(*) AS rows, coalesce(sum(length(CAST(data AS BLOB))), 0) AS bytes FROM ${name}`).get(),
    ]));
  } finally { db.close(); }
}

async function sample(fixture, daemon, engine, label, phase, extended = true) {
  await delay(350, undefined, { signal });
  const pid = daemon.child.pid;
  assert.equal(daemon.child.exitCode, null, 'Fixture daemon is no longer running');
  const out = { rss: rss(pid) };
  if (extended && values.probe) {
    const path = join(fixture.root, 'sample');
    const tag = `${values.reclaim && phase.startsWith('evicted') ? 'trim:' : ''}${label}:${phase}`;
    writeFileSync(`${path}.request`, tag);
    renameSync(`${path}.request`, path);
    out.native = await awaitFile(`${path}.native`, tag);
    if (engine === 'ts') out.v8 = await awaitFile(`${path}.v8`, tag);
    out.rssAfterProbe = rss(pid);
  }
  if (extended && values.profile) {
    for (const [name, tool, args] of [['vmmap', 'vmmap', ['-summary', String(pid)]], ['heap', 'heap', ['-s', String(pid)]],
      ...(engine === 'rust' ? [['malloc_history', 'malloc_history', [String(pid), '-callTree']]] : []),
      ...(values['high-water'] ? [['high-water', 'malloc_history', [String(pid), '-callTree', '-highWaterMark']]] : [])]) {
      const path = `${values.profile}-${engine}-${label}-${phase}-${name}.txt`;
      try {
        const stdout = execFileSync(`/usr/bin/${tool}`, args, { timeout: 45_000, maxBuffer: 64 * 1024 * 1024, encoding: 'utf8' });
        writeFileSync(path, stdout);
      } catch (error) {
        writeFileSync(path, `${error.message}\n${error.stdout ?? ''}\n${error.stderr ?? ''}`);
        (out.profileErrors ??= []).push(name);
      }
    }
  }
  if (values['store-stats']) out.store = await storeStats(fixture);
  if (values['diagnostic-counts']) {
    out.counts = await diagnosticStage(fixture, daemon, 1);
  }
  return out;
}

async function diagnosticStage(fixture, daemon, stage) {
  await daemon.client.request('sessions.list', { limit: stage });
  const counts = JSON.parse(readFileSync(join(fixture.root, 'sample.counts'), 'utf8'));
  assert.equal(counts.stage, stage);
  return counts;
}

async function list(client) {
  let cursor;
  const out = new Map();
  do {
    const { result } = await client.request('sessions.list', { limit: 256, ...(cursor ? { cursor } : {}) });
    assert(!cursor || cursor !== result.cursor, 'Repeated sessions.list cursor');
    for (const row of result.entries) {
      assert(!out.has(row.session), `Listed twice: ${row.session}`);
      out.set(row.session, row.residency);
    }
    cursor = result.cursor;
  } while (cursor);
  return out;
}

async function load(daemon, fixtureRow, attached) {
  const { client, identity } = daemon;
  const { name, messages, entries } = fixtureRow;
  const { result } = await client.request('attach', { expected: identity }, name);
  attached.set(name, result.attachmentId);
  const snapshot = result.snapshot;
  const ids = Array.from({ length: entries }, (_, i) => (i + 1).toString(16).padStart(8, '0'));
  const history = await scan(client, 'session.history', { branch: snapshot.branch, revision: snapshot.revision },
    name, new Set(ids.slice(-messages)), snapshot.history);
  const tree = await scan(client, 'session.tree', {}, name, new Set(ids));
  assert.equal(history.entries, messages, `${name}: incomplete history`);
  return { seededEntries: entries, history, tree, catalog: {
    tools: snapshot.catalog.tools?.length, bytes: Buffer.byteLength(JSON.stringify(snapshot.catalog)), commands: snapshot.catalog.commands?.length, models: snapshot.catalog.models?.length,
    digest: createHash('sha256').update(JSON.stringify(snapshot.catalog)).digest('hex'),
  } };
}

async function waitCold(client, names) {
  const end = performance.now() + 100_000;
  for (;;) {
    signal.throwIfAborted();
    const rows = await list(client);
    const states = names.map(name => rows.get(name));
    if (states.every(state => state === 'evicted')) return states.length;
    assert(states.every(state => state === 'warm' || state === 'evicted'), `Unexpected residency: ${JSON.stringify(states)}`);
    assert(performance.now() < end, 'Not every session became evicted in 100 seconds');
    await delay(2000, undefined, { signal });
  }
}

const report = { platform: process.platform, arch: process.arch, node: process.version,
  glibc: process.report.getReport().header.glibcVersionRuntime, host: values.host, payload, variant: values.variant, jemallocDecay,
  freshSecond: values['fresh-second'] ?? false, cases: [] };
function record(row) {
  report.cases.push(row);
  writeFileSync(values.output, JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify({ engine: row.engine, name: row.name, error: row.error,
    measurements: Object.fromEntries(Object.entries(row.samples).map(([key, value]) => [key, value.rss])) }));
}

async function runCase(engine, name, count, kib, eviction, paced = false) {
  let fixture, provider, daemon;
  const row = { engine, name, count, kib, samples: {}, rounds: [] };
  try {
    fixture = isolate(values.host);
    const fresh = eviction && values['fresh-second'];
    const root = paced ? seed(fixture, 'memory-root', kib * 1024, payload) : undefined;
    const seeds = Array.from({ length: fresh ? 2 * count : count }, (_, i) => seed(fixture, `memory-${i}`, kib * 1024, payload, root));
    provider = await scriptedProvider(fixture, [], [], values.host, [], { settings: { builtinExtensions: { powerline: false } } });
    const url = new URL(JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8')).providers.m1.baseUrl);
    assert.equal(url.hostname, '127.0.0.1');
    if (root) {
      daemon = await launch(fixture, engine, Number(url.port));
      await daemon.stop();
      await registerChildren(fixture, root, seeds);
    }
    daemon = await launch(fixture, engine, Number(url.port));
    const measure = (phase, extended) => sample(fixture, daemon, engine, name, phase, extended);
    row.samples.ready = await measure('ready');
    const initial = await list(daemon.client);
    const all = root ? [root, ...seeds] : seeds;
    assert.equal(initial.size, all.length, 'Not every generated session is listed');
    assert(all.every(item => initial.get(item.name) === 'evicted'));
    row.samples.listed = await measure('listed', !values.profile);
    const waitForEviction = eviction && !values['one-round'];
    for (let round = 1; round <= (waitForEviction ? 2 : 1); round++) {
      const group = seeds.slice(fresh && round === 2 ? count : 0, fresh && round === 2 ? 2 * count : count);
      const attached = new Map(), scans = [];
      let peak = 0;
      const start = performance.now();
      for (const [index, input] of group.entries()) {
        if (paced) await delay(Math.max(0, start + index * 500 - performance.now()), undefined, { signal });
        scans.push(await load(daemon, input, attached));
        if (paced) {
          peak = Math.max(peak, rss(daemon.child.pid));
          await daemon.client.request('detach', { attachmentId: attached.get(input.name) }, input.name);
          attached.delete(input.name);
        }
      }
      const sweepMs = Math.round(performance.now() - start);
      const warm = await list(daemon.client);
      if (paced) assert.equal(warm.get(group.at(-1).name), 'warm');
      else assert(group.every(item => warm.get(item.name) === 'warm'));
      row.samples[`loaded${round}`] = await measure(`loaded${round}`);
      for (const [session, attachmentId] of attached) await daemon.client.request('detach', { attachmentId }, session);
      row.samples[`detached${round}`] = await measure(`detached${round}`, !values.profile);
      const cold = waitForEviction ? await waitCold(daemon.client, seeds.map(item => item.name)) : null;
      if (waitForEviction) row.samples[`evicted${round}`] = await measure(`evicted${round}`);
      row.rounds.push({ scans, cold, ...(paced ? { peakSampledRss: peak, sweepMs } : {}) });
    }
    provider.verify();
    row.peakRss = process.platform === 'linux' ? Number(readFileSync(`/proc/${daemon.child.pid}/status`, 'utf8').match(/^VmHWM:\s+(\d+) kB$/m)[1]) * 1024 : undefined;
    await daemon.stop();
  } catch (error) {
    row.error = error.message.replaceAll(fixture?.root ?? '\0', '<fixture>');
    row.errorStack = error.stack?.replaceAll(fixture?.root ?? '\0', '<fixture>');
  } finally {
    daemon?.client.close();
    provider?.close();
    if (fixture) await cleanup(fixture);
    record(row);
  }
}

function oomKills() {
  if (process.platform !== 'linux') return;
  const path = '/sys/fs/cgroup/memory.events';
  if (!existsSync(path)) return;
  const kills = readFileSync(path, 'utf8').match(/^oom_kill (\d+)$/m)?.[1];
  if (kills !== undefined) return Number(kills);
}

async function fastRound(daemon, group, round, checkpoint) {
  const attached = new Map(), start = performance.now();
  try {
    for (const [index, input] of group.entries()) {
      round.attempted = index + 1;
      const startSession = performance.now();
      const scanResult = await load(daemon, input, attached);
      await daemon.client.request('detach', { attachmentId: attached.get(input.name) }, input.name);
      attached.delete(input.name);
      const ms = performance.now() - startSession;
      round.scans.push(scanResult);
      const session = { name: input.name, kib: input.bytes / 1024, ms };
      round.sessions.push(session);
      const resident = checkpoint ? await checkpoint(index + 1) : rss(daemon.child.pid);
      if (resident !== undefined) session.rss = resident;
      if (!checkpoint || resident !== undefined) {
        console.log(JSON.stringify({ pass: round.pass, completed: index + 1, session: input.name, rss: resident, ms }));
      }
    }
  } finally {
    round.sweepMs = performance.now() - start;
    const times = round.sessions.map(session => session.ms).sort((a, b) => a - b);
    if (times.length) {
      const samples = round.sessions.flatMap(session => session.rss === undefined ? [] : [session.rss]);
      if (samples.length) round.peakSampledRss = Math.max(...samples);
      round.lastRss = round.sessions.at(-1).rss;
      round.medianMs = (times[Math.floor((times.length - 1) / 2)] + times[Math.floor(times.length / 2)]) / 2;
      round.p90Ms = times[Math.ceil(times.length * 0.9) - 1];
    }
  }
}

async function countCold(client, names) {
  const states = await list(client);
  let cold = 0;
  for (const name of names) {
    const state = states.get(name);
    assert(state === 'evicted' || state === 'warm', `${name}: unexpected residency ${state}`);
    if (state === 'evicted') cold++;
  }
  return cold;
}

async function runFastSweep(engine) {
  let fixture, provider, daemon;
  const startKills = oomKills();
  const sizes = fastSweepSizes();
  const row = { engine, name: 'fast-sweep', count: sizes.length, samples: {}, rounds: [] };
  try {
    fixture = isolate(values.host);
    const seeds = sizes.map((kib, i) => seed(fixture, `memory-${String(i).padStart(3, '0')}`, kib * 1024, payload));
    provider = await scriptedProvider(fixture, [], [], values.host, [], { settings: { builtinExtensions: { powerline: false } } });
    const url = new URL(JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8')).providers.m1.baseUrl);
    assert.equal(url.hostname, '127.0.0.1');
    daemon = await launch(fixture, engine, Number(url.port));
    await daemon.stop();
    daemon = undefined;
    await registerRoots(fixture, seeds);
    daemon = await launch(fixture, engine, Number(url.port));
    const initial = await list(daemon.client);
    assert.deepEqual([...initial.keys()], seeds.map(input => input.name), 'Unexpected initial listing order');
    assert([...initial.values()].every(state => state === 'evicted'), 'A seeded root was initially warm');
    const seedsByName = new Map(seeds.map(input => [input.name, input]));
    const group = [...initial.keys()].map(name => seedsByName.get(name));
    row.samples.listed = { rss: rss(daemon.child.pid) };
    const first = { pass: 1, scans: [], sessions: [] };
    row.rounds.push(first);
    await fastRound(daemon, group, first);
    row.samples.last = { rss: first.lastRss };
    const until = performance.now() + 90_000;
    first.cold = await countCold(daemon.client, initial.keys());
    await delay(Math.max(0, until - performance.now()), undefined, { signal });
    row.samples.idle90 = { rss: rss(daemon.child.pid) };
    row.samples.idle90.cold = await countCold(daemon.client, initial.keys());
    assert.equal(row.samples.idle90.cold, group.length, 'Not every session was evicted after 90 seconds');
    const second = { pass: 2, scans: [], sessions: [] };
    row.rounds.push(second);
    const replay = group.slice(0, 50);
    await fastRound(daemon, replay, second);
    row.samples.replay = { rss: second.lastRss };
    second.cold = await countCold(daemon.client, replay.map(input => input.name));
    provider.verify();
    if (process.platform === 'linux') {
      const status = readFileSync(`/proc/${daemon.child.pid}/status`, 'utf8');
      row.peakRss = Number(status.match(/^VmHWM:\s+(\d+) kB$/m)[1]) * 1024;
    }
    await daemon.stop();
  } catch (error) {
    row.error = error.message.replaceAll(fixture?.root ?? '\0', '<fixture>');
    if (daemon && (daemon.child.exitCode !== null || daemon.child.signalCode !== null)) {
      row.daemonExit = { code: daemon.child.exitCode, signal: daemon.child.signalCode };
    }
  } finally {
    const endKills = oomKills();
    if (startKills !== undefined && endKills !== undefined) row.oomKills = endKills - startKills;
    daemon?.client.close();
    provider?.close();
    if (fixture) await cleanup(fixture);
    record(row);
  }
}

async function runMixedSweep(engine) {
  let fixture, provider, daemon;
  const row = { engine, name: 'mixed-sweep', count: mixed, samples: {}, rounds: [] };
  try {
    fixture = isolate(values.host);
    provider = await scriptedProvider(fixture, [], [], values.host, [], { settings: { builtinExtensions: { powerline: false } } });
    const url = new URL(JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8')).providers.m1.baseUrl);
    assert.equal(url.hostname, '127.0.0.1');
    daemon = await launch(fixture, engine, Number(url.port));
    await daemon.stop();
    daemon = undefined;
    const seeds = [];
    for (const [index, item] of mixedSweepPlan(mixed).entries()) {
      signal.throwIfAborted();
      const parent = item.parent === null ? undefined : seeds[item.parent];
      const name = `memory-${String(index).padStart(4, '0')}`;
      seeds.push({ ...seed(fixture, name, item.kib * 1024, payload, parent), parent, legacy: item.legacy });
    }
    row.fixture = { roots: seeds.filter(item => !item.parent && !item.legacy).length,
      children: seeds.filter(item => item.parent).length, legacy: seeds.filter(item => item.legacy).length,
      bytes: seeds.reduce((sum, item) => sum + item.bytes, 0), messages: seeds.reduce((sum, item) => sum + item.messages, 0) };
    await registerMixed(fixture, seeds);
    daemon = await launch(fixture, engine, Number(url.port));
    const measure = phase => sample(fixture, daemon, engine, row.name, phase);
    row.samples.ready = await measure('ready');
    const initial = await list(daemon.client);
    assert.equal(initial.size, seeds.length, 'Not every generated session is listed');
    assert(seeds.every(item => initial.get(item.name) === 'evicted'), 'A seeded session was missing or initially warm');
    row.samples.listed = await measure('listed');
    const first = { pass: 1, scans: [], sessions: [] };
    row.rounds.push(first);
    const checkpoints = new Set(mixedSweepCheckpoints(mixed));
    await fastRound(daemon, seeds, first, async index => {
      if (!checkpoints.has(index)) return;
      return (row.samples[`opened${index}`] = await measure(`opened${index}`)).rss;
    });
    if (values['store-stats']) {
      assert.equal(row.samples.listed.store.sessions.rows, seeds.length - row.fixture.legacy);
      assert.equal(row.samples[`opened${mixed}`].store.sessions.rows, seeds.length, 'Some legacy files were not registered');
    }
    if (!values['one-round']) {
      await delay(75_000, undefined, { signal });
      row.cold = await waitCold(daemon.client, seeds.map(item => item.name));
      row.samples.evicted = await measure('evicted');
      if (values['diagnostic-counts']) {
        for (const [phase, stage] of [['noStatements', 2], ['noPages', 3], ['noRows', 4]]) {
          await diagnosticStage(fixture, daemon, stage);
          row.samples[phase] = await measure(phase);
          if (values['store-stats']) assert.deepEqual(row.samples[phase].store, row.samples.evicted.store);
        }
      }
    }
    provider.verify();
    await daemon.stop();
  } catch (error) {
    row.error = error.message.replaceAll(fixture?.root ?? '\0', '<fixture>');
    row.errorStack = error.stack?.replaceAll(fixture?.root ?? '\0', '<fixture>');
  } finally {
    daemon?.client.close();
    provider?.close();
    if (fixture) await cleanup(fixture);
    record(row);
  }
}

for (const engine of engines) {
  if (mixed) {
    signal.throwIfAborted();
    await runMixedSweep(engine);
    continue;
  }
  if (fast) {
    signal.throwIfAborted();
    await runFastSweep(engine);
    continue;
  }
  for (const kib of sizes) {
    signal.throwIfAborted();
    await runCase(engine, `${kib}KiB`, 1, kib, false);
  }
  if (cohort) {
    signal.throwIfAborted();
    await runCase(engine, 'eviction', cohort, cohortSize, true);
  }
  if (sweep) {
    signal.throwIfAborted();
    await runCase(engine, 'child-sweep', sweep, 100, true, true);
  }
}
if (report.cases.some(row => row.error || Object.values(row.samples).some(s => s.profileErrors?.length))) process.exitCode = 1;

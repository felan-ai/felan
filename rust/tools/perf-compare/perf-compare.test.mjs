import assert from 'node:assert/strict';
import { once } from 'node:events';
import { existsSync, renameSync, symlinkSync } from 'node:fs';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { test } from 'node:test';
import { bounded, check, cleanup, isolate, sandboxProfile, startChild, validateTarget } from './isolation.mjs';
import { summarizeSample } from './profile.mjs';
import { checkCases, compare, statistics, summarize } from './report.mjs';

const sample = (name, value, check = 'ok') => ({ name, status: 'ok', metrics: { wall: { value, unit: 'ms' } }, check });
const trial = (engine, cases, warmup = false) => ({ host: 'm1', engine, trial: +!warmup, warmup, cases });

test('statistics use an even-sample median, nearest-rank p95, and full range', () => {
  const values = Array.from({ length: 20 }, (_, i) => 20 - i);
  assert.deepEqual(statistics(values), { n: 20, median: 10.5, p95: 19, min: 1, max: 20, spread: 19 });
  assert.equal(values[0], 20);
  assert.deepEqual(statistics([0]), { n: 1, median: 0, p95: 0, min: 0, max: 0, spread: 0 });
  assert.throws(() => statistics([]), /finite/);
  assert.throws(() => statistics([Infinity]), /finite/);
});

test('summary excludes warm-ups and failures without adding zero samples', () => {
  const rows = summarize([
    trial('typescript', [sample('hello', 100)], true),
    trial('typescript', [sample('hello', 20), { name: 'attach', status: 'fail' }]),
    trial('typescript', [sample('hello', 30)]),
    trial('rust', [sample('hello', 0)]),
  ]);
  assert.deepEqual(rows.map(({ engine, n, median }) => [engine, n, median]), [['typescript', 2, 25], ['rust', 1, 0]]);
});

test('checks use a measured TypeScript recording, report drift, and count successful Rust matches', () => {
  const result = checkCases([
    trial('typescript', [sample('hello', 500, 'warm-up')], true),
    trial('rust', [sample('hello', 12), sample('resume', 20, 'wrong'), sample('fork', 20)]),
    trial('typescript', [sample('hello', 300), sample('resume', 30)]),
  ]);
  assert.deepEqual(result.references, { 'm1/hello': 'ok', 'm1/resume': 'ok' });
  assert.equal(result.matched, 1);
  assert.deepEqual(result.differences.map(({ name, reason }) => [name, reason]), [
    ['resume', 'Outcome differs from TypeScript'],
    ['fork', 'No successful TypeScript recording'],
  ]);
});

test('comparison flags a changed setup and keeps metrics missing from either report', () => {
  const empty = { format: 1, checks: { differences: [] }, trials: [], profiles: [] };
  const before = { ...empty, machine: 'old', summary: summarize([trial('rust', [sample('hello', 12)])]) };
  const after = { ...empty, machine: 'new', summary: summarize([trial('rust', [sample('attach', 20)])]) };
  const result = compare(before, after);
  assert.match(result, /Warning: these results differ in machine/);
  assert.match(result, /hello.wall .*n\/a/);
  assert.match(result, /attach.wall .*n\/a/);
});

test('sample parser attributes leaf self counts once and excludes known waiting stacks', () => {
  const raw = `Call graph:
    12 Thread_1
      10 felan_json::write_value  (in felan-daemon) + 32 [0xaa]
        4 __memcpy  (in libsystem_platform.dylib) + 8 [0xbb]
      2 kevent  (in libsystem_kernel.dylib) + 4 [0xcc]
    3 Thread_2
      3 sqlite3_step  (in felan-daemon) + 6 [0xdd]
Total number in stack (recursive counted multiple, when >=5):`;
  const parsed = summarizeSample(raw);
  assert.equal(parsed.selfSamples, 13);
  assert.equal(parsed.waiting, 2);
  assert.deepEqual(parsed.functions.map(([, n]) => n), [6, 4, 3]);
  assert.deepEqual(parsed.subsystems.slice(0, 2), [['JSON writing', 10], ['SQLite', 3]]);
});

test('fixtures have private, separate homes, runtime directories, and environment allowlists', async () => {
  const fixtures = [];
  const env = process.env.FELAN_PERF_TEST_CANARY;
  process.env.FELAN_PERF_TEST_CANARY = 'must not be inherited';
  try {
    fixtures.push(isolate('m1'), isolate('packaged'));
    const [a, b] = fixtures;
    assert.notEqual(a.root, b.root);
    for (const fixture of fixtures) {
      check(fixture);
      assert.equal(fixture.env.FELAN_PERF_TEST_CANARY, undefined);
      assert.equal(fixture.env.NODE_OPTIONS, undefined);
      assert.equal(fixture.env.FELAN_DAEMON_FIXTURE_HOST_IO, '1');
      assert(!fixture.root.includes('session-compare'));
    }
    assert.throws(() => validateTarget(a.root, a.env, b.target));
    assert.throws(() => validateTarget(a.root, a.env, { ...a.target, kind: 'production' }));
    assert.throws(() => validateTarget(a.root, { ...a.env, HOME: b.env.HOME }, a.target));
    assert.throws(() => sandboxProfile(a, 0), /Invalid loopback/);
  } finally {
    if (env === undefined) delete process.env.FELAN_PERF_TEST_CANARY;
    else process.env.FELAN_PERF_TEST_CANARY = env;
    for (const fixture of fixtures) await cleanup(fixture);
  }
  for (const fixture of fixtures) assert(!existsSync(fixture.root), 'Fixture directory leaked');
});

test('target validation rejects symlinks even when the path stays inside its fixture', async () => {
  const fixture = isolate('m1');
  try {
    const oldHome = join(fixture.root, 'other-home');
    renameSync(fixture.env.HOME, oldHome);
    symlinkSync(oldHome, fixture.env.HOME);
    assert.throws(() => validateTarget(fixture.root, fixture.env, fixture.target), /cannot be a symlink/);
  } finally {
    await cleanup(fixture);
  }
});

test('sandbox allows only the configured loopback TCP port', { skip: process.platform !== 'darwin' }, async () => {
  const fixture = isolate('m1');
  const servers = [createServer((socket) => socket.end()), createServer((socket) => socket.end())];
  try {
    for (const server of servers) {
      server.listen(0, '127.0.0.1');
      await once(server, 'listening');
    }
    const [allowed, denied] = servers.map((server) => server.address().port);
    const script = `const net = require('node:net');
      function connect(port) { return new Promise(resolve => {
        const socket = net.connect(port, '127.0.0.1');
        socket.once('error', error => resolve(error.code));
        socket.once('connect', () => { socket.destroy(); resolve('allowed'); });
      }); }
      (async () => console.log(await connect(${allowed}), await connect(${denied})))();`;
    const child = startChild(fixture, '/usr/bin/sandbox-exec', ['-p', sandboxProfile(fixture, allowed), process.execPath, '-e', script], [
      'ignore',
      'pipe',
      'pipe',
    ]);
    let output = '', errors = '';
    child.stdout.on('data', (data) => {
      output += data;
    });
    child.stderr.on('data', (data) => {
      errors += data;
    });
    assert.deepEqual(await bounded(child.done, 5000, 'Sandbox probe'), { code: 0, signal: null }, errors);
    assert.match(output.trim(), /^allowed (?:EPERM|EACCES)$/);
  } finally {
    for (const server of servers) server.close();
    await cleanup(fixture);
  }
});

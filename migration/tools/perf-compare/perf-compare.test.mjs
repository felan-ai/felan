import assert from 'node:assert/strict';
import { once } from 'node:events';
import { existsSync, mkdirSync, readFileSync, renameSync, symlinkSync } from 'node:fs';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { test } from 'node:test';
import { provider } from '../session-compare/provider.mjs';
import { openClient } from './daemon.mjs';
import { bounded, check, cleanup, isolate, sandboxProfile, startChild, validateTarget } from './isolation.mjs';
import { summarizeSample } from './profile.mjs';
import { makeProvider, nowMs } from './provider.mjs';
import { checkCases, compare, markdown, statistics, summarize } from './report.mjs';
import { pacedTiming } from './timing.mjs';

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

test('thread matrix checks against TypeScript and reports each prototype separately against the unchanged Rust build', () => {
  const trials = ['typescript', 'baseline', 'rust-1', 'rust-4'].map((engine, i) => ({
    ...trial(engine, [sample('hello', 100 - i * 10, i === 3 ? 'different' : 'ok')]), load: [9 + i, 3, 3],
  }));
  const checks = checkCases(trials);
  assert.equal(checks.matched, 2);
  assert.deepEqual(checks.differences.map(({ engine }) => engine), ['rust-4']);
  const result = markdown({ threadMatrix: [1, 4], maxLoad: 14, summary: summarize(trials), checks, trials,
    profiles: [], machine: {}, loadStart: [9], loadEnd: [12] });
  assert.match(result, /Unchanged Rust .*Rust with 1 thread/);
  assert.match(result, /Unchanged Rust .*Rust with 4 threads/);
  assert.match(result, /m1\/rust-4\/active \| 12\.00/);
  assert.match(result, /load limit: 14/);
});

test('comparison flags a changed setup and keeps metrics missing from either report', () => {
  const empty = { format: 1, checks: { differences: [] }, trials: [], profiles: [] };
  const before = { ...empty, machine: 'old', summary: summarize([trial('rust', [sample('hello', 12)])]) };
  const after = { ...empty, machine: 'new', pacedOnly: false, paces: ['shared'], summary: summarize([trial('rust', [sample('attach', 20)])]) };
  const result = compare(before, after);
  assert.match(result, /Warning: these results differ in machine\./);
  assert.match(result, /hello.wall .*n\/a/);
  assert.match(result, /attach.wall .*n\/a/);
});

test('paired thread matrices compare the baseline at the same thread count', () => {
  const trials = ['typescript', 'baseline', 'baseline-4', 'rust-4'].map((engine, i) => ({
    ...trial(engine, [sample('stream.burst', 100 + i * 10)]), load: [3, 3, 3],
  }));
  const result = markdown({ threadMatrix: [4], baselineMatrix: true, summary: summarize(trials),
    checks: checkCases(trials), trials, profiles: [], machine: {}, loadStart: [3], loadEnd: [3] });
  assert.match(result, /Unchanged Rust with 4 threads/);
  assert.match(result, /120\.000 .*130\.000 .*8\.3%/);
  assert.equal(checkCases(trials).matched, 3);
});

test('paced timings separate pauses, coalesced text frames, and final client completion', () => {
  const provider = {
    writes: [{ end: 1, at: 100 }, { end: 64, at: 104 }, { end: 65, at: 107 }],
    pauses: [2], yieldMs: 0, writeFalse: 0, blockedAtPauseEnd: 0, drainMs: 0,
  };
  const clients = [
    { frames: [{ end: 64, at: 105 }, { end: 65, at: 110 }], end: 113 },
    { frames: [{ end: 65, at: 111 }], end: 115 },
  ];
  const { metrics, raw } = pacedTiming(provider, clients, 65);
  assert.deepEqual(raw, { provider, clients });
  const values = Object.fromEntries(Object.entries(metrics).map(([key, { value }]) => [key, value]));
  assert.equal(values['provider-span'], 7);
  assert.equal(values['pause-total'], 2);
  assert.equal(values['pause-median'], 2);
  assert.equal(values['pause-p95'], 2);
  assert.equal(values['pause-max'], 2);
  assert.equal(values['last-write-to-last-text'], 4);
  assert.equal(values['last-write-to-last-frame'], 8);
  assert.equal(values['write-to-text-p95'], 11);
  assert.throws(() => pacedTiming({ ...provider, pauses: [] }, clients, 65));
});

test('reports keep paced variants and their trial loads separate', () => {
  const trials = ['shared', 'process'].flatMap((pace, i) => ['typescript', 'rust'].map((engine) => ({
    ...trial(engine, [sample('stream.long', 100 + i, `outcome-${pace}`)]), pace, load: [2.4 + i, 3, 3],
  })));
  const summary = summarize(trials), checks = checkCases(trials);
  assert.equal(summary.length, 4);
  assert.equal(checks.matched, 2);
  const result = markdown({ summary, checks, trials, profiles: [], machine: {}, loadStart: [2], loadEnd: [3] });
  assert.match(result, /m1\/process\/stream.long.wall/);
  assert.match(result, /m1\/shared\/rust\/active \| 2\.40/);
  assert.match(result, /m1\/process\/typescript\/active \| 3\.40/);
});

test('paced providers reproduce the original wire reply and share a monotonic clock', async () => {
  const fixtures = ['original', 'shared', 'process'].map(() => isolate('m1'));
  const cleanupProviders = [];
  const script = { model: 'long', stream: { deltas: 65, sessions: 1, pause: 1, timed: true },
    usage: { prompt_tokens: 12, completion_tokens: 65, total_tokens: 77 } };
  const payload = JSON.stringify({ model: 'long', messages: [] });
  const fetchReply = async (url) => {
    const response = await fetch(url, { method: 'POST', body: payload, signal: AbortSignal.timeout(5000) });
    assert.equal(response.status, 200);
    return response.text();
  };
  try {
    const original = await provider(fixtures[0], [{
      model: script.model, usage: script.usage,
      parts: Array.from({ length: 65 }, (_, i) => ({ text: 'x', ...(i === 64 && { delay: 1 }) })),
    }], [], 'm1', [], { extraModels: [{ id: 'long' }] });
    cleanupProviders.push(original.close);
    const { providers } = JSON.parse(readFileSync(join(fixtures[0].agent, 'models.json'), 'utf8'));
    const expected = await fetchReply(`${providers.m1.baseUrl}/chat/completions`);
    original.verify();
    for (const [fixture, pace] of [[fixtures[1], 'shared'], [fixtures[2], 'process']]) {
      const fake = await makeProvider(fixture, 'm1', [script], pace);
      if (fake.close) cleanupProviders.push(fake.close);
      const before = nowMs();
      assert.equal(await fetchReply(`http://127.0.0.1:${fake.port}/v1/chat/completions`), expected);
      const after = nowMs();
      const { peak, trace } = await fake.read('long');
      assert.equal(peak, 1);
      assert.equal(trace.pauses.length, 1);
      assert.deepEqual(trace.writes.map(({ end }) => end), [1, 64, 65]);
      assert(before <= trace.writes[0].at && trace.writes.at(-1).at <= after);
      await fake.verify();
    }
  } finally {
    for (const close of cleanupProviders) close();
    for (const fixture of fixtures) await cleanup(fixture);
  }
  for (const fixture of fixtures) assert(!existsSync(fixture.root), 'Fixture directory leaked');
});

test('byte capture waits for provider completion and replays frames with their receive timestamps', async () => {
  const fixture = isolate('m1');
  const identity = { namespaceId: fixture.target.namespaceId };
  const providerDone = Promise.withResolvers(), notification = Promise.withResolvers();
  let peer, client;
  const server = createServer((socket) => {
    peer = socket;
    socket.once('data', (data) => {
      const { id } = JSON.parse(data);
      socket.write(JSON.stringify({ re: id, outcome: 'accepted', result: { identity } }) + '\n');
    });
  });
  try {
    mkdirSync(join(fixture.directory, 'runtime'));
    server.listen(fixture.endpoint);
    await once(server, 'listening');
    client = await openClient(fixture, identity, AbortSignal.timeout(5000));
    client.onFrame({ frame: (frame, at, deferred) => notification.resolve({ frame, at, deferred }), reject: notification.reject });
    notification.promise.catch(() => {});
    client.countBytes(providerDone.promise);
    const line = '{"event":"synthetic"}\n';
    const sentAt = nowMs();
    peer.write(line.slice(0, -1));
    peer.write(line.slice(-1));
    const captureDeadline = AbortSignal.timeout(3000);
    while (client.byteCapture().bytes < Buffer.byteLength(line)) {
      captureDeadline.throwIfAborted();
      await new Promise(setImmediate);
    }
    const beforeReplay = nowMs();
    assert.equal(client.byteCapture().replayedAt, undefined);
    providerDone.resolve();
    const { frame, at, deferred } = await bounded(notification.promise, 3000, 'Replay');
    assert.deepEqual(frame, JSON.parse(line));
    assert.equal(deferred, true);
    assert(sentAt <= at && at <= beforeReplay && beforeReplay <= client.byteCapture().replayedAt);
  } finally {
    client?.close();
    peer?.destroy();
    server.close();
    await cleanup(fixture);
  }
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

test('the perf launcher creates a packaged session without installers or inherited model CLIs', {
  skip: process.platform !== 'darwin', timeout: 25000,
}, async t => {
  const { createLocalSession, offlineProbe } = await import('../offline-probe.mjs');
  const { fixtureTools } = await import('../session-compare/fixture-tools.mjs');
  const { launch } = await import('./daemon.mjs');
  const probe = await offlineProbe(t);
  const f = isolate('packaged');
  let model, running;
  try {
    const bin = join(f.root, 'test-installer');
    fixtureTools(bin, probe.tools);
    f.env.PATH = `${bin}:${f.env.PATH}`;
    model = await provider(f, [], [], 'packaged');
    const { providers } = JSON.parse(readFileSync(join(f.agent, 'models.json'), 'utf8'));
    running = await launch(f, undefined, Number(new URL(providers.m1.baseUrl).port), AbortSignal.timeout(12000));
    const logs = await createLocalSession(f.directory, f.work);
    running.client.close();
    await running.stop();
    probe.verify(f.env.HOME, logs + running.diagnostics());
  } finally { running?.client.close(); model?.close(); await cleanup(f); }
});

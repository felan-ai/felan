import assert from 'node:assert/strict';
import { existsSync, lstatSync, readFileSync, renameSync, symlinkSync, unlinkSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { drive } from './driver.mjs';
import { assertLaunch, assertTarget, paths, reserve, root, trustedExecutable } from './isolation.mjs';
import { differences, normalized } from './normalize.mjs';

const uuid = 'ac554108-96f3-4682-8425-347237b3b043';
const second = '89083019-9710-4042-8d5f-ee75e04bff44';
const iso = '2026-12-01T04:05:06.789Z';
const startedAt = Date.parse(iso);
const target = { kind: 'isolated', directory: paths.rt, storeRoots: [paths.rt] };
const posixMac = { skip: process.platform !== 'darwin' && 'Requires the macOS sandbox' };

const scriptedChild = () => Object.assign(new EventEmitter(), {
  stdin: new PassThrough(), stdout: new PassThrough(), stderr: new PassThrough(),
});

test('scripted editor reply waits without delaying incoming agent messages', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const child = scriptedChild(), artifacts = {}, writes = [];
  child.stdin.on('data', chunk => writes.push(chunk.toString()));
  const io = drive({ steps: [{ reply: { id: 7, result: {} }, replyDelayMs: 100 }] },
    child, {}, artifacts, new AbortController().signal);
  const run = io.run();
  child.stdout.write('{"jsonrpc":"2.0","method":"session/update"}\n');
  t.mock.timers.tick(99);
  await Promise.resolve();
  assert.deepEqual(writes, []);
  t.mock.timers.tick(1);
  await run;
  io.save();
  assert.deepEqual(writes, ['{"jsonrpc":"2.0","id":7,"result":{}}\n']);
  assert.deepEqual(artifacts['exchange.jsonl'].trim().split('\n').map(line => JSON.parse(line).side), ['agent', 'editor']);
});

test('scripted editor delay rejects invalid steps and cancels without writing', async () => {
  for (const step of [
    { send: { id: 1 }, replyDelayMs: 100 },
    ...[-1, 0.5, Infinity, 2147483648].map(replyDelayMs => ({ reply: { id: 1, result: {} }, replyDelayMs })),
  ]) {
    const child = scriptedChild();
    await assert.rejects(drive({ steps: [step] }, child, {}, {}, new AbortController().signal).run(), /replyDelayMs/);
    assert.equal(child.stdin.readableLength, 0);
  }
  const child = scriptedChild(), controller = new AbortController();
  const run = drive({ steps: [{ reply: { id: 1, result: {} }, replyDelayMs: 10000 }] }, child, {}, {}, controller.signal).run();
  controller.abort();
  await assert.rejects(run, { name: 'AbortError' });
  assert.equal(child.stdin.readableLength, 0);
});

function fixture(fn) {
  const instance = reserve({}, 'ts');
  try { return fn(instance); } finally { instance.dispose(); }
}

test('matches generated IDs across artifacts without masking fixed content or field order', () => {
  const files = {
    'exchange.jsonl': `{"result":{"sessionId":"${uuid}","text":"Fixed ${second}"}}\n`,
    'daemon-frames.jsonl': `{"frame":{"id":"${second}","session":"${uuid}","params":{"branch":"1a2b3c4d"}}}\n`,
  };
  const out = normalized(files);
  assert.equal(out['exchange.jsonl'], `{"result":{"sessionId":"<id:2>","text":"Fixed ${second}"}}\n`);
  assert.equal(out['daemon-frames.jsonl'], '{"frame":{"id":"<id:1>","session":"<id:2>","params":{"branch":"<id:3>"}}}\n');
  const wrongSession = { ...files, 'exchange.jsonl': files['exchange.jsonl'].replace(uuid, second) };
  assert.equal(differences(out, normalized(wrongSession)).length, 1);
  const wrongOrder = { ...files, 'exchange.jsonl': `{"result":{"text":"Fixed ${second}","sessionId":"${uuid}"}}\n` };
  assert.equal(differences(out, normalized(wrongOrder)).length, 1);
});

test('normalizes fixture paths, exact provider port, and only clock fields in the capture interval', () => {
  const output = normalized({
    'daemon-frames.jsonl': `{"timestamp":"${iso}","createdAt":${startedAt + 1},"updatedAt":"2022-01-03T03:04:05.000Z"}\n`,
    'stderr.txt': `${root}/rt /tmp/felan-acp-compare/work 127.0.0.1:8080 localhost:8081 99.0.0.1:8080\n`,
  }, { port: 8080, startedAt, endedAt: startedAt + 10 });
  assert.equal(output['daemon-frames.jsonl'], '{"timestamp":"<instant>","createdAt":"<instant>","updatedAt":"2022-01-03T03:04:05.000Z"}\n');
  assert.equal(output['stderr.txt'], '<root>/rt <root>/work 127.0.0.1:<port> localhost:8081 99.0.0.1:8080\n');
});

test('matches a generated TaskCreate ID in the exchange and the provider body', () => {
  const args = {
    'exchange.jsonl': '{"params":{"update":{"content":[{"type":"content","content":{"type":"text","text":"Created T-A1B2C3: Bake a pie"}}]}}}\n',
    'provider-requests.jsonl': '{"body":"Created T-A1B2C3: Bake a pie. Created T-B2C3D4: An unrelated task"}\n',
  };
  assert.equal(normalized(args)['provider-requests.jsonl'], '{"body":"Created <id:1>: Bake a pie. Created T-B2C3D4: An unrelated task"}\n');
});

const setupFrame = (id, op, params, connection = 'cli2') =>
  JSON.stringify({ connection, frame: { v: 1, id: `<id:${id}>`, op: `host.setup.${op}`, params } }) + '\n';
const job = { jobId: '<id:2>' };
const setupRead = (id, params = job, connection) => setupFrame(id, 'read', params, connection);
const terminalCapture = frames => ({ 'terminal.stdout': '', 'daemon-frames.jsonl': frames });

test('joins repeated terminal setup reads on either side of an action and adjusts later generated IDs', () => {
  const start = setupFrame(1, 'start', { kind: 'login', provider: 'example', method: 'api_key' });
  for (const op of ['answer', 'cancel']) {
    const action = id => setupFrame(id, op, op === 'answer' ? { ...job, promptId: `<id:${id + 1}>`, text: 'synthetic' } : job);
    const one = terminalCapture(start + setupRead(3) + action(4) + setupRead(6));
    const many = terminalCapture(start + setupRead(3) + setupRead(4) + action(5) + setupRead(7) + setupRead(8));
    assert.deepEqual(differences(one, many), []);
    assert.deepEqual(differences(many, one), []);
  }
});

test('keeps setup read boundaries, frame shape, and IDs used by other frames', () => {
  const cancel = setupFrame(4, 'cancel', job);
  const expected = terminalCapture(setupRead(3) + cancel + setupRead(5));
  for (const frames of [
    setupRead(3) + cancel,
    cancel + setupRead(3) + setupRead(5),
    setupRead(3) + setupRead(6, { jobId: '<id:1>' }) + cancel + setupRead(5),
    setupRead(3) + setupRead(6, job, 'cli3') + cancel + setupRead(5),
    setupRead(3) + setupRead(6, { ...job, extra: true }) + cancel + setupRead(5),
    setupRead(3) + setupRead(3) + cancel + setupRead(5),
    setupRead(3) + setupRead(4) + cancel + setupRead(5),
  ]) {
    assert.equal(differences(expected, terminalCapture(frames)).length, 1, frames);
  }
  assert.equal(differences(
    { 'daemon-frames.jsonl': setupRead(3) },
    { 'daemon-frames.jsonl': setupRead(3) + setupRead(4) },
  ).length, 1);
});

test('reports the first difference per file with one-based Unicode columns', () => {
  assert.deepEqual(differences(
    { a: 'one\n🚲 blue\nother\n', b: 'same\n', c: '' },
    { a: 'one\n🚲 violet\ndifferent\n', b: 'same\nnew\n', d: '' },
  ), [
    'a:2:3: expected "🚲 blue", got "🚲 violet"',
    'b:2:1: expected "", got "new"',
    'c:1:1: missing artifact',
    'd:1:1: unexpected artifact',
  ]);
});

test('reserves a fresh private root and refuses to reuse it', posixMac, () => {
  fixture(({ env, sandbox }) => {
    assert.throws(() => reserve({}, 'ts'), { code: 'EEXIST' });
    assert.equal(lstatSync(root).mode & 0o777, 0o700);
    assert.equal(env.FELAN_DAEMON_COMMAND, paths.daemonShim);
    assert.equal(env.HOME, paths.home);
    assert.equal(env.FELAN_AGENT_DIR, paths.agent);
    assert.equal(env.TMPDIR, paths.tmp);
    assert(!Object.hasOwn(env, 'OPENAI_API_KEY'));
    assert.throws(() => sandbox(0));
    sandbox(32123);
    assert.match(readFileSync(paths.profile, 'utf8'), /localhost:32123/);
    assert.equal(lstatSync(paths.daemonShim).mode & 0o777, 0o700);
  });
  assert(!existsSync(root));
});

test('rejects production, wrong roots, sensitive paths, and unknown launch flags', posixMac, () => {
  fixture(({ env }) => {
    assert.deepEqual(assertLaunch([JSON.stringify(target)], env), target);
    assert.throws(() => assertTarget({ ...target, kind: 'production' }, env));
    assert.throws(() => assertTarget({ ...target, directory: paths.work }, env));
    assert.throws(() => assertTarget({ ...target, storeRoots: [paths.rt, paths.work] }, env));
    assert.throws(() => assertTarget(target, { ...env, HOME: paths.work }));
    assert.throws(() => assertTarget(target, { ...env, FELAN_AGENT_DIR: paths.work }));
    assert.throws(() => assertLaunch([JSON.stringify(target), '--host-config', join(paths.work, 'other.json')], env));
    assert.throws(() => assertLaunch([JSON.stringify(target), '--replace', '{}'], env));
    assert.throws(() => trustedExecutable('felan --daemon-runtime /tmp/other'));
  });
});

test('rejects a symbolic link substituted for the agent directory', posixMac, () => {
  fixture(({ env }) => {
    const saved = paths.agent + '.saved';
    renameSync(paths.agent, saved);
    symlinkSync(saved, paths.agent);
    try { assert.throws(() => assertTarget(target, env), /Not a private fixture directory/); }
    finally { unlinkSync(paths.agent); renameSync(saved, paths.agent); }
  });
});

test('the ACP launcher creates a packaged session without installers or inherited model CLIs', { ...posixMac, timeout: 25000 }, async t => {
  const { capture } = await import('./driver.mjs');
  const { offlineProbe, packagedHost } = await import('../offline-probe.mjs');
  const { fileURLToPath } = await import('node:url');
  const probe = await offlineProbe(t);
  const scenario = { host: fileURLToPath(packagedHost), tools: probe.tools, steps: [
    { send: { id: 1, method: 'initialize', params: { protocolVersion: 1, clientCapabilities: {} } } }, { wait: { id: 1, result: {} } },
    { send: { id: 2, method: 'session/new', params: { cwd: '${work}', mcpServers: [] } } }, { wait: { id: 2, result: {} } },
  ] };
  const result = await capture(scenario, 'ts', 'ts', AbortSignal.timeout(20000), (env, log) => probe.verify(env.HOME, log));
  assert.ifError(result.error);
  assert.match(result.artifacts['daemon-frames.jsonl'], /"op":"sessions.create"/);
});

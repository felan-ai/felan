import assert from 'node:assert/strict';
import { once } from 'node:events';
import { existsSync, lstatSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { test } from 'node:test';
import { attached, originalCases } from './catalog.mjs';
import { assertFixture, fixture, killFixtureGroups, reserve, root, sandbox, start, tmp, wrapper } from './isolation.mjs';
import { readTap } from './native-tap.mjs';
import { differences, normalize } from './normalize.mjs';

const context = { path: '/private/tmp/felan-cli-compare/001', directory: '/private/tmp/felan-cli-compare/rt-001', repo: '/work/repo', port: 41901, namespaceId: 'cli-00ab' };
const v4 = '6b2b156c-c87d-4c33-9fe5-cf12e084b053';
const v7 = '019aeab0-e3d3-7010-8446-cccc1a21d736';

test('client frames retain order, token identity, and their recorded arguments', () => {
  const lines = [
    `{"connection":"300:2","frame":{"id":"${v4}","params":{"branch":"1badbabe","cwd":"${context.path}/work"}}}`,
    `{"connection":"300:3","frame":{"id":"${v7}","session":"${v4}","params":{"branch":"ab12bc36","directory":"${context.directory}"}}}`,
    `{"connection":"300:2","frame":{"op":"hello","params":{"namespaceId":"${context.namespaceId}"}}}`,
  ].join('\n');
  assert.equal(normalize(lines, 'client.jsonl', context), [
    '{"connection":1,"frame":{"id":"<uuid4:1>","params":{"branch":"<entry:1>","cwd":"<fixture>/work"}}}',
    '{"connection":2,"frame":{"id":"<uuid7:2>","session":"<uuid4:1>","params":{"branch":"ab12bc36","directory":"<fixture>/rt"}}}',
    '{"connection":1,"frame":{"op":"hello","params":{"namespaceId":"<namespace>"}}}',
  ].join('\n'));
});

test('only the fixture provider port and the fixture directory change', () => {
  const original = `127.0.0.1:41901 127.0.0.1:419010 127.0.0.1:41902 https://example.invalid:41901 ${context.path.slice(1).replaceAll('/', '-')}`;
  assert.equal(normalize(original, 'provider.jsonl', context), '127.0.0.1:<port> 127.0.0.1:419010 127.0.0.1:41902 https://example.invalid:41901 <fixture-slug>');
});

test('clock rules keep seeded times, revisions, and non-native durations', () => {
  const now = Date.now(), iso = new Date(now).toISOString();
  const text = `{"type":"message_end","timestamp":${now},"entry":{"timestamp":"${iso}","durationMs":101,"revision":1}}\n` +
    '{"type":"unknown","timestamp":1641179047000,"durationMs":12}\n';
  assert.equal(normalize(text, 'stdout', { started: now }),
    '{"type":"message_end","timestamp":"<now-ms>","entry":{"timestamp":"<now-iso>","durationMs":"<elapsed-ms>","revision":1}}\n' +
    '{"type":"unknown","timestamp":1641179047000,"durationMs":12}\n');
});

test('the diff names the first line and Unicode column in every unequal artifact', () => {
  assert.deepEqual(differences({ stdout: 'x\n🐈x\ny\n', stderr: 'e', exit: '0\n' }, { stdout: 'x\n🐈y\ny\n', exit: '1\n' }), [
    'stdout:2:2: expected "🐈x", got "🐈y"', 'stderr:1:1: missing artifact', 'exit:1:1: expected "0", got "1"',
  ]);
});

test('native capture reassembles frames by connection and refuses incomplete records', t => {
  const scratch = mkdtempSync(join(tmp, 'felan-cli-tap-test-'));
  t.after(() => rmSync(scratch, { recursive: true }));
  const file = join(scratch, 'wire');
  function record(connection, payload) {
    const bytes = Buffer.from(payload), head = Buffer.alloc(12);
    head.writeUInt32LE(42, 0); head.writeUInt32LE(connection, 4); head.writeUInt32LE(bytes.length, 8);
    return Buffer.concat([head, bytes]);
  }
  writeFileSync(file, Buffer.concat([record(1, '{"op":'), record(2, '{"v":1}\n'), record(1, '"hello"}\n')]));
  assert.equal(readTap(file), '{"connection":"42:2","frame":{"v":1}}\n{"connection":"42:1","frame":{"op":"hello"}}\n');
  assert.equal(lstatSync(file).size, 0);
  writeFileSync(file, record(1, 'partial'));
  assert.throws(() => readTap(file), /Incomplete native IPC frame/);
});

test('the reviewed and attached catalogs have distinct names and explicit launch targets', () => {
  const reviewed = originalCases();
  assert.equal(reviewed.length, 56);
  assert(Object.keys(attached).length >= 60);
  const names = [...reviewed.map(([name]) => name), ...Object.keys(attached)];
  assert.equal(names.length, new Set(names).size);
  // These exact invocations end in the argument parser, before a target is resolved: their recordings hold no frame to a
  // daemon. Any other voice invocation starts or finds an owner and must name the fixture's runtime.
  const parsedOnly = [['voice', '--help'], ['voice', '--unknown'], ['voic', '--help']].map(args => JSON.stringify(args));
  for (const [name, scenario] of Object.entries(attached)) {
    for (const { args } of scenario.steps) {
      if (['savings', 'update', 'acp'].includes(args[0]) || parsedOnly.includes(JSON.stringify(args))) continue;
      assert(args.some((arg, index) => arg === '--daemon-runtime' && args[index + 1] === '@runtime@'), name);
    }
  }
});

test('reservation and target validation reject unsafe aliases, environment, and production targets', t => {
  const release = reserve();
  t.after(release);
  assert.throws(reserve, { code: 'EEXIST' });
  const f = fixture(1);
  assert.equal(assertFixture(f.environment, f.target), f.path);
  assert.throws(() => assertFixture(f.environment, { kind: 'production' }));
  assert.throws(() => assertFixture(f.environment, { ...f.target, namespaceId: 'production' }));
  assert.throws(() => assertFixture(f.environment, { ...f.target, storeRoots: [tmp] }));
  assert.throws(() => assertFixture({ ...f.environment, HOME: tmp }));
  assert.throws(() => assertFixture({ ...f.environment, FELAN_AGENT_DIR: f.work }));
  rmSync(f.environment.TMPDIR, { recursive: true });
  symlinkSync(f.environment.HOME, f.environment.TMPDIR);
  assert.throws(() => assertFixture(f.environment));
});

test('fixture cleanup signals each group once, even when the process list repeats it', () => {
  const client = process.pid + 1, wrapper = client + 1, daemon = wrapper + 1;
  const signaled = [];
  killFixtureGroups([{ pid: client }], () => {
    assert.deepEqual(signaled, [client]);
    return [{ pid: client, group: client }, { pid: wrapper, group: wrapper }, { pid: daemon, group: wrapper }];
  }, group => signaled.push(group));
  assert.deepEqual(signaled, [client, wrapper]);
});

test('fixture cleanup propagates a group signal error without retrying', () => {
  const group = process.pid + 1, failure = Object.assign(new Error('kill EPERM'), { code: 'EPERM' });
  let attempts = 0;
  assert.throws(() => killFixtureGroups([], () => [{ pid: group, group }], () => {
    attempts++;
    throw failure;
  }), error => error === failure);
  assert.equal(attempts, 1);
});

test('the native wrapper leaves host failures to the daemon and supplies digests only after resolution', {
  skip: process.platform !== 'darwin', timeout: 25000,
}, async t => {
  const release = reserve();
  t.after(release);
  const validHost = readFileSync(new URL('../../session-cases/host.m1.json', import.meta.url), 'utf8');
  for (const [index, host] of [undefined, '{', validHost].entries()) {
    const f = fixture(index + 1);
    const backend = join(f.path, 'bin', 'native-probe');
    writeFileSync(backend, '#!/bin/sh\nprintf \'%s\\n\' "$@"\nexit 19\n', { mode: 0o700 });
    f.environment.FELAN_CLI_COMPARE_BACKEND = backend;
    const config = join(f.work, 'host.json');
    if (host !== undefined) writeFileSync(config, host);
    const args = [JSON.stringify(f.target), '--host-config', config, '--foreground'];
    const { child, done } = start(f, sandbox(f), process.execPath, [wrapper, ...args]);
    t.after(() => { if (child.exitCode === null && child.signalCode === null) process.kill(-child.pid, 'SIGKILL'); });
    const result = await done;
    assert.equal(result.code, 19, result.stderr);
    assert.equal(result.stderr, '');
    const received = result.stdout.trimEnd().split('\n');
    assert.deepEqual(received.slice(0, args.length), args);
    if (host === validHost) {
      assert.equal(received.length, args.length + 4);
      assert.equal(received[args.length], '--provider-digest');
      assert.match(received[args.length + 1], /^[a-f0-9]{64}$/u);
      assert.equal(received[args.length + 2], '--config-digest');
      assert.match(received[args.length + 3], /^[a-f0-9]{64}$/u);
    } else assert.deepEqual(received, args);
  }
});

test('the sandbox permits only its fixture socket, one TCP port, and fixture writes', { skip: process.platform !== 'darwin' }, async t => {
  const release = reserve(), f = fixture(1);
  t.after(release);
  const file = join(root, 'outside.txt');
  writeFileSync(file, 'original');
  const declared = join(f.directory, 'runtime', 'ipc.sock'), denied = join(f.path, 'denied.sock');
  const allowedTCP = createServer(socket => socket.end());
  const deniedTCP = createServer(socket => socket.end());
  const allowedIPC = createServer(socket => socket.end());
  const deniedIPC = createServer(socket => socket.end());
  const servers = [allowedTCP, deniedTCP, allowedIPC, deniedIPC];
  t.after(() => { for (const server of servers) server.close(); });
  allowedTCP.listen(0, '127.0.0.1'); deniedTCP.listen(0, '127.0.0.1'); allowedIPC.listen(declared); deniedIPC.listen(denied);
  await Promise.all(servers.map(server => once(server, 'listening')));
  const port = allowedTCP.address().port;
  const profile = sandbox(f, port);
  const probe = `
    const net = require('node:net'), fs = require('node:fs');
    const outcomes = [];
    function tryConnect(options) {
      return new Promise(resolve => {
        const socket = net.createConnection(options);
        socket.once('connect', () => { socket.destroy(); resolve('connected'); });
        socket.once('error', e => resolve(e.code));
      });
    }
    (async () => {
      outcomes.push(await tryConnect({ host: '127.0.0.1', port: ${port} }));
      outcomes.push(await tryConnect({ host: '127.0.0.1', port: ${deniedTCP.address().port} }));
      outcomes.push(await tryConnect({ path: ${JSON.stringify(declared)} }));
      outcomes.push(await tryConnect({ path: ${JSON.stringify(denied)} }));
      try { fs.writeFileSync(${JSON.stringify(file)}, 'changed'); } catch (e) { outcomes.push(e.code); }
      fs.writeFileSync('inside.txt', 'inside');
      console.log(JSON.stringify(outcomes));
    })();`;
  const { done } = start(f, profile, process.execPath, ['-e', probe]);
  const result = await done;
  assert.equal(result.code, 0, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), ['connected', 'EPERM', 'connected', 'EPERM', 'EPERM']);
  assert.equal(readFileSync(file, 'utf8'), 'original');
  assert(existsSync(join(f.work, 'inside.txt')));
});

test('the CLI launcher creates a packaged session without installers or inherited model CLIs', {
  skip: process.platform !== 'darwin', timeout: 25000,
}, async t => {
  const { copyFileSync } = await import('node:fs');
  const { cli } = await import('./isolation.mjs');
  const { provider } = await import('../session-compare/provider.mjs');
  const { logText, offlineProbe, packagedHost, reapPackagedDaemon } = await import('../offline-probe.mjs');
  const probe = await offlineProbe(t);
  const release = reserve();
  let f, profile, model, launched;
  const run = (...args) => start(f, profile, process.execPath, [cli, ...args, '--daemon-runtime', f.directory]).done;
  try {
    f = fixture(1, 'ts', { tools: probe.tools });
    copyFileSync(packagedHost, join(f.agent, 'host.json'));
    model = await provider(f, [{ parts: [{ text: 'Fixture reply.' }] }], [], 'packaged');
    const { providers } = JSON.parse(readFileSync(join(f.agent, 'models.json'), 'utf8'));
    profile = sandbox(f, Number(new URL(providers.m1.baseUrl).port));
    launched = true;
    const result = await run('--mode', 'json', 'One fixture turn');
    assert.equal(result.code, 0, result.stderr);
    assert.match(result.stdout, /Fixture reply/);
    model.verify();
    const logs = await run('daemon', 'logs');
    assert.equal(logs.code, 0, logs.stderr);
    probe.verify(f.environment.HOME, logs.stdout + logText(join(f.path, 'daemon.stderr')) + logText(join(f.directory, 'runtime/stderr.log')));
  } finally {
    try {
      if (launched) await run('daemon', 'stop', '--force');
    } finally {
      if (launched) await reapPackagedDaemon(f.directory);
      model?.close(); release();
    }
  }
});

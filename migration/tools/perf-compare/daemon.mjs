import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { readFileSync } from 'node:fs';
import { connect } from 'node:net';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readControlFrame } from '../../../original/apps/daemon/dist/daemon/ipc.js';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { JsonLineDecoder } from '../../../original/packages/session-protocol/dist/index.js';
import { bounded, check, daemonPid, sandboxProfile, startChild } from './isolation.mjs';
import { nowMs } from './provider.mjs';

const entry = fileURLToPath(new URL('../../../original/apps/felan/dist/daemon-host.js', import.meta.url));
const hook = fileURLToPath(new URL('./target-hook.mjs', import.meta.url));
const requestTimeout = 30_000;

function uuid7() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = 0x70 | (bytes[6] & 15);
  bytes[8] = 0x80 | (bytes[8] & 63);
  const hex = bytes.toString('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

// Every fixture gets a new Git stub. macOS can delay its first sandboxed run for seconds,
// and the first session of a daemon pays it when the memory extension looks up the project.
// An installation with git installed does not pay that, so the stub is run once before the daemon starts.
function warmFixtureTools(fixture, profile) {
  const warmup = spawnSync('/usr/bin/sandbox-exec', ['-p', profile, join(fixture.root, 'bin/git'), 'rev-parse', '--show-toplevel'], {
    cwd: fixture.work, env: fixture.env, timeout: 60000,
  });
  if (warmup.error) throw new Error(`Fixture Git warmup failed: ${warmup.error.message}; status ${warmup.status}; stderr ${warmup.stderr}`, { cause: warmup.error });
  assert.equal(warmup.status, 128);
  assert.equal(warmup.stderr.length, 0);
}

export async function launch(fixture, binary, port, signal, { warmTools = true } = {}) {
  const profile = sandboxProfile(fixture, port);
  if (warmTools) warmFixtureTools(fixture, profile);
  const command = binary ? [binary] : [process.execPath, '--import', hook, entry];
  const start = performance.now();
  const monitor = startChild(fixture, '/usr/bin/time', [
    '-l',
    '/usr/bin/sandbox-exec',
    '-p',
    profile,
    ...command,
    JSON.stringify(fixture.target),
    '--host-config',
    fixture.hostConfig,
  ], ['ignore', 'ignore', 'pipe', 'pipe']);
  let stderr = '';
  monitor.stderr.setEncoding('utf8').on('data', (data) => {
    stderr = (stderr + data).slice(-16_384);
  });
  const channel = monitor.stdio[3];
  channel.on('error', () => {});
  function diagnostic() {
    try {
      return readFileSync(join(fixture.directory, 'runtime/stderr.log'), 'utf8').slice(-4000);
    } catch (error) {
      if (error.code !== 'ENOENT') throw error;
      return '';
    }
  }
  try {
    signal.throwIfAborted();
    const ready = await Promise.race([
      readControlFrame(channel, 15_000),
      monitor.done.then((exit) => {
        throw new Error(`Launch exited: ${JSON.stringify(exit)}`);
      }),
    ]);
    assert.equal(ready.re, 'launch');
    assert.equal(ready.state, 'ready');
    assert.equal(ready.outcome, 'accepted');
    const { identity } = ready;
    assert.equal(identity.agentDir, fixture.agent);
    assert.equal(identity.namespaceId, fixture.target.namespaceId);
    assert.deepEqual(identity.rootSet, [fixture.directory]);
    const client = await openClient(fixture, identity, signal);
    const helloMs = performance.now() - start;
    await new Promise((resolve, reject) => channel.write(Buffer.from([1]), (error) => error ? reject(error) : resolve()));
    channel.end();
    const pid = daemonPid(fixture, monitor);
    const checkedPid = () => {
      assert.equal(daemonPid(fixture, monitor), pid, 'Daemon PID changed');
      return pid;
    };
    return {
      pid,
      checkedPid,
      client,
      identity,
      helloMs,
      diagnostics: () => `${stderr}\n${diagnostic()}`,
      async stop() {
        process.kill(checkedPid(), 'SIGTERM');
        const exit = await bounded(monitor.done, 8000, 'Daemon stop');
        assert.equal(exit.code, 0, `Daemon stop ${JSON.stringify(exit)}: ${stderr} ${diagnostic()}`);
        const peak = stderr.match(/^\s*(\d+)\s+maximum resident set size$/m);
        assert(peak, `time(1) did not report peak RSS: ${stderr}`);
        return Number(peak[1]);
      },
    };
  } catch (error) {
    channel.destroy();
    throw new Error(`${error.message}. Launcher stderr: ${stderr.trim()} Daemon log: ${diagnostic().trim()}`, { cause: error });
  }
}

export async function openClient(fixture, identity, signal) {
  check(fixture);
  signal.throwIfAborted();
  const socket = connect(fixture.endpoint), decoder = new JsonLineDecoder();
  const pending = new Map(), listeners = new Set();
  let failure, backlog, replayTimer, replayedAt, countedBytes = 0;
  const fail = (error) => {
    failure ??= error;
    for (const { reject } of pending.values()) reject(failure);
    for (const listener of listeners) listener.reject(failure);
    clearTimeout(replayTimer);
    backlog = undefined;
    socket.destroy();
  };
  const abort = () => fail(signal.reason);
  signal.addEventListener('abort', abort, { once: true });
  socket.on('error', fail);
  socket.on('close', () => {
    signal.removeEventListener('abort', abort);
    fail(new Error('Daemon socket closed'));
  });
  function decode(data, at, deferred) {
    try {
      for (const frame of decoder.push(data)) {
        if (frame.re) pending.get(frame.re)?.resolve(frame);
        else for (const listener of listeners) listener.frame(frame, at, deferred);
      }
    } catch (error) {
      fail(error);
    }
  }
  const quietMs = 100;
  function replay() {
    const remaining = quietMs - (nowMs() - (backlog.at(-1)?.at ?? -Infinity));
    if (remaining > 0) {
      replayTimer = setTimeout(replay, Math.ceil(remaining));
      return;
    }
    const captured = backlog;
    backlog = undefined;
    replayedAt = nowMs();
    for (const { data, at } of captured) {
      if (failure) break;
      decode(data, at, true);
    }
  }
  socket.on('data', (data) => {
    const at = nowMs();
    if (!backlog) decode(data, at, false);
    else {
      countedBytes += data.length;
      backlog.push({ data, at });
    }
  });
  const client = {
    close: () => socket.destroy(),
    countBytes(until) {
      assert(!backlog && replayedAt === undefined, 'Already capturing socket bytes');
      backlog = [];
      void until.then(() => {
        // A coalesced final frame can arrive well after the provider finishes.
        if (backlog) replayTimer = setTimeout(replay, 500);
      }, fail);
    },
    byteCapture: () => ({ bytes: countedBytes, replayedAt }),
    onFrame(listener) {
      if (failure) listener.reject(failure);
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    async request(op, params = {}, session) {
      if (failure) throw failure;
      const id = uuid7();
      const start = performance.now();
      const response = new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
      try {
        socket.write(JSON.stringify({ v: 1, id, op, ...(session === undefined ? {} : { session }), params }) + '\n');
        const frame = await bounded(response, requestTimeout, op);
        const ms = performance.now() - start;
        assert.equal(frame.outcome, 'accepted', `${op}: ${frame.outcome} ${JSON.stringify(frame.error ?? null)}`);
        return { result: frame.result, ms };
      } finally {
        pending.delete(id);
      }
    },
  };
  try {
    await bounded(once(socket, 'connect'), 4000, 'Unix socket connect');
    const hello = await client.request('hello', {
      clientVersion: FELAN_VERSION,
      protocol: 1,
      kind: 'headless',
      interactionKinds: ['form'],
      capabilities: [],
      target: { kind: 'isolated', runtimeDir: join(fixture.directory, 'runtime'), fixtureRoot: fixture.directory },
    });
    assert.deepEqual(hello.result.identity, identity);
    return client;
  } catch (error) {
    client.close();
    throw error;
  }
}

export function resources(pid) {
  const report = execFileSync('/bin/ps', ['-o', 'time=,rss=', '-p', String(pid)], { encoding: 'utf8' }).trim();
  const match = report.match(/^(\d+(?::\d+)*\.\d+)\s+(\d+)$/);
  assert(match, `Unsupported ps CPU/RSS format: ${report}`);
  return { cpu: match[1].split(':').reduce((seconds, value) => seconds * 60 + Number(value), 0), rss: Number(match[2]) * 1024 };
}

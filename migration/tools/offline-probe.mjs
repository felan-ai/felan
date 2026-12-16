import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { on, once } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { connect } from 'node:net';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { newRequestId } from '../../original/apps/felan/dist/client/client.js';
import { FELAN_VERSION } from '../../original/apps/felan/dist/version.js';

export const packagedHost = new URL('../../original/apps/felan/src/host.json', import.meta.url);
export const logText = path => existsSync(path) ? readFileSync(path, 'utf8') : '';

export async function offlineProbe(t) {
  const root = mkdtempSync(join(realpathSync('/tmp'), 'felan-offline-test-'));
  t.after(() => rmSync(root, { recursive: true }));
  const bin = join(root, 'bin');
  mkdirSync(bin);
  for (const cli of ['claude', 'agy']) {
    writeFileSync(join(bin, cli), `#!/bin/sh\n: > "$HOME/forbidden-${cli}"\nexit 127\n`, { mode: 0o700 });
  }
  const old = { PATH: process.env.PATH, FELAN_DEPENDENCY_INSTALLS: process.env.FELAN_DEPENDENCY_INSTALLS };
  t.after(() => {
    for (const [key, value] of Object.entries(old)) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
  });
  process.env.PATH = `${bin}:${old.PATH ?? '/usr/bin:/bin'}`;
  process.env.FELAN_DEPENDENCY_INSTALLS = 'allow';
  let requests = 0;
  const endpoint = createServer((_, response) => {
    requests++;
    response.writeHead(404).end();
  });
  endpoint.listen(0, '127.0.0.1');
  t.after(() => { endpoint.closeAllConnections(); return new Promise(resolve => endpoint.close(resolve)); });
  await once(endpoint, 'listening');
  const url = `http://127.0.0.1:${endpoint.address().port}/installer`;
  const tools = {
    rtk: { script: 'exit 127' },
    curl: { script: `: > "$HOME/forbidden-installer"\nexec /usr/bin/curl --noproxy '*' --max-time 2 --fail '${url}'` },
  };
  return { tools, verify(home, log) {
    for (const name of ['claude', 'agy', 'installer']) {
      assert(!existsSync(join(home, `forbidden-${name}`)), `${name} ran`);
    }
    assert.equal(requests, 0, 'The fixture installer received a request');
    assert.doesNotMatch(log, /Downloading the pinned|Installing RTK|official RTK installer|"installing":true/i);
  } };
}

export async function createLocalSession(directory, cwd, { antigravity = false } = {}) {
  const signal = AbortSignal.timeout(8000);
  const runtimeDir = join(directory, 'runtime');
  const socket = connect(join(runtimeDir, 'ipc.sock'));
  socket.on('error', () => socket.destroy());
  const lines = createInterface({ input: socket });
  try {
    await once(socket, 'connect', { signal });
    async function request(op, params, session) {
      const id = newRequestId();
      const result = onceReply(id);
      socket.write(JSON.stringify({ v: 1, id, op, params, session }) + '\n');
      const frame = await result;
      assert.equal(frame.outcome, 'accepted', JSON.stringify(frame));
      return frame.result;
    }
    async function onceReply(id) {
      for await (const [line] of on(lines, 'line', { signal })) {
        const frame = JSON.parse(line);
        if (frame.re === id) return frame;
      }
      throw Error('A reply was missing');
    }
    const { identity } = await request('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: [], capabilities: [], target: { kind: 'isolated', runtimeDir, fixtureRoot: directory } });
    const { sessionId } = await request('sessions.create', { cwd });
    const { snapshot } = await request('attach', { expected: identity }, sessionId);
    assert.equal(snapshot.catalog.models.some(model => model.provider === 'antigravity'), antigravity);
    await request('close', {}, sessionId);
    const { entries } = await request('host.logs', { limit: 100 });
    return entries.map(entry => entry.message).join('\n');
  } finally { lines.close(); socket.destroy(); }
}

export async function reapPackagedDaemon(directory) {
  const target = `"kind":"isolated","directory":${JSON.stringify(directory)}`;
  const pids = () => execFileSync('/bin/ps', ['-axww', '-o', 'pid=,state=,command='], { encoding: 'utf8', maxBuffer: 64 << 20 })
    .split('\n').flatMap(line => {
      const [, pid, stat, command] = /^\s*(\d+)\s+(\S+)\s+(.*)$/.exec(line) ?? [];
      return command?.includes('daemon-host.js') && command.includes(target) && !stat.startsWith('Z') ? [Number(pid)] : [];
    });
  for (const signal of ['SIGTERM', 'SIGKILL']) {
    for (const pid of pids()) {
      try { process.kill(pid, signal); } catch (error) { if (error.code !== 'ESRCH') throw error; }
    }
    for (let i = 0; i < 10 && pids().length; i++) await sleep(50);
  }
  assert.deepEqual(pids(), [], 'The packaged fixture daemon did not exit');
}

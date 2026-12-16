import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { EventEmitter, once } from 'node:events';
import { mkdirSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { check } from '../../tools/session-compare/isolation.mjs';
import { connectLocalIpc } from '../../../original/apps/daemon/dist/daemon/ipc.js';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { newRequestId } from '../../../original/apps/felan/dist/client/client.js';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';

export const session = 'live-history-load';
export const append = 'Append while the client reads old history.';
export const oldest = 'History fixture 001';

export function seed(i) {
  check(i);
  const timestamp = '2022-01-03T03:04:05.000Z';
  const rows = [{ type: 'session', version: 3, id: session, timestamp, cwd: i.work }];
  let parentId = null;
  for (let n = 1; n <= 260; n++) {
    const id = n.toString(16).padStart(8, '0');
    const content = [{ type: 'text', text: `History fixture ${String(n).padStart(3, '0')}` }];
    rows.push({ type: 'message', id, parentId, timestamp, message: { role: 'user', content, timestamp: Date.parse(timestamp) } });
    parentId = id;
  }
  rows.push({ type: 'thinking_level_change', id: '00ffffff', parentId, timestamp, thinkingLevel: 'off' });
  const dir = join(i.agent, 'sessions', `--${i.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  writeFileSync(join(dir, `${timestamp.replace(/[:.]/g, '-')}_${session}.jsonl`), rows.map(row => JSON.stringify(row) + '\n').join(''), { flag: 'wx' });
}

export function reader(stream) {
  const rows = [], signal = new EventEmitter();
  const lines = createInterface({ input: stream });
  let failed;
  lines.on('line', line => {
    try { rows.push(JSON.parse(line)); }
    catch (error) { failed = error; }
    signal.emit('change');
  });
  lines.on('close', () => { failed ??= new Error('The peer closed its stream'); signal.emit('change'); });
  return { rows, async wait(predicate) {
    const deadline = AbortSignal.timeout(20_000);
    for (;;) {
      const frame = rows.find(predicate);
      if (frame) return frame;
      if (failed) throw failed;
      await once(signal, 'change', { signal: deadline });
    }
  } };
}

export async function writer(i, identity, id = session) {
  check(i);
  const socket = await connectLocalIpc(i.resolved);
  const feed = reader(socket);
  async function send(op, params, session) {
    const id = newRequestId();
    socket.write(JSON.stringify({ v: 1, id, op, ...(session && { session }), params }) + '\n');
    const response = await feed.wait(frame => frame.re === id);
    assert.equal(response.outcome, 'accepted', `${op}: ${JSON.stringify(response.error)}`);
    return response.result;
  }
  try {
    await send('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless', interactionKinds: [], capabilities: [], target: protocolTarget(i.resolved) });
    await send('sessions.list', { cwd: i.work });
    await send('attach', { expected: identity }, id);
    return { async append(text = append) {
      const { runId } = await send('prompt', { text }, id);
      const message = await feed.wait(frame => frame.change?.type === 'message.completed' && frame.change.message.content[0]?.text === text);
      const moved = await feed.wait(frame => frame.change?.type === 'branch.updated' && frame.change.branch === message.change.message.entryId);
      return { moved, settled: () => feed.wait(frame => frame.change?.type === 'run.updated' && frame.change.run.id === runId && frame.change.run.state === 'idle') };
    }, close: () => socket.destroy() };
  } catch (error) { socket.destroy(); throw error; }
}

export async function historyGate(i) {
  check(i);
  const library = join(i.root, 'history-gate.dylib'), path = join(i.root, 'page-gate'), arm = join(i.root, 'page-arm');
  execFileSync('/usr/bin/clang', ['-dynamiclib', '-std=c17', '-D_DARWIN_C_SOURCE', '-Wall', '-Wextra', '-Werror', '-O2',
    fileURLToPath(new URL('./history-gate.c', import.meta.url)), '-o', library]);
  const server = createServer(), sockets = new Set();
  const deadline = AbortSignal.timeout(90_000);
  const gated = once(server, 'connection', { signal: deadline });
  gated.catch(() => {});
  let count = 0;
  const requests = [];
  server.on('connection', socket => {
    const index = count++;
    sockets.add(socket);
    socket.on('error', () => {});
    socket.once('close', () => sockets.delete(socket));
    const request = reader(socket).wait(frame => frame.op === 'session.history');
    requests[index] = request;
    if (index > 0) void request.then(() => socket.write('y'), () => socket.destroy());
  });
  server.listen(path);
  await once(server, 'listening');
  return {
    env: { DYLD_INSERT_LIBRARIES: library, FELAN_HISTORY_FIXTURE_ENDPOINT: i.resolved.endpoint, FELAN_HISTORY_FIXTURE_GATE: path, FELAN_HISTORY_FIXTURE_ARM: arm },
    arm: () => writeFileSync(arm, '', { flag: 'wx' }),
    requests: () => Promise.all(requests),
    async wait() {
      const [socket] = await gated;
      const request = await requests[0];
      assert(request.params.cursor);
      return { request, release: () => socket.write('y') };
    },
    close() { for (const socket of sockets) socket.destroy(); server.close(); },
  };
}

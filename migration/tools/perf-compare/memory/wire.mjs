import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { connect } from 'node:net';
import { join } from 'node:path';
import { FELAN_VERSION } from '../../../../original/apps/felan/dist/version.js';
import { JsonLineDecoder, parseControlResponse } from '../../../../original/packages/session-protocol/dist/index.js';
import { bounded, check } from '../isolation.mjs';

export async function readiness(channel) {
  const decoder = new JsonLineDecoder();
  let bytes = 0;
  for await (const chunk of channel.iterator({ destroyOnReturn: false })) {
    bytes += chunk.length;
    assert(bytes <= 16384, 'Oversized daemon readiness response');
    const frames = decoder.push(chunk);
    assert(frames.length <= 1, 'Multiple readiness frames');
    if (frames.length) return parseControlResponse(frames[0]);
  }
  throw new Error('Daemon closed before readiness');
}

function uuid7() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = 0x70 | (bytes[6] & 15);
  bytes[8] = 0x80 | (bytes[8] & 63);
  const hex = bytes.toString('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export async function openClient(fixture, identity, signal) {
  check(fixture);
  const socket = connect(fixture.endpoint), decoder = new JsonLineDecoder(), pending = new Map();
  let failure;
  function fail(error) {
    failure ??= error;
    for (const { reject } of pending.values()) reject(failure);
    socket.destroy();
  }
  const abort = () => fail(signal.reason);
  signal.addEventListener('abort', abort, { once: true });
  socket.on('error', fail);
  socket.on('close', () => {
    signal.removeEventListener('abort', abort);
    fail(new Error('Daemon socket closed'));
  });
  socket.on('data', data => {
    try {
      for (const frame of decoder.push(data)) if (frame.re) pending.get(frame.re)?.resolve(frame);
    } catch (error) { fail(error); }
  });
  const client = {
    close: () => socket.destroy(),
    async request(op, params = {}, session) {
      signal.throwIfAborted();
      if (failure) throw failure;
      const id = uuid7();
      const response = new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
      try {
        socket.write(JSON.stringify({ v: 1, id, op, session, params }) + '\n');
        const frame = await bounded(response, 30_000, op);
        assert.equal(frame.outcome, 'accepted', `${op}: ${frame.outcome} ${JSON.stringify(frame.error ?? null)}`);
        return frame;
      } finally { pending.delete(id); }
    },
  };
  try {
    await bounded(once(socket, 'connect'), 4000, 'Unix socket connect');
    const { result } = await client.request('hello', {
      clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless', interactionKinds: ['form'], capabilities: [],
      target: { kind: 'isolated', runtimeDir: join(fixture.directory, 'runtime'), fixtureRoot: fixture.directory },
    });
    assert.deepEqual(result.identity, identity);
    return client;
  } catch (error) {
    client.close();
    throw error;
  }
}

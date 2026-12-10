import { randomBytes } from 'node:crypto';
import { createConnection } from 'node:net';
import { once } from 'node:events';

function uuid7() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = 0x70 | (bytes[6] & 15);
  bytes[8] = 0x80 | (bytes[8] & 63);
  const hex = bytes.toString('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

const maxFrameCharacters = 64 * 1024 * 1024;
export async function connect(socketPath, signal, notify = () => {}) {
  signal.throwIfAborted();
  const socket = (typeof socketPath === 'function' ? await socketPath(signal) : createConnection(socketPath)).setEncoding('utf8');
  let pending, buffer = '', failure;
  const fail = error => {
    failure = error;
    pending?.reject(error);
    pending = undefined;
    socket.destroy();
  };
  const abort = () => fail(signal.reason);
  signal.addEventListener('abort', abort, { once: true });
  socket.on('error', fail);
  socket.on('close', () => {
    signal.removeEventListener('abort', abort);
    fail(new Error('Socket closed'));
  });
  socket.on('data', chunk => {
    try {
      buffer += chunk;
      let start = 0, end;
      while ((end = buffer.indexOf('\n', start)) !== -1) {
        if (end - start > maxFrameCharacters) throw new Error('Frame too large');
        const frame = JSON.parse(buffer.slice(start, end));
        start = end + 1;
        if (frame.re === pending?.id && pending) {
          const reply = pending;
          pending = undefined;
          reply.resolve(frame);
        } else if (frame.re === undefined) notify(frame);
        else throw new Error('Unexpected reply');
      }
      buffer = buffer.slice(start);
      if (buffer.length > maxFrameCharacters) throw new Error('Frame too large');
    } catch (error) { fail(error); }
  });
  try {
    if (socket.connecting) await once(socket, 'connect', { signal });
    signal.throwIfAborted();
  }
  catch (error) { fail(error); throw error; }
  return {
    request(op, params, session) {
      signal.throwIfAborted();
      if (failure) throw failure;
      if (pending) throw new Error('Previous request has not resolved');
      return new Promise((resolve, reject) => {
        const id = uuid7();
        pending = { id, resolve, reject };
        socket.write(`${JSON.stringify({ v: 1, id, op, params, ...(session === undefined ? {} : { session }) })}\n`);
      });
    },
    close() { socket.destroy(); },
  };
}

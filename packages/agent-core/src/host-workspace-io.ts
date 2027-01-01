import { watch } from 'node:fs';
import { realpath, stat } from 'node:fs/promises';
import { Agent } from 'node:http';
import { sep } from 'node:path';
import type { AgentRuntimeLoopbackWebSocket, AgentRuntimeLoopbackWebSocketHandlers } from './runtime.js';

// Do not let the process-wide HTTP agent proxy the loopback connection.
let loopbackAgent: Agent | undefined;

export async function connectLoopbackWebSocket(
  url: string,
  handlers: AgentRuntimeLoopbackWebSocketHandlers,
): Promise<AgentRuntimeLoopbackWebSocket> {
  const target = new URL(url);
  if (target.protocol !== 'ws:' || target.hostname !== '127.0.0.1' || target.username || target.password || target.hash) {
    throw new Error('Expected a loopback WebSocket URL on 127.0.0.1');
  }

  const { default: WebSocket } = await import('ws');
  const socket = new WebSocket(target, { agent: loopbackAgent ??= new Agent(), followRedirects: false, handshakeTimeout: 10_000 });
  socket.on('message', (data, isBinary) => {
    if (isBinary) socket.close(1003);
    else handlers.onMessage(data.toString());
  });
  await new Promise<void>((resolve, reject) => {
    let opened = false;
    socket.once('open', () => {
      opened = true;
      resolve();
    });
    socket.on('error', (error) => { if (!opened) reject(error); });
    socket.once('close', () => {
      if (opened) handlers.onClose();
      else reject(new Error('Loopback WebSocket closed before opening'));
    });
  });

  return {
    send: (message) => new Promise((resolve, reject) => {
      if (socket.readyState !== WebSocket.OPEN) return reject(new Error('Loopback WebSocket is not open'));
      socket.send(message, (error) => { if (error) reject(error); else resolve(); });
    }),
    close: () => socket.close(),
  };
}

export async function watchDirectory(directory: string, onChange: () => void): Promise<() => Promise<void>> {
  const root = await realpath(directory);
  if (!(await stat(root)).isDirectory()) throw new Error('Expected a directory to watch');
  const debounceMs = 300;
  let pending: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  const watcher = watch(root, { recursive: true, persistent: false }, (_event, filename) => {
    if (disposed || !isRelevantChange(filename)) return;
    clearTimeout(pending);
    pending = setTimeout(onChange, debounceMs);
    pending.unref();
  });
  const closed = new Promise<void>(resolve => { watcher.once('close', resolve); });
  const dispose = () => {
    if (!disposed) {
      disposed = true;
      clearTimeout(pending);
      watcher.close();
    }
    return closed;
  };
  watcher.on('error', () => { void dispose(); });
  return dispose;
}

function isRelevantChange(filename: string | null): boolean {
  if (!filename) return true;
  const segments = filename.split(sep);
  const git = segments.findIndex((part) => part.toLowerCase() === '.git');
  return git === -1 || (git === segments.length - 2 && (segments[git + 1] === 'HEAD' || segments[git + 1] === 'index'));
}

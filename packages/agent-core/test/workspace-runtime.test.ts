import { once } from 'node:events';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { WebSocketServer } from 'ws';
import { HostAgentRuntime, type AgentRuntime, type AgentRuntimeLoopbackWebSocket } from '../src/index.js';

const tempPaths: string[] = [];

afterEach(async () => {
  await Promise.all(tempPaths.splice(0).map(path => rm(path, { force: true, recursive: true })));
});

describe('host workspace I/O', { timeout: 15_000 }, () => {
  it('receives the first loopback WebSocket message, exchanges text and reports close', async () => {
    const runtime = createRuntime(process.cwd());
    const server = new WebSocketServer({ host: '127.0.0.1', port: 0 });
    const requestUrl = vi.fn();
    server.on('connection', (socket, request) => {
      requestUrl(request.url);
      socket.send('ready');
      socket.on('message', data => socket.send(`echo:${data.toString()}`));
    });
    let socket: AgentRuntimeLoopbackWebSocket | undefined;
    try {
      await once(server, 'listening');
      const address = server.address();
      if (!address || typeof address === 'string') throw new Error('Expected a TCP server address');
      const onMessage = vi.fn();
      const onClose = vi.fn();
      socket = await runtime.connectLoopbackWebSocket!(`ws://127.0.0.1:${address.port}/browser?view=1`, { onMessage, onClose });
      await socket.send('hello 🌍');
      await vi.waitFor(() => expect(onMessage.mock.calls).toEqual([['ready'], ['echo:hello 🌍']]), { timeout: 8_000 });
      expect(requestUrl).toHaveBeenCalledExactlyOnceWith('/browser?view=1');
      socket.close();
      await vi.waitFor(() => expect(onClose).toHaveBeenCalledOnce(), { timeout: 8_000 });
      await expect(socket.send('after close')).rejects.toThrow('Loopback WebSocket is not open');
    } finally {
      socket?.close();
      for (const peer of server.clients) peer.terminate();
      await new Promise<void>(resolve => server.close(() => resolve()));
    }
  });

  it('refuses non-loopback WebSocket URLs before opening a connection', async () => {
    const runtime = createRuntime(process.cwd());
    const handlers = { onMessage: vi.fn(), onClose: vi.fn() };
    for (const url of ['ws://192.0.2.1:5000/browser', 'ws://localhost:5000/browser', 'ws://127.0.0.1@192.0.2.1/browser']) {
      await expect(runtime.connectLoopbackWebSocket!(url, handlers)).rejects.toThrow('Expected a loopback WebSocket URL');
    }
    expect(handlers.onMessage).not.toHaveBeenCalled();
    expect(handlers.onClose).not.toHaveBeenCalled();
  });

  it('does not follow a loopback WebSocket redirect', async () => {
    const runtime = createRuntime(process.cwd());
    const requestUrl = vi.fn();
    const server = createServer();
    server.on('upgrade', (request, socket) => {
      requestUrl(request.url);
      socket.end('HTTP/1.1 302 Found\r\nLocation: /redirected\r\nConnection: close\r\nContent-Length: 0\r\n\r\n');
    });
    try {
      server.listen(0, '127.0.0.1');
      await once(server, 'listening');
      const address = server.address();
      if (!address || typeof address === 'string') throw new Error('Expected a TCP server address');
      const onClose = vi.fn();
      await expect(runtime.connectLoopbackWebSocket!(`ws://127.0.0.1:${address.port}/browser`, { onMessage: vi.fn(), onClose }))
        .rejects.toThrow('Unexpected server response: 302');
      expect(requestUrl).toHaveBeenCalledExactlyOnceWith('/browser');
      expect(onClose).not.toHaveBeenCalled();
    } finally {
      await new Promise<void>(resolve => server.close(() => resolve()));
    }
  });

  it('reports nested writes and Git HEAD and index changes, but stays quiet for other Git files and after disposal', async () => {
    const cwd = await createWorkspace();
    const runtime = createRuntime(cwd);
    const git = join(cwd, '.git');
    const folder = join(cwd, 'subfolder');
    await mkdir(join(git, 'objects'), { recursive: true });
    await mkdir(folder);
    await writeFile(join(git, 'HEAD'), 'ref: refs/heads/main');
    await writeFile(join(git, 'index'), 'initial');
    const onChange = vi.fn();
    const dispose = await runtime.watch!('.', onChange);
    const waitForChange = async (change: string) => {
      await vi.waitFor(() => expect(onChange, change).toHaveBeenCalled(), { timeout: 5_000 });
      onChange.mockClear();
    };
    try {
      // The native watcher can replay setup events on startup. Let that batch drain before writing the test file.
      await delay(1_000);
      onChange.mockClear();

      const file = join(folder, 'tracked.txt');
      await writeFile(file, 'nested write');
      await waitForChange('Nested file write');

      await writeFile(join(git, 'objects', 'ignored'), 'ignored');
      await delay(1_000);
      expect(onChange).not.toHaveBeenCalled();

      await writeFile(join(git, 'HEAD'), 'ref: refs/heads/new-branch');
      await waitForChange('Git HEAD write');
      await writeFile(join(git, 'index'), 'updated');
      await waitForChange('Git index write');

      dispose();
      await writeFile(file, 'after disposal');
      await delay(1_000);
      expect(onChange).not.toHaveBeenCalled();
    } finally {
      dispose();
    }
  }, 30_000);
});

function createRuntime(cwd: string): AgentRuntime {
  return new HostAgentRuntime(cwd, { agentStorageRoot: cwd, sessionStorageRoot: cwd });
}

async function createWorkspace(): Promise<string> {
  const path = await mkdtemp(join(tmpdir(), 'felan-workspace-runtime-'));
  tempPaths.push(path);
  return path;
}

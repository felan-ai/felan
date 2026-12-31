import type { AgentRuntime, AgentRuntimeLoopbackWebSocket, AgentRuntimeLoopbackWebSocketHandlers } from '@felan-ai/agent-core';
import { WORKSPACE_LIMITS, type WorkspaceBrowserEvent } from '@felan-ai/session-protocol';
import { afterEach, expect, it, vi } from 'vitest';
import { reportWorkspaceBrowserPort } from '../src/daemon/provider.js';
import type { WorkspaceEventSink } from '../src/workspace/browser.js';
import { WorkspaceService } from '../src/workspace/index.js';

const cleanups: (() => void)[] = [];
afterEach(() => { for (const close of cleanups.splice(0)) close(); });

const session = 'session';
const id = 'view';
const port = 9222;
const frame = (number: number) => JSON.stringify({ type: 'frame', data: `${number}` });

function streamServer() {
  const connections: AgentRuntimeLoopbackWebSocketHandlers[] = [];
  const send = vi.fn(async (_: string) => {});
  const close = vi.fn();
  const connect = vi.fn(async (_url: string, handlers: AgentRuntimeLoopbackWebSocketHandlers) => {
    connections.push(handlers);
    return { send, close };
  });
  const runtime = { kind: 'daytona', connectLoopbackWebSocket: connect } as AgentRuntime;
  return { runtime, connect, send, close, connections };
}

function workspace(runtime: AgentRuntime) {
  const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: '/' }) });
  cleanups.push(() => service.close());
  return service;
}

function viewer(service: WorkspaceService, consume?: (data: WorkspaceBrowserEvent) => Promise<void>) {
  const events: WorkspaceBrowserEvent[] = [];
  const sink: WorkspaceEventSink = (event, kind) => {
    if (event.event !== 'browser.event') return;
    events.push(event.data);
    if (kind === 'browser-frame') return consume?.(event.data);
  };
  const subscription = service.subscribe(session, sink);
  return { subscription, events };
}

it('waits for the session report and relays browser messages and control input through the runtime', async () => {
  const server = streamServer();
  const service = workspace(server.runtime);
  const { subscription, events } = viewer(service);
  const other = viewer(service);
  await expect(subscription.call('browser.status', {}, 'view')).resolves.toBe('waiting');
  await expect(subscription.call('browser.attach', { id }, 'view')).resolves.toBeNull();
  expect(events).toEqual([{ id, type: 'local-mode', supported: true }, { id, type: 'message', data: '{"type":"waiting"}' }]);
  expect(server.connect).not.toHaveBeenCalled();

  reportWorkspaceBrowserPort(server.runtime, 'other-session', port + 1);
  expect(server.connect).not.toHaveBeenCalled();
  reportWorkspaceBrowserPort(server.runtime, session, port);
  await expect(subscription.call('browser.status', {}, 'view')).resolves.toBe('reported');
  expect(server.connect).toHaveBeenCalledExactlyOnceWith('ws://127.0.0.1:9222/?pacing=push&maxFps=12', expect.any(Object));

  const peer = server.connections[0]!;
  const messages = ['{"type":"status","connected":true}', '{"type":"tabs","tabs":[]}', '{"type":"url","url":"https://example.test/"}', frame(1)];
  for (const data of [...messages, 'invalid', '{"type":"unexpected"}']) peer.onMessage(data);
  expect(events.slice(-5)).toEqual([{ id, type: 'open' }, ...messages.map(data => ({ id, type: 'message', data }))]);
  expect(other.events).toEqual([]);

  for (const type of ['input_mouse', 'input_keyboard', 'input_touch']) {
    const data = JSON.stringify({ type });
    await expect(subscription.call('browser.send', { id, data }, 'control')).resolves.toBeNull();
    expect(server.send).toHaveBeenLastCalledWith(data);
  }
  const data = '{"type":"input_keyboard"}';
  await expect(subscription.call('browser.send', { id, data }, 'view')).rejects.toMatchObject({ code: 'forbidden' });
  await expect(other.subscription.call('browser.send', { id, data }, 'control')).rejects.toMatchObject({ code: 'not_found' });
  await expect(subscription.call('browser.send', { id, data: '{"type":"navigate"}' }, 'control')).rejects.toMatchObject({ code: 'invalid_request' });
  expect(server.send).toHaveBeenCalledTimes(3);

  reportWorkspaceBrowserPort(server.runtime, session);
  await expect(subscription.call('browser.status', {}, 'view')).resolves.toBe('waiting');
  expect(server.close).toHaveBeenCalledOnce();
  expect(events.at(-1)).toEqual({ id, type: 'message', data: '{"type":"waiting"}' });
});

it('enforces the input limit in UTF-8 bytes before sending to the server', async () => {
  const server = streamServer();
  const { subscription } = viewer(workspace(server.runtime));
  reportWorkspaceBrowserPort(server.runtime, session, port);
  await subscription.call('browser.attach', { id }, 'control');
  const input = JSON.stringify({ type: 'input_keyboard', text: '' });
  const available = WORKSPACE_LIMITS.browserInputBytes - Buffer.byteLength(input);
  const boundary = input.slice(0, -2) + 'é'.repeat(Math.floor(available / 2)) + ' '.repeat(available % 2) + '"}';
  const oversized = boundary + ' ';
  expect(Buffer.byteLength(boundary)).toBe(65_536);
  expect(Buffer.byteLength(oversized)).toBe(65_537);
  await expect(subscription.call('browser.send', { id, data: boundary }, 'control')).resolves.toBeNull();
  await expect(subscription.call('browser.send', { id, data: oversized }, 'control')).rejects.toMatchObject({ code: 'invalid_request' });
  expect(server.send).toHaveBeenCalledExactlyOnceWith(boundary);
});

it('keeps only the newest frame for a slow viewer without delaying other viewers or status', async () => {
  const server = streamServer();
  const service = workspace(server.runtime);
  const blocked = Promise.withResolvers<void>();
  const latest = Promise.withResolvers<void>();
  const slow = viewer(service, data => {
    if (data.type === 'message' && data.data === frame(100)) latest.resolve();
    return blocked.promise;
  });
  const fast = viewer(service);
  reportWorkspaceBrowserPort(server.runtime, session, port);
  await slow.subscription.call('browser.attach', { id }, 'view');
  await fast.subscription.call('browser.attach', { id }, 'view');
  const [first, second] = server.connections;
  const message = (data: string) => ({ id, type: 'message', data });

  first!.onMessage(frame(1));
  for (let index = 2; index <= 100; index++) first!.onMessage(frame(index));
  second!.onMessage(frame(100));
  first!.onMessage('{"type":"status","connected":true}');
  expect(slow.events.slice(-2)).toEqual([message(frame(1)), message('{"type":"status","connected":true}')]);
  expect(fast.events.at(-1)).toEqual(message(frame(100)));

  blocked.resolve();
  await latest.promise;
  expect(slow.events.filter(event => event.type === 'message' && event.data.includes('"type":"frame"'))).toEqual([
    message(frame(1)), message(frame(100)),
  ]);
});

it('reports unsupported without a loopback capability even if a port was reported', async () => {
  const runtime = { kind: 'daytona' } as AgentRuntime;
  const { subscription, events } = viewer(workspace(runtime));
  reportWorkspaceBrowserPort(runtime, session, port);
  await expect(subscription.call('browser.status', {}, 'view')).resolves.toBe('unsupported');
  await expect(subscription.call('browser.attach', { id }, 'view')).resolves.toBeNull();
  expect(events).toEqual([{ id, type: 'local-mode', supported: false }]);
});

it('closes a pending connection when its channel leaves and ignores subsequent reports', async () => {
  const connecting = Promise.withResolvers<AgentRuntimeLoopbackWebSocket>();
  const connect = vi.fn((_url: string, _handlers: AgentRuntimeLoopbackWebSocketHandlers) => connecting.promise);
  const runtime = { kind: 'daytona', connectLoopbackWebSocket: connect } as AgentRuntime;
  const { subscription, events } = viewer(workspace(runtime));
  reportWorkspaceBrowserPort(runtime, session, port);
  await subscription.call('browser.attach', { id }, 'view');
  subscription.close();
  const close = vi.fn();
  connecting.resolve({ send: vi.fn(), close });
  await connecting.promise;
  expect(close).toHaveBeenCalledOnce();
  reportWorkspaceBrowserPort(runtime, session, port + 1);
  expect(connect).toHaveBeenCalledOnce();
  expect(events.map(event => event.type)).toEqual(['local-mode', 'message']);
});

it('delivers early stream messages in order and stops forwarding when the viewer detaches', async () => {
  const server = streamServer();
  server.connect.mockImplementationOnce(async (_url, peer) => {
    server.connections.push(peer);
    peer.onMessage(frame(1));
    return { send: server.send, close: server.close };
  });
  const { subscription, events } = viewer(workspace(server.runtime));
  reportWorkspaceBrowserPort(server.runtime, session, port);
  await subscription.call('browser.attach', { id }, 'view');
  expect(events.slice(-2)).toEqual([{ id, type: 'open' }, { id, type: 'message', data: frame(1) }]);
  await subscription.call('browser.detach', { id }, 'view');
  server.connections[0]!.onMessage(frame(2));
  expect(server.close).toHaveBeenCalledOnce();
  expect(events.at(-1)).toEqual({ id, type: 'message', data: frame(1) });
});

it('rebinds the view to the new session runtime and closes it when the session closes', async () => {
  const first = streamServer();
  const second = streamServer();
  const service = workspace(first.runtime);
  const { subscription, events } = viewer(service);
  reportWorkspaceBrowserPort(first.runtime, session, port);
  await subscription.call('browser.attach', { id }, 'view');
  service.rebind(session, second.runtime);
  expect(first.close).toHaveBeenCalledOnce();
  expect(second.connect).not.toHaveBeenCalled();
  reportWorkspaceBrowserPort(second.runtime, session, port);
  await Promise.resolve();
  expect(second.connect).toHaveBeenCalledOnce();
  expect(events.at(-1)).toEqual({ id, type: 'open' });
  await service.sessionClosed(session);
  expect(second.close).toHaveBeenCalledOnce();
  expect(events.at(-1)).toEqual({ id, type: 'close' });
});

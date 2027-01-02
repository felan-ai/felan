import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { WORKSPACE_REPOSITORIES_FEATURE, type WorkspaceRequest } from '@felan-ai/session-protocol';
import { WorkspaceClient, type SessionClock, type WorkspaceTransport, type WorkspaceTransportHandlers } from '../src/index.js';

const clock: SessionClock = { now: () => Date.now(), setTimeout(callback, ms) {
  const timer = setTimeout(callback, ms);
  return () => clearTimeout(timer);
} };

function make(features?: string[]) {
  let handlers: WorkspaceTransportHandlers | undefined;
  const transport: WorkspaceTransport = {
    features,
    connect(value, signal) { handlers = value; signal.addEventListener('abort', () => { handlers = undefined; }, { once: true }); },
    send: vi.fn((_request: WorkspaceRequest, _signal: AbortSignal) => {}),
  };
  const client = new WorkspaceClient(transport, { clock, requestTimeoutMs: 200 });
  client.connect();
  handlers!.state('ready');
  const send = vi.mocked(transport.send);
  return { client, handlers: handlers!, send };
}

beforeEach(() => vi.useFakeTimers({ now: 0 }));
afterEach(() => vi.useRealTimers());

it('bounds request time and ignores replies with the wrong method or after expiry', async () => {
  const { client, handlers, send } = make();
  const pending = client.call('files.find', { query: 'index' });
  const rejected = expect(pending).rejects.toMatchObject({ code: 'timeout', retryable: true });
  const [[request, signal]] = send.mock.calls as [[WorkspaceRequest, AbortSignal]];
  handlers.frame({ type: 'response', method: 'files.resolve', re: request.id, outcome: 'accepted', result: [] });
  await vi.advanceTimersByTimeAsync(199);
  expect(signal.aborted).toBe(false);
  await vi.advanceTimersByTimeAsync(1);
  await rejected;
  expect(signal.aborted).toBe(true);
  handlers.frame({ type: 'response', method: 'files.find', re: request.id, outcome: 'accepted', result: [] });
  expect(client.state).toBe('ready');
  expect(vi.getTimerCount()).toBe(0);
  client.close();
});

it('sends repository discovery and selectors only to a host that advertises support', async () => {
  const { client, handlers, send } = make([WORKSPACE_REPOSITORIES_FEATURE]);
  expect(client.features).toEqual([WORKSPACE_REPOSITORIES_FEATURE]);
  const repositories = client.call('git.repositories', {});
  expect(send.mock.calls[0]![0]).toMatchObject({ method: 'git.repositories', params: {} });
  const entries = [{ path: 'app', name: 'app' }];
  handlers.frame({ type: 'response', method: 'git.repositories', re: send.mock.calls[0]![0].id, outcome: 'accepted', result: entries });
  await expect(repositories).resolves.toEqual(entries);
  const status = client.call('git.status', { repository: 'app' });
  expect(send.mock.calls[1]![0]).toMatchObject({ method: 'git.status', params: { repository: 'app' } });
  handlers.frame({ type: 'response', method: 'git.status', re: send.mock.calls[1]![0].id, outcome: 'accepted',
    result: { available: true, repository: true, prefix: '', changes: [] } });
  await expect(status).resolves.toMatchObject({ repository: true, prefix: '' });
  client.close();

  const older = make();
  await expect(older.client.call('git.repositories', {})).rejects.toMatchObject({ code: 'unsupported_operation' });
  await expect(older.client.call('git.action', { repository: 'app', type: 'fetch' })).rejects.toMatchObject({ code: 'unsupported_operation' });
  expect(older.send).not.toHaveBeenCalled();
  const oldStatus = older.client.call('git.status', {});
  expect(older.send.mock.calls[0]![0]).toMatchObject({ method: 'git.status', params: {} });
  older.handlers.frame({ type: 'response', method: 'git.status', re: older.send.mock.calls[0]![0].id, outcome: 'accepted',
    result: { available: true, repository: false } });
  await expect(oldStatus).resolves.toEqual({ available: true, repository: false });
  older.client.close();
});

it('preserves a method refusal and rejects invalid input without calling the transport', async () => {
  const { client, handlers, send } = make();
  await expect(client.call('files.read', { path: '../outside' })).rejects.toMatchObject({ code: 'invalid_request', retryable: false });
  expect(send).not.toHaveBeenCalled();
  const pending = client.call('git.action', { type: 'fetch' });
  handlers.frame({ type: 'response', method: 'git.action', re: send.mock.calls[0]![0].id, outcome: 'rejected',
    error: { code: 'forbidden', message: 'Git writes are disabled.', retryable: false },
  });
  await expect(pending).rejects.toMatchObject({ code: 'forbidden', message: 'Git writes are disabled.', retryable: false });
  client.close();
});

it('opts in to inline terminal output and dispatches it before resolving the matching write', async () => {
  const { client, handlers, send } = make();
  const calls: string[] = [];
  const output = { id: 'terminal', data: 'a', offset: 2 };
  const attachment = vi.fn(() => { calls.push('attachment'); });
  const listener = vi.fn(() => { calls.push('event'); });
  client.attachTerminal(output.id, attachment, { offset: output.offset });
  client.on('terminal.data', listener);
  const read = send.mock.calls[0]![0];
  expect(read).toMatchObject({ method: 'terminal.read', params: { id: output.id } });
  const pending = client.call('terminal.write', { id: output.id, data: 'a' }).then(result => { calls.push('reply'); return result; });
  const write = send.mock.calls[1]![0];
  expect(write).toEqual({ type: 'request', id: write.id, method: 'terminal.write', params: { id: output.id, data: 'a', inlineOutput: true } });

  const reply = { type: 'response', re: write.id, method: 'terminal.write', outcome: 'accepted', result: null, output } as const;
  handlers.frame({ ...reply, re: read.id });
  expect(calls).toEqual([]);
  handlers.frame({ type: 'response', re: read.id, method: 'terminal.read', outcome: 'accepted', result: null });
  handlers.frame(reply);
  handlers.frame(reply);
  expect(attachment).toHaveBeenCalledExactlyOnceWith(output);
  expect(listener).toHaveBeenCalledExactlyOnceWith(output);
  expect(calls).toEqual(['attachment', 'event']);
  await expect(pending).resolves.toBeNull();
  expect(calls).toEqual(['attachment', 'event', 'reply']);
  client.close();
});

it('still receives separate terminal events when a host returns a plain write reply', async () => {
  const { client, handlers, send } = make();
  const output = { id: 'terminal', data: 'a', offset: 0 };
  const listener = vi.fn();
  client.on('terminal.data', listener);
  const pending = client.call('terminal.write', { id: output.id, data: 'a' });
  handlers.frame({ type: 'response', re: send.mock.calls[0]![0].id, method: 'terminal.write', outcome: 'accepted', result: null });
  await expect(pending).resolves.toBeNull();
  expect(listener).not.toHaveBeenCalled();
  handlers.frame({ type: 'event', event: 'terminal.data', data: output });
  expect(listener).toHaveBeenCalledExactlyOnceWith(output);
  client.close();
});

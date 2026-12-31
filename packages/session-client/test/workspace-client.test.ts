import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { WorkspaceRequest } from '@felan-ai/session-protocol';
import { WorkspaceClient, type SessionClock, type WorkspaceTransport, type WorkspaceTransportHandlers } from '../src/index.js';

const clock: SessionClock = { now: () => Date.now(), setTimeout(callback, ms) {
  const timer = setTimeout(callback, ms);
  return () => clearTimeout(timer);
} };

function make() {
  let handlers: WorkspaceTransportHandlers | undefined;
  const transport: WorkspaceTransport = {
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

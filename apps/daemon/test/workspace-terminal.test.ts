import type { AgentRuntime, AgentRuntimeInteractiveTerminal, AgentRuntimeInteractiveTerminalOptions } from '@felan-ai/agent-core';
import { WORKSPACE_LIMITS, type WorkspaceEvent } from '@felan-ai/session-protocol';
import { afterEach, expect, it, vi } from 'vitest';
import { createRegistryWorkspace } from '../src/workspace/registry.js';
import { WorkspaceService } from '../src/workspace/index.js';
import { fixtures, realFixture, requestId } from './fixtures/registry.js';

const size = { cols: 80, rows: 24 };
const cwd = '/workspace';
const cleanups: (() => void | Promise<void>)[] = [];
afterEach(async () => {
  vi.useRealTimers();
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
  for (const cleanup of fixtures.splice(0)) await cleanup();
});

function fakeTerminal() {
  let pending = Buffer.alloc(0);
  let offset = 0;
  let exitCode: number | undefined;
  let wake: (() => void) | undefined;
  const print = (value: string | Buffer) => { pending = Buffer.concat([pending, Buffer.from(value)]); wake?.(); };
  const read = vi.fn<AgentRuntimeInteractiveTerminal['read']>(async (afterOffset, options) => {
    if (!pending.length && afterOffset === offset && exitCode === undefined && !options?.signal?.aborted) {
      await new Promise<void>(resolve => {
        const finish = () => { options?.signal?.removeEventListener('abort', finish); wake = undefined; resolve(); };
        wake = finish;
        options?.signal?.addEventListener('abort', finish, { once: true });
      });
    }
    offset += pending.byteLength;
    const output = pending;
    pending = Buffer.alloc(0);
    return { output, nextOffset: offset, running: exitCode === undefined, exitCode };
  });
  const handle = {
    pid: undefined, read,
    write: vi.fn(async (value: Uint8Array) => print(Buffer.from(value))),
    resize: vi.fn(async (_cols: number, _rows: number) => {}),
    terminate: vi.fn(async () => { exitCode = 143; wake?.(); }),
    dispose: vi.fn(async () => {}),
  } satisfies AgentRuntimeInteractiveTerminal;
  return { handle, print, exit: (code: number) => { exitCode = code; wake?.(); }, drop: (bytes: number) => { pending = Buffer.alloc(0); offset += bytes; } };
}

function fixture(supported = true) {
  const terminals: ReturnType<typeof fakeTerminal>[] = [];
  const start = vi.fn(async (_options: AgentRuntimeInteractiveTerminalOptions): Promise<AgentRuntimeInteractiveTerminal> => {
    const terminal = fakeTerminal();
    terminals.push(terminal);
    return terminal.handle;
  });
  const runtime = { kind: 'docker', cwd, ...(supported ? { terminals: { startInteractive: start } } : {}) } as unknown as AgentRuntime;
  const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: cwd }) });
  cleanups.push(async () => { await Promise.all(['session', 'other'].map(session => service.sessionClosed(session))); service.close(); });
  const open = (session = 'session') => service.call(session, 'terminal.open', size, 'control');
  const snapshot = (id: string) => service.call('session', 'terminal.read', { id }, 'control');
  return { service, open, snapshot, start, terminals };
}

it('batches split UTF-8 output and lets a second viewer catch up by UTF-16 offset', async () => {
  vi.useFakeTimers();
  const { service, snapshot, terminals, start } = fixture();
  const first = vi.fn<(event: WorkspaceEvent) => void>();
  const viewer = service.subscribe('session', first);
  const { id } = await viewer.call('terminal.open', size, 'control');
  expect(start).toHaveBeenCalledExactlyOnceWith({ ...size, cwd });
  const terminal = terminals[0]!;
  const emoji = Buffer.from('😀');
  terminal.print(Buffer.concat([Buffer.from('a'), emoji.subarray(0, 2)]));
  await vi.advanceTimersByTimeAsync(0);
  expect(await snapshot(id)).toMatchObject({ output: 'a', offset: 0 });
  terminal.print(emoji.subarray(2));
  await vi.advanceTimersByTimeAsync(15);
  expect(first).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(first).toHaveBeenCalledExactlyOnceWith({ type: 'event', event: 'terminal.data', data: { id, data: 'a😀', offset: 0 } });

  viewer.close();
  expect(terminal.handle.terminate).not.toHaveBeenCalled();
  terminal.print('echo');
  await vi.advanceTimersByTimeAsync(0);
  const second = vi.fn<(event: WorkspaceEvent) => void>();
  const lateViewer = service.subscribe('session', second);
  await expect(lateViewer.call('terminal.list', {}, 'view')).rejects.toMatchObject({ code: 'forbidden' });
  await expect(lateViewer.call('terminal.read', { id }, 'view')).rejects.toMatchObject({ code: 'forbidden' });
  expect(await lateViewer.call('terminal.list', {}, 'control')).toEqual([{ id, session: 'session' }]);
  const late = await lateViewer.call('terminal.read', { id }, 'control');
  expect(late).toMatchObject({ output: 'a😀echo', offset: 0 });
  const rendered = late!.offset + late!.output.length;
  terminal.print(' again');
  await vi.advanceTimersByTimeAsync(16);
  const event = second.mock.lastCall?.[0];
  expect(event).toEqual({ type: 'event', event: 'terminal.data', data: { id, data: 'echo again', offset: 3 } });
  expect(event?.event === 'terminal.data' && event.data.data.slice(rendered - event.data.offset)).toBe(' again');
  expect(first).toHaveBeenCalledTimes(1);
});

it('flushes the first output after input before resuming batching', async () => {
  vi.useFakeTimers();
  const { service, open, terminals } = fixture();
  const listener = vi.fn<(event: WorkspaceEvent) => void>();
  const viewer = service.subscribe('session', listener);
  const { id } = await open();
  const terminal = terminals[0]!;
  terminal.print('pending');
  await vi.advanceTimersByTimeAsync(8);
  expect(listener).not.toHaveBeenCalled();

  await viewer.call('terminal.write', { id, data: 'x' }, 'control');
  await vi.advanceTimersByTimeAsync(0);
  expect(listener).toHaveBeenCalledExactlyOnceWith({ type: 'event', event: 'terminal.data', data: { id, data: 'pendingx', offset: 0 } });

  terminal.print('more');
  await vi.advanceTimersByTimeAsync(15);
  expect(listener).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(listener).toHaveBeenLastCalledWith({ type: 'event', event: 'terminal.data', data: { id, data: 'more', offset: 8 } });
});

it('refuses the 21st concurrent open per session and does not let other sessions control a terminal', async () => {
  const { service, terminals, open } = fixture();
  const attempts = await Promise.allSettled(Array.from({ length: WORKSPACE_LIMITS.terminalsPerSession + 1 }, () => open()));
  expect(attempts.at(-1)).toMatchObject({ status: 'rejected', reason: { code: 'request_capacity' } });
  const list = await service.call('session', 'terminal.list', {}, 'control');
  expect(list).toHaveLength(WORKSPACE_LIMITS.terminalsPerSession);
  const { id } = list[0]!;
  await open('other');
  await expect(service.call('other', 'terminal.read', { id }, 'control')).resolves.toBeNull();
  await service.call('other', 'terminal.close', { id }, 'control');
  expect(terminals[0]!.handle.terminate).not.toHaveBeenCalled();
  await expect(service.call('session', 'terminal.resize', { id, ...size }, 'view')).rejects.toMatchObject({ code: 'forbidden' });
  await service.call('session', 'terminal.resize', { id, cols: 100, rows: 50 }, 'control');
  expect(terminals[0]!.handle.resize).toHaveBeenCalledExactlyOnceWith(100, 50);
  await service.call('session', 'terminal.close', { id }, 'control');
  expect(terminals[0]!.handle.terminate).toHaveBeenCalledTimes(1);
  expect(terminals[0]!.handle.dispose).toHaveBeenCalledTimes(1);
  await expect(open()).resolves.toMatchObject({ session: 'session' });
});

it('caps scrollback by UTF-8 bytes without cutting a code point and sends output before the exit event', async () => {
  vi.useFakeTimers();
  const { service, snapshot, terminals, open } = fixture();
  const listener = vi.fn<(event: WorkspaceEvent) => void>();
  service.subscribe('session', listener);
  const { id } = await open();
  const terminal = terminals[0]!;
  const burst = '😀' + 'é'.repeat(WORKSPACE_LIMITS.scrollbackBytes / 2 - 1);
  terminal.print(burst);
  await vi.advanceTimersByTimeAsync(0);
  const scrollback = await snapshot(id);
  expect(scrollback).toMatchObject({ offset: 2 });
  expect(scrollback!.output).toBe(burst.slice(2));
  expect(Buffer.byteLength(scrollback!.output)).toBeLessThanOrEqual(WORKSPACE_LIMITS.scrollbackBytes);
  let received = '';
  for (const [event] of listener.mock.calls) if (event.event === 'terminal.data') {
    expect(Buffer.byteLength(event.data.data)).toBeLessThanOrEqual(WORKSPACE_LIMITS.scrollbackBytes);
    expect(event.data.offset).toBe(received.length);
    received += event.data.data;
  }
  expect(received === burst).toBe(true);
  terminal.print('!');
  terminal.exit(9);
  await vi.advanceTimersByTimeAsync(0);
  expect(listener.mock.calls.slice(-2)).toEqual([
    [{ type: 'event', event: 'terminal.data', data: { id, data: '!', offset: burst.length } }],
    [{ type: 'event', event: 'terminal.exit', data: { id, session: 'session', exitCode: 9 } }],
  ]);
  expect(await service.call('session', 'terminal.read', { id, inspectChild: true }, 'control')).toMatchObject({ exitCode: 9, hasChild: false });
  expect(terminal.handle.dispose).toHaveBeenCalledTimes(1);
  expect(terminal.handle.terminate).not.toHaveBeenCalled();
});

it('starts a new snapshot when a runtime drops unread output', async () => {
  vi.useFakeTimers();
  const { service, snapshot, terminals, open } = fixture();
  const listener = vi.fn<(event: WorkspaceEvent) => void>();
  service.subscribe('session', listener);
  const { id } = await open();
  const terminal = terminals[0]!;
  terminal.print('before');
  await vi.advanceTimersByTimeAsync(16);
  terminal.drop(512);
  terminal.print('after');
  await vi.advanceTimersByTimeAsync(16);
  expect(await snapshot(id)).toMatchObject({ output: 'after', offset: 7 });
  expect(listener).toHaveBeenLastCalledWith({ type: 'event', event: 'terminal.data', data: { id, data: 'after', offset: 7 } });
});

it('ends running shells and cancels an in-flight open on session close', async () => {
  const { service, terminals, open, start } = fixture();
  await open();
  await open('other');
  const late = fakeTerminal();
  const started = Promise.withResolvers<void>();
  const handle = Promise.withResolvers<AgentRuntimeInteractiveTerminal>();
  start.mockImplementationOnce(() => { started.resolve(); return handle.promise; });
  const opening = open();
  await started.promise;
  const closing = service.sessionClosed('session');
  handle.resolve(late.handle);
  await expect(opening).rejects.toMatchObject({ code: 'unavailable' });
  await closing;
  expect(terminals[0]!.handle.terminate).toHaveBeenCalledTimes(1);
  expect(terminals[0]!.handle.dispose).toHaveBeenCalledTimes(1);
  expect(late.handle.terminate).toHaveBeenCalledTimes(1);
  expect(late.handle.dispose).toHaveBeenCalledTimes(1);
  expect(terminals[1]!.handle.terminate).not.toHaveBeenCalled();
  expect(await service.call('session', 'terminal.list', {}, 'control')).toEqual([]);
});

it('reports unsupported on a runtime with no interactive terminal', async () => {
  const { service, open, snapshot, start } = fixture(false);
  await expect(open()).rejects.toMatchObject({ code: 'unsupported_operation' });
  await expect(service.call('session', 'terminal.list', {}, 'control')).rejects.toMatchObject({ code: 'unsupported_operation' });
  await expect(snapshot('terminal')).rejects.toMatchObject({ code: 'unsupported_operation' });
  expect(start).not.toHaveBeenCalled();
});

it.skipIf(process.platform === 'win32')('echoes and resizes a real PTY in a registered session, then closes it on deletion', async () => {
  const f = await realFixture();
  const session = f.root.sessionId;
  const { workspace, close } = createRegistryWorkspace(f.registry, undefined, new AbortController().signal);
  cleanups.push(close);
  const start = vi.spyOn(f.root.agentRuntime.terminals!, 'startInteractive');
  const { id } = await workspace.call(session, 'terminal.open', size, 'control');
  const handle = await start.mock.results[0]!.value;
  const terminate = vi.spyOn(handle, 'terminate');
  await workspace.call(session, 'terminal.resize', { id, cols: 101, rows: 37 }, 'control');
  const echoed = Promise.withResolvers<string>();
  let output = '';
  const viewer = workspace.subscribe(session, event => {
    if (event.event !== 'terminal.data') return;
    output += event.data.data;
    if (output.includes('terminal_echo_42')) echoed.resolve(output);
  });
  await viewer.call('terminal.write', { id, data: "stty size; printf 'terminal_echo_%s\\n' 42\r" }, 'control');
  expect(await echoed.promise).toMatch(/\b37 101\b/u);
  viewer.close();
  expect(await f.registry.evictIdle()).not.toContain(session);
  expect(terminate).not.toHaveBeenCalled();
  const deletion = requestId();
  f.store.admit({ v: 1, id: deletion, op: 'session.delete', session, params: {} }, 'client');
  await f.registry.deleteAdmitted(deletion, session);
  expect(terminate).toHaveBeenCalled();
  await expect(workspace.call(session, 'terminal.list', {}, 'control')).rejects.toMatchObject({ code: 'not_found' });
}, 30_000);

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

function fixture(supported = true, onTerminalActivity?: (session: string, runtime: AgentRuntime) => Promise<boolean>) {
  const terminals: ReturnType<typeof fakeTerminal>[] = [];
  const start = vi.fn(async (_options: AgentRuntimeInteractiveTerminalOptions): Promise<AgentRuntimeInteractiveTerminal> => {
    const terminal = fakeTerminal();
    terminals.push(terminal);
    return terminal.handle;
  });
  const runtime = { kind: 'docker', cwd, ...(supported ? { terminals: { startInteractive: start } } : {}) } as unknown as AgentRuntime;
  const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: cwd }), onTerminalActivity });
  cleanups.push(async () => { await Promise.all(['session', 'other'].map(session => service.sessionClosed(session))); service.close(); });
  const open = (session = 'session') => service.call(session, 'terminal.open', size, 'control');
  const snapshot = (id: string) => service.call('session', 'terminal.read', { id }, 'control');
  return { service, open, snapshot, start, terminals };
}

it.each(['repository', 'plain folder'] as const)('refreshes unwatched Git state after Enter in a %s', async mode => {
  const { registry, root, cwd } = await realFixture();
  const { sessionId: session, agentRuntime: runtime } = root;
  const git = async (...args: string[]) => {
    expect(await runtime.exec('git', args, { cwd, timeout: 10_000 })).toMatchObject({ code: 0 });
  };
  if (mode === 'repository') await git('init', '--quiet', '--initial-branch=main');
  await registry.sessionGit.refresh(session);
  const { snapshot } = await registry.attach(session, { principal: 'test', kind: 'tui' });
  expect(snapshot.git?.branch).toBe(mode === 'repository' ? 'main' : undefined);
  const changes = vi.fn();
  registry.subscribe(session, event => { if ('change' in event && event.change.type === 'git.updated') changes(event.change); });
  const refresh = vi.spyOn(registry, 'refreshTerminalGit');
  const watch = vi.spyOn(runtime, 'watch');
  const terminal = fakeTerminal();
  vi.spyOn(runtime.terminals!, 'startInteractive').mockResolvedValue(terminal.handle);
  const { workspace, close } = createRegistryWorkspace(registry, undefined, new AbortController().signal);
  cleanups.push(close);
  const notices = vi.fn();
  const viewer = workspace.subscribe(session, event => { if (event.event === 'watch.changed') notices(event); });
  const { id } = await viewer.call('terminal.open', size, 'control');
  terminal.handle.write.mockImplementation(async () => {
    if (mode === 'repository') await git('switch', '--quiet', '-c', 'other');
    terminal.print('prompt>');
  });
  vi.useFakeTimers();
  const input = mode === 'repository' ? 'git switch -c other\r' : 'printf done\r';
  await viewer.call('terminal.write', { id, data: input }, 'control');
  await vi.advanceTimersByTimeAsync(399);
  const read = await viewer.call('terminal.read', { id, inspectChild: true }, 'control');
  expect(read).toMatchObject({ output: 'prompt>' });
  expect(read).not.toHaveProperty('hasChild');
  expect(refresh).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(refresh).toHaveBeenCalledExactlyOnceWith(session, runtime);
  expect(await refresh.mock.results[0]!.value).toBe(mode === 'repository');
  if (mode === 'repository') {
    expect(changes.mock.calls).toEqual([[{ type: 'git.updated', git: { repository: true, branch: 'other', worktree: false } }]]);
    expect(notices).toHaveBeenCalledExactlyOnceWith({ type: 'event', event: 'watch.changed', data: {} });
  } else {
    expect(changes).not.toHaveBeenCalled();
    expect(notices).not.toHaveBeenCalled();
  }
  expect(watch).not.toHaveBeenCalled();
});

it('does not refresh on output or a write without Enter', async () => {
  vi.useFakeTimers();
  const activity = vi.fn(async () => true);
  const { service, terminals, open } = fixture(true, activity);
  const { id } = await open();
  terminals[0]!.print('hello\n');
  await service.call('session', 'terminal.write', { id, data: 'no enter' }, 'control');
  await vi.advanceTimersByTimeAsync(3_000);
  expect(activity).not.toHaveBeenCalled();
});

it('waits for output quiet on a non-host runtime after a newline write', async () => {
  vi.useFakeTimers();
  const activity = vi.fn(async () => true);
  const { service, terminals, open } = fixture(true, activity);
  const { id } = await open();
  const changes = vi.fn();
  const viewer = service.subscribe('session', event => { if (event.event === 'watch.changed') changes(); });
  await viewer.call('terminal.write', { id, data: 'build\n' }, 'control');
  for (let i = 0; i < 10; i++) {
    await vi.advanceTimersByTimeAsync(300);
    terminals[0]!.print('build output\n');
    await vi.advanceTimersByTimeAsync(0);
  }
  await vi.advanceTimersByTimeAsync(399);
  expect(activity).not.toHaveBeenCalled();
  expect(changes).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(activity).toHaveBeenCalledExactlyOnceWith('session', expect.objectContaining({ kind: 'docker' }));
  expect(changes).toHaveBeenCalledOnce();
  await vi.advanceTimersByTimeAsync(4_000);
  expect(activity).toHaveBeenCalledOnce();
});

it('coalesces five Enters across terminals and reads the final state on the trailing edge', async () => {
  vi.useFakeTimers();
  let state = 0;
  const reads = vi.fn(() => state);
  const { service, open } = fixture(true, async () => { reads(); return true; });
  const first = await open();
  const second = await open();
  const enter = async (id: string) => {
    state++;
    await service.call('session', 'terminal.write', { id, data: '\r' }, 'control');
  };
  await enter(first.id);
  await vi.advanceTimersByTimeAsync(500);
  expect(reads.mock.results.map(result => result.value)).toEqual([1]);
  for (const { id } of [second, first, second, first]) {
    await enter(id);
    await vi.advanceTimersByTimeAsync(100);
  }
  await vi.advanceTimersByTimeAsync(1_499);
  expect(reads.mock.results.map(result => result.value)).toEqual([1]);
  await vi.advanceTimersByTimeAsync(1);
  expect(reads.mock.results.map(result => result.value)).toEqual([1, 5]);
  await vi.advanceTimersByTimeAsync(2_000);
  expect(reads).toHaveBeenCalledTimes(2);
});

it('refreshes an armed terminal on natural exit without waiting for quiet', async () => {
  vi.useFakeTimers();
  const activity = vi.fn(async () => true);
  const { service, terminals, open } = fixture(true, activity);
  const { id } = await open();
  await service.call('session', 'terminal.write', { id, data: 'exit\r' }, 'control');
  terminals[0]!.exit(0);
  await vi.advanceTimersByTimeAsync(0);
  expect(activity).toHaveBeenCalledOnce();
  await vi.advanceTimersByTimeAsync(2_000);
  expect(activity).toHaveBeenCalledOnce();
});

it.each(['terminal', 'session', 'service'] as const)('clears quiet and trailing refreshes on %s close', async mode => {
  vi.useFakeTimers();
  const activity = vi.fn(async () => true);
  const { service, open } = fixture(true, activity);
  const first = await open();
  const second = mode === 'terminal' ? first : await open();
  const enter = (id: string) => service.call('session', 'terminal.write', { id, data: '\r' }, 'control');
  await enter(first.id);
  await vi.advanceTimersByTimeAsync(400);
  expect(activity).toHaveBeenCalledOnce();
  await enter(first.id);
  await vi.advanceTimersByTimeAsync(400);
  if (second !== first) await enter(second.id);
  if (mode === 'terminal') await service.call('session', 'terminal.close', { id: first.id }, 'control');
  else if (mode === 'session') await service.sessionClosed('session');
  else await service.close();
  expect(vi.getTimerCount()).toBe(0);
  await vi.advanceTimersByTimeAsync(4_000);
  expect(activity).toHaveBeenCalledOnce();
});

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

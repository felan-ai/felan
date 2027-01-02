import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import {
  encodeWorkspaceFrame, WORKSPACE_LIMITS, WORKSPACE_REALTIME_EVENTS, WorkspaceFrameDecoder,
  type WorkspaceAccess, type WorkspaceEvent, type WorkspaceFrame, type WorkspaceMessage, type WorkspaceRequest, type WorkspaceResult,
} from '@felan-ai/session-protocol';
import { RemoteRealtime, type BroadcastChannel, type RealtimeClientPort } from '../src/remote/realtime.js';
import type { WorkspaceLog } from '../src/daemon/operational-log.js';
import { WorkspaceViewerCounts } from '../src/daemon/workspace-viewers.js';
import type { WorkspaceSubscription } from '../src/workspace/index.js';
import { createRegistryWorkspace } from '../src/workspace/registry.js';
import { gate, serverFixture } from './fixtures/server.js';
import { offlineModel } from './fixtures/registry.js';

const WORKSPACE_HOST_MESSAGES_PER_SECOND = 100;
const WORKSPACE_STREAM_MESSAGES_PER_SECOND = 20;
const WORKSPACE_STREAM_MESSAGE_BURST = 8;
const WORKSPACE_BROWSER_FRAMES_PER_SECOND = 8;
const WORKSPACE_STREAMS_PER_SESSION = 8;
const WORKSPACE_STREAMS_PER_REQUESTER = 4;
const WORKSPACE_STREAMS_PER_HOST = 32;
const WORKSPACE_CLIENT_MESSAGES_PER_SECOND = 60;
const WORKSPACE_STREAM_BYTES_PER_SECOND = 8 * 1024 * 1024;
const WORKSPACE_VIEWER_IDLE_MS = 30_000;

const session = '019a0000-0000-7000-8000-000000000001';
const requester = '019a0000-0000-7000-8000-000000000002';
const terminal = 'term';
const request = { type: 'request', id: 'list', method: 'files.list', params: { path: '.' } } as const;
const readFile = { type: 'request', id: 'file', method: 'files.read', params: { path: 'file.txt' } } as const;
const gitRepositories = { type: 'request', id: 'repositories', method: 'git.repositories', params: {} } as const;
const gitStatus = { type: 'request', id: 'status', method: 'git.status', params: {} } as const;
const watchStart = { type: 'request', id: 'start', method: 'watch.start', params: {} } as const;
const watchStop = { type: 'request', id: 'stop', method: 'watch.stop', params: {} } as const;
const listTerminals = { type: 'request', id: 'terminals', method: 'terminal.list', params: {} } as const;
const readTerminal = { type: 'request', id: 'read', method: 'terminal.read', params: { id: terminal } } as const;
const terminalInfo = { id: terminal, session };
const terminalExit = { type: 'event', event: 'terminal.exit', data: { ...terminalInfo, exitCode: 0 } } as const;
const terminalEvent = (offset: number, data: string): WorkspaceEvent => ({ type: 'event', event: 'terminal.data', data: { id: terminal, offset, data } });
const picture = (index: number): WorkspaceEvent => ({ type: 'event', event: 'browser.event', data: { id: 'browser', type: 'message', data: JSON.stringify({ type: 'frame', data: index }) } });
const watchEvent = { type: 'event', event: 'watch.changed', data: {} } as const;

class Channel implements BroadcastChannel {
  state = 'closed';
  socket = { isConnected: () => this.state === 'joined' };
  status?: (status: string) => void;
  #broadcast?: (message: { payload?: unknown }) => void;
  #sync?: () => void;
  #viewer = false;
  #sequence = 1;
  readonly sent: { at: number; payload: WorkspaceMessage }[] = [];
  readonly frames: WorkspaceFrame[] = [];
  readonly decoder = new WorkspaceFrameDecoder();
  acknowledge = true;
  decode = true;
  track = vi.fn(async (_payload: { role: 'host'; reason?: 'replaced' }) => 'ok');
  unsubscribe = vi.fn(async () => { this.state = 'closed'; this.status?.('CLOSED'); return 'ok'; });

  on(type: 'broadcast' | 'presence', filter: { event: string }, callback: (message: { payload?: unknown }) => void): this {
    if (type === 'broadcast') { expect(filter.event).toBe(WORKSPACE_REALTIME_EVENTS.client); this.#broadcast = callback; }
    else { expect(filter.event).toBe('sync'); this.#sync = () => callback({}); }
    return this;
  }
  presenceState() { return this.#viewer ? { viewer: [{ presence_ref: 'viewer', role: 'viewer' }] } : {}; }
  subscribe(listener: (status: string) => void): this { this.status = listener; this.state = 'joined'; listener('SUBSCRIBED'); return this; }
  viewer(present: boolean, notify = true): void { this.#viewer = present; if (notify) this.#sync?.(); }
  receive(payload: WorkspaceMessage): void { this.#broadcast?.({ payload }); }
  request(frame: WorkspaceRequest): void {
    for (const payload of encodeWorkspaceFrame(frame, this.#sequence)) { this.#sequence++; this.receive(payload); }
  }
  async send(message: { type: 'broadcast'; event: string; payload: WorkspaceMessage }): Promise<string> {
    expect(message.event).toBe(WORKSPACE_REALTIME_EVENTS.host);
    this.sent.push({ at: Date.now(), payload: message.payload });
    if (this.decode) {
      const decoded = this.decoder.push(message.payload, Date.now());
      if (decoded.type === 'data') {
        if (decoded.frame) this.frames.push(decoded.frame);
        if (decoded.acknowledgementDue) this.ack();
      }
    }
    return 'ok';
  }
  ack(): void {
    const ack = this.decoder.takeAcknowledgement(Date.now());
    if (ack && this.acknowledge) this.receive(ack);
  }
}

const managers: RemoteRealtime[] = [];
beforeEach(() => { vi.useFakeTimers(); vi.setSystemTime(0); });
afterEach(async () => { for (const manager of managers.splice(0)) await manager.close(); vi.useRealTimers(); });

function setup(log?: WorkspaceLog, authorization?: Promise<void>) {
  const order: string[] = [];
  const channels = new Map<string, Channel>();
  const client: RealtimeClientPort = {
    realtime: { setAuth: async () => { order.push('auth'); } },
    channel(topic, config) {
      order.push(topic);
      expect(config).toEqual({ config: { private: true, broadcast: { self: false, ack: false }, presence: { enabled: true } } });
      const socket = new Channel(); channels.set(topic, socket); return socket;
    },
  };
  const manager = new RemoteRealtime(client, { authorize: async () => {
    if (authorization) await authorization;
    await client.realtime.setAuth('fake-host-token');
  } });
  managers.push(manager);
  const id = (index = 1) => `019a0000-0000-7000-8000-${index.toString(16).padStart(12, '0')}`;
  async function open({ access = 'view', channel = id(), target = session, requestedBy = requester }:
    { access?: WorkspaceAccess; channel?: string; target?: string; requestedBy?: string } = {}) {
    const call = vi.fn<WorkspaceSubscription['call']>().mockResolvedValue({ available: true, entries: [] });
    const close = vi.fn();
    let emit: ((event: WorkspaceEvent, kind?: 'browser-frame') => unknown) | undefined;
    const cancel = await manager.openWorkspace({ channel, session: target, requester: requestedBy, access, ...(log ? { log } : {}), subscribe: sink => { emit = sink; return { call, close }; } });
    return { call, cancel, close, emit: (event: WorkspaceEvent, kind?: 'browser-frame') => emit?.(event, kind), socket: () => channels.get(`workspace:${channel}`)! };
  }
  return { manager, channels, order, open, id };
}

it('does not join a workspace if Realtime closes during the first open', async () => {
  const f = setup();
  const opening = f.open();
  const closed = f.manager.close();
  await expect(opening).rejects.toMatchObject({ code: 'unavailable' });
  await closed;
  expect(f.channels.size).toBe(0);
});

it('keeps a session on the host while a remote workspace is joining or open', async () => {
  vi.useRealTimers();
  const workspaceViewers = new WorkspaceViewerCounts();
  const changed = vi.fn();
  const unsubscribe = workspaceViewers.service.subscribe(changed);
  const f = await serverFixture({ workspaceViewers });
  const ws = createRegistryWorkspace(f.registry, undefined, new AbortController().signal);
  const ready = gate(); const remote = setup(undefined, ready.promise);
  const draft = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, clientRoot: true, model: offlineModel });
  const target = draft.sessionId;
  const channel = remote.id();
  try {
    await remote.manager.openWorkspace({ channel, session: target, requester, access: 'view', subscribe: sink => ws.workspace.subscribe(target, sink) });
    expect(workspaceViewers.service.count(target)).toBe(1);
    expect(await f.registry.evictIdle()).not.toContain(target);
    expect(f.registry.binding(target)).toBe(draft);
    ready.resolve();
    const socket = await vi.waitFor(() => {
      const joined = remote.channels.get(`workspace:${channel}`);
      expect(joined?.state).toBe('joined');
      return joined!;
    });
    socket.viewer(true);
    expect(await f.registry.evictIdle()).not.toContain(target);
    expect(f.registry.binding(target)).toBe(draft);
    socket.request(request);
    await vi.waitFor(() => expect(socket.frames).toContainEqual(expect.objectContaining({ type: 'response', outcome: 'accepted', re: request.id })));
    await remote.manager.closeWorkspaceStreams(target);
    expect(workspaceViewers.service.count(target)).toBe(0);
    expect(changed.mock.calls).toEqual([[target, 1], [target, 0]]);
    expect(await f.registry.evictIdle()).toContain(target);
    expect(f.store.sessionMetadata(target).deletedAt).toBeDefined();
  } finally {
    ready.resolve();
    await remote.manager.close();
    unsubscribe();
    ws.close();
    await f.dispose();
  }
});

it('logs remote stream activity and unexpected calls without request or error details', async () => {
  const log = { workspaceOpening: vi.fn(), workspaceClosed: vi.fn(), workspaceFailure: vi.fn() };
  const f = setup(log); const stream = await f.open();
  stream.call.mockRejectedValueOnce(new Error('private data from /checkout/file.txt'));
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true); socket.request(request);
  await vi.advanceTimersByTimeAsync(100);
  expect(socket.frames).toContainEqual(expect.objectContaining({ outcome: 'rejected', error: expect.objectContaining({ code: 'unavailable' }) }));
  socket.status?.('CHANNEL_ERROR');
  await vi.advanceTimersByTimeAsync(0);
  expect(log.workspaceOpening).toHaveBeenCalledExactlyOnceWith(session, 'view', 'remote');
  expect(log.workspaceFailure).toHaveBeenCalledExactlyOnceWith('files.list', 'unavailable');
  expect(log.workspaceClosed).toHaveBeenCalledExactlyOnceWith(session, 'remote', 'channel_lost');
});

function diffResponse(): WorkspaceResult<'git.diff'> {
  const result = { original: { kind: 'text', content: '', language: 'plaintext' }, modified: { kind: 'text', content: '', language: 'plaintext' } } as const;
  const bytes = WORKSPACE_LIMITS.gitOutputBytes - Buffer.byteLength(JSON.stringify(result));
  const escaped = Math.floor(bytes / 12);
  const leftover = bytes - escaped * 12;
  return { original: { ...result.original, content: '\u0001'.repeat(escaped) }, modified: { ...result.modified, content: '\u0002'.repeat(escaped) + 'x'.repeat(leftover) } };
}
const diff = { type: 'request', id: 'diff', method: 'git.diff', params: { path: 'file.txt', staged: false } } as const;

it.each([true, false])('runs two workspace reads while watch startup is pending, with watch first: %s', async watchFirst => {
  const f = setup(); const stream = await f.open();
  const watch = gate(); const list = gate(); const read = gate(); const status = gate(); const showDiff = gate();
  const text = { kind: 'text', content: 'hello', language: 'plaintext' } as const;
  const changes = { available: true, repository: false } as const;
  const files: WorkspaceResult<'files.list'> = { available: true, entries: [] };
  const compared = { original: { kind: 'missing' }, modified: text } as const;
  stream.call.mockImplementation(async method => {
    switch (method) {
      case 'watch.start': await watch.promise; return null;
      case 'files.list': await list.promise; return files;
      case 'files.read': await read.promise; return text;
      case 'git.status': await status.promise; return changes;
      case 'git.diff': await showDiff.promise; return compared;
      default: throw new Error(`Unexpected workspace call: ${method}`);
    }
  });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  const initial = watchFirst ? [watchStart, request, readFile] : [request, readFile, watchStart];
  for (const frame of [...initial, gitStatus, diff]) socket.request(frame);
  const methods = () => stream.call.mock.calls.map(([method]) => method);
  const overlap = initial.map(({ method }) => method);
  try {
    expect(methods()).toEqual(overlap);
    read.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(methods()).toEqual([...overlap, gitStatus.method]);
    status.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(methods()).toEqual([...overlap, gitStatus.method, diff.method]);
    showDiff.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(socket.frames).toEqual([
      { type: 'response', re: readFile.id, method: readFile.method, outcome: 'accepted', result: text },
      { type: 'response', re: gitStatus.id, method: gitStatus.method, outcome: 'accepted', result: changes },
      { type: 'response', re: diff.id, method: diff.method, outcome: 'accepted', result: compared },
    ]);
    list.resolve(); watch.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(socket.frames.slice(3)).toEqual([
      { type: 'response', re: request.id, method: request.method, outcome: 'accepted', result: files },
      { type: 'response', re: watchStart.id, method: watchStart.method, outcome: 'accepted', result: null },
    ]);
  } finally { watch.resolve(); list.resolve(); read.resolve(); status.resolve(); showDiff.resolve(); }
});

it('lists Git repositories while another workspace read is pending', async () => {
  const f = setup(); const stream = await f.open();
  const list = gate();
  const repositories = [{ path: 'example repo', name: 'example repo' }];
  stream.call.mockImplementationOnce(async () => { await list.promise; return { available: true, entries: [] }; })
    .mockResolvedValueOnce(repositories);
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  try {
    socket.request(request);
    socket.request(gitRepositories);
    expect(stream.call.mock.calls.map(([method]) => method)).toEqual([request.method, gitRepositories.method]);
    await vi.advanceTimersByTimeAsync(0);
    expect(socket.frames).toEqual([{ type: 'response', re: gitRepositories.id, method: gitRepositories.method, outcome: 'accepted', result: repositories }]);
  } finally { list.resolve(); }
});

it('allows terminal writes past repository discovery but not other pending reads', async () => {
  const f = setup(); const stream = await f.open({ access: 'control' });
  const list = gate(); const discover = gate();
  const write = { type: 'request', id: 'write', method: 'terminal.write', params: { id: terminal, data: 'a' } } as const;
  const action = { type: 'request', id: 'stage', method: 'git.action', params: { type: 'stage', paths: ['file.txt'] } } as const;
  const requests = [request, gitRepositories, write, action];
  const methods = requests.map(({ method }) => method);
  const dispatched = () => stream.call.mock.calls.map(([method]) => method);
  stream.call.mockImplementation(async method => {
    switch (method) {
      case 'files.list': await list.promise; return { available: true, entries: [] };
      case 'git.repositories': await discover.promise; return [];
      case 'terminal.write': case 'git.action': return null;
      default: throw new Error(`Unexpected workspace call: ${method}`);
    }
  });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  try {
    for (const frame of requests) socket.request(frame);
    expect(dispatched()).toEqual(methods.slice(0, 2));
    list.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(dispatched()).toEqual(methods.slice(0, 3));
    expect(socket.frames.map(frame => frame.type === 'response' && frame.re)).toEqual([request.id, write.id]);
    discover.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(dispatched()).toEqual(methods);
    expect(socket.frames.map(frame => frame.type === 'response' && frame.re)).toEqual([request.id, write.id, gitRepositories.id, action.id]);
  } finally { list.resolve(); discover.resolve(); }
});

it('keeps an inline terminal echo when a repository reply is queued first', async () => {
  const f = setup(); const stream = await f.open({ access: 'control' });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  const release = gate(); const send = socket.send.bind(socket);
  vi.spyOn(socket, 'send').mockImplementationOnce(async message => { await release.promise; return send(message); });
  const echo = { id: terminal, offset: 0, data: 'a' };
  const write = keyFrame(1, echo.data);
  stream.call.mockResolvedValueOnce([]).mockImplementationOnce(async () => {
    stream.emit(terminalEvent(echo.offset, echo.data));
    return null;
  });
  try {
    stream.emit(watchEvent);
    socket.request(gitRepositories);
    socket.request(write);
    await vi.advanceTimersByTimeAsync(0);
    expect(stream.call.mock.calls.map(([method]) => method)).toEqual([gitRepositories.method, write.method]);
    release.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(socket.frames).toEqual([
      watchEvent,
      { type: 'response', re: gitRepositories.id, method: gitRepositories.method, outcome: 'accepted', result: [] },
      { type: 'response', re: write.id, method: write.method, outcome: 'accepted', result: null, output: echo },
    ]);
  } finally { release.resolve(); }
});

it('keeps watch stop, Git mutations and terminal writes in order across concurrent reads', async () => {
  const f = setup(); const stream = await f.open({ access: 'control' });
  const watch = gate(); const list = gate(); const stop = gate(); const mutate = gate(); const status = gate(); const write = gate();
  const action = { type: 'request', id: 'stage', method: 'git.action', params: { type: 'stage', paths: ['file.txt'] } } as const;
  const firstKey = keyFrame(1, 'a'); const secondKey = keyFrame(2, 'b');
  stream.call.mockImplementation(async (method, params) => {
    switch (method) {
      case 'watch.start': await watch.promise; return null;
      case 'files.list': await list.promise; return { available: true, entries: [] };
      case 'watch.stop': await stop.promise; return null;
      case 'git.action': await mutate.promise; return null;
      case 'git.status': await status.promise; return { available: true, repository: false };
      case 'terminal.write': {
        const { data } = params as WorkspaceRequest<'terminal.write'>['params'];
        if (data === 'a') await write.promise;
        stream.emit(terminalEvent(data === 'a' ? 0 : 1, data));
        return null;
      }
      default: throw new Error(`Unexpected workspace call: ${method}`);
    }
  });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  const frames = [watchStart, request, watchStop, action, gitStatus, firstKey, secondKey];
  for (const frame of frames) socket.request(frame);
  const methods = frames.map(({ method, params }) => [method, params, 'control']);
  try {
    expect(stream.call.mock.calls).toEqual(methods.slice(0, 2));
    watch.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(stream.call.mock.calls).toEqual(methods.slice(0, 2));
    for (const [index, pending] of [list, stop, mutate, status, write].entries()) {
      pending.resolve();
      await vi.advanceTimersByTimeAsync(0);
      expect(stream.call.mock.calls).toEqual(methods.slice(0, index + 3));
    }
    expect(socket.frames.map(frame => frame.type === 'response' ? frame.re : frame.type)).toEqual(frames.map(({ id }) => id));
    expect(deliveredTerminal(socket)).toEqual([{ at: 0, id: terminal, offset: 0, data: 'a' }, { at: 0, id: terminal, offset: 1, data: 'b' }]);
  } finally { watch.resolve(); list.resolve(); stop.resolve(); mutate.resolve(); status.resolve(); write.resolve(); }
});

it('joins the private topic with host auth and limits a view stream to view methods and events', async () => {
  const f = setup(); const stream = await f.open();
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket();
  expect(f.order).toEqual(['auth', `workspace:${f.id()}`]);
  expect(socket.track).toHaveBeenCalledExactlyOnceWith({ role: 'host' });
  socket.viewer(true);
  socket.request(request);
  socket.request({ type: 'request', id: 'write', method: 'terminal.write', params: { id: terminal, data: 'hello' } });
  socket.request(listTerminals);
  socket.request(readTerminal);
  socket.request({ type: 'request', id: 'fetch', method: 'git.action', params: { type: 'fetch' } });
  socket.request({ type: 'request', id: 'commit-message', method: 'git.commitMessage', params: { repository: 'example repo' } });
  socket.request({ type: 'request', id: 'input', method: 'browser.send', params: { id: 'browser', data: '{}' } });
  stream.emit(terminalEvent(0, 'private'));
  stream.emit(terminalExit);
  await vi.advanceTimersByTimeAsync(1_100);
  expect(stream.call).toHaveBeenCalledExactlyOnceWith('files.list', { path: '.' }, 'view');
  expect(socket.frames).toEqual([
    { type: 'response', re: 'list', method: 'files.list', outcome: 'accepted', result: { available: true, entries: [] } },
    { type: 'response', re: 'write', method: 'terminal.write', outcome: 'rejected', error: expect.objectContaining({ code: 'forbidden' }) },
    { type: 'response', re: listTerminals.id, method: 'terminal.list', outcome: 'rejected', error: expect.objectContaining({ code: 'forbidden' }) },
    { type: 'response', re: readTerminal.id, method: 'terminal.read', outcome: 'rejected', error: expect.objectContaining({ code: 'forbidden' }) },
    { type: 'response', re: 'fetch', method: 'git.action', outcome: 'rejected', error: expect.objectContaining({ code: 'forbidden' }) },
    { type: 'response', re: 'commit-message', method: 'git.commitMessage', outcome: 'rejected', error: expect.objectContaining({ code: 'forbidden' }) },
    { type: 'response', re: 'input', method: 'browser.send', outcome: 'rejected', error: expect.objectContaining({ code: 'forbidden' }) },
  ]);
  expect(socket.sent.at(-1)?.payload).toEqual({ type: 'ack', sequence: 7 });
});

it('lets a control stream list and read terminals and receive terminal events', async () => {
  const f = setup(); const stream = await f.open({ access: 'control' });
  const snapshot = { ...terminalInfo, output: 'hello', offset: 0 };
  stream.call.mockResolvedValueOnce([terminalInfo]).mockResolvedValueOnce(snapshot);
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  socket.request(listTerminals);
  socket.request(readTerminal);
  await vi.advanceTimersByTimeAsync(0);
  stream.emit(terminalEvent(5, ' world'));
  stream.emit(terminalExit);
  await vi.advanceTimersByTimeAsync(0);
  expect(stream.call.mock.calls).toEqual([['terminal.list', {}, 'control'], ['terminal.read', { id: terminal }, 'control']]);
  expect(socket.frames).toEqual([
    { type: 'response', re: listTerminals.id, method: 'terminal.list', outcome: 'accepted', result: [terminalInfo] },
    { type: 'response', re: readTerminal.id, method: 'terminal.read', outcome: 'accepted', result: snapshot },
    terminalEvent(5, ' world'), terminalExit,
  ]);
});

it('delivers a diff with a 16 MiB encoded result intact through acknowledged parts', async () => {
  const f = setup(); const stream = await f.open(); const result = diffResponse();
  expect(Buffer.byteLength(JSON.stringify(result))).toBe(16 * 1024 * 1024);
  stream.call.mockResolvedValue(result);
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true); socket.request(diff);
  await vi.advanceTimersByTimeAsync(4_000);
  expect(socket.frames).toEqual([{ type: 'response', re: 'diff', method: 'git.diff', outcome: 'accepted', result }]);
  const parts = socket.sent.filter(entry => entry.payload.type === 'part');
  expect(parts.length).toBeGreaterThan(32);
  for (const { at } of parts) {
    const window = socket.sent.filter(entry => entry.at <= at && entry.at > at - 1_000);
    expect(window.length).toBeLessThanOrEqual(WORKSPACE_STREAM_MESSAGES_PER_SECOND);
    expect(window.reduce((sum, entry) => sum + Buffer.byteLength(JSON.stringify(entry.payload)), 0)).toBeLessThanOrEqual(WORKSPACE_STREAM_BYTES_PER_SECOND);
  }
  socket.ack();
  expect(socket.unsubscribe).not.toHaveBeenCalled();
}, 15_000);

it('holds both read slots through a stalled response and closes a viewer that stops acknowledging', async () => {
  const f = setup(); const stream = await f.open(); stream.call.mockResolvedValueOnce(diffResponse());
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.acknowledge = false; socket.decode = false; socket.viewer(true); socket.request(diff);
  for (let index = 0; index < 20; index++) socket.request({ ...request, id: `list-${index}` });
  await vi.advanceTimersByTimeAsync(5_000);
  const bytes = socket.sent.filter(entry => entry.payload.type !== 'ack')
    .reduce((sum, entry) => sum + Buffer.byteLength(JSON.stringify(entry.payload)), 0);
  expect(bytes).toBeGreaterThan(WORKSPACE_LIMITS.messageBytes);
  expect(bytes).toBeLessThanOrEqual(WORKSPACE_LIMITS.unacknowledgedBytes);
  expect(stream.call.mock.calls).toEqual([[diff.method, diff.params, 'view'], [request.method, request.params, 'view']]);
  const sent = socket.sent.length;
  await vi.advanceTimersByTimeAsync(5_000);
  expect(socket.unsubscribe).toHaveBeenCalledOnce();
  expect(stream.close).toHaveBeenCalledOnce();
  socket.request({ ...request, id: 'list-after-timeout' });
  expect(stream.call).toHaveBeenCalledTimes(2);
  expect(socket.sent).toHaveLength(sent);
}, 15_000);

it('drops late read completions and queued requests when the stream closes', async () => {
  const f = setup(); const stream = await f.open();
  const release = gate();
  stream.call.mockImplementation(async method => {
    await release.promise;
    return method === 'files.read' ? { kind: 'missing' } : { available: true, entries: [] };
  });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  for (const frame of [request, readFile, gitStatus]) socket.request(frame);
  try {
    expect(stream.call).toHaveBeenCalledTimes(2);
    await f.manager.closeWorkspaceStreams(session);
    expect(stream.close).toHaveBeenCalledOnce();
    expect(socket.unsubscribe).toHaveBeenCalledOnce();
  } finally { release.resolve(); }
  await vi.advanceTimersByTimeAsync(0);
  expect(stream.call).toHaveBeenCalledTimes(2);
  expect(socket.sent).toEqual([]);
});

function largeResolveRequest(id: string): WorkspaceRequest {
  return { type: 'request', id, method: 'files.resolve', params: {
    paths: Array.from({ length: 640 }, () => 'x'.repeat(1_000)),
  } };
}

it.each(['whole message', 'declared frame size'] as const)('closes before dispatch when the %s is oversized', async kind => {
  const f = setup(); const stream = await f.open();
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  const frame = largeResolveRequest('oversized');
  if (kind === 'whole message') {
    const message = { type: 'frame', sequence: 1, frame } as const;
    expect(Buffer.byteLength(JSON.stringify(message))).toBeGreaterThan(WORKSPACE_LIMITS.messageBytes);
    socket.receive(message);
  } else {
    const [part] = encodeWorkspaceFrame(frame, 1);
    if (part?.type !== 'part') throw new Error('Expected a multipart request.');
    const message = { ...part, size: WORKSPACE_LIMITS.frameBytes + 1 };
    expect(Buffer.byteLength(JSON.stringify(message))).toBeLessThanOrEqual(WORKSPACE_LIMITS.messageBytes);
    socket.receive(message);
  }
  expect(socket.unsubscribe).toHaveBeenCalledOnce();
  expect(stream.close).toHaveBeenCalledOnce();
  expect(stream.call).not.toHaveBeenCalled();
  expect(socket.sent).toEqual([]);
});

it.each(['count', 'bytes'] as const)('bounds queued requests by %s even while one request cannot finish', async limit => {
  const f = setup(); const stream = await f.open();
  const release = Promise.withResolvers<void>();
  stream.call.mockImplementationOnce(async () => { await release.promise; return null; });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true); socket.request(watchStop);
  try {
    if (limit === 'count') {
      const maxQueuedRequests = 32;
      for (let index = 0; index < maxQueuedRequests; index++) {
        if (index % 16 === 0) await vi.advanceTimersByTimeAsync(1_001);
        socket.request({ ...request, id: `list-${index}` });
        expect(socket.unsubscribe).not.toHaveBeenCalled();
      }
      socket.request({ ...request, id: 'list-excess' });
    } else {
      const next = largeResolveRequest('queued');
      const bytes = Buffer.byteLength(JSON.stringify(next));
      expect(bytes).toBeLessThan(WORKSPACE_LIMITS.unacknowledgedBytes);
      expect(bytes * 2).toBeGreaterThan(WORKSPACE_LIMITS.unacknowledgedBytes);
      socket.request(next);
      expect(socket.unsubscribe).not.toHaveBeenCalled();
      socket.request({ ...next, id: 'resolve-excess' });
    }
    expect(socket.unsubscribe).toHaveBeenCalledOnce();
    expect(stream.close).toHaveBeenCalledOnce();
  } finally { release.resolve(); }
  await vi.advanceTimersByTimeAsync(1_001);
  expect(stream.call).toHaveBeenCalledExactlyOnceWith(watchStop.method, watchStop.params, 'view');
  expect(socket.frames).toEqual([]);
});

it('caps repeated inbound messages even if they do not consume frame sequence numbers', async () => {
  const f = setup(); const stream = await f.open({ access: 'control' }); stream.call.mockResolvedValue(null);
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  socket.request({ type: 'request', id: 'write', method: 'terminal.write', params: { id: terminal, data: 'hello' } });
  await vi.advanceTimersByTimeAsync(0);
  expect(stream.call).toHaveBeenCalledExactlyOnceWith('terminal.write', { id: terminal, data: 'hello' }, 'control');
  for (let index = 0; index < WORKSPACE_CLIENT_MESSAGES_PER_SECOND; index++) socket.receive({ type: 'ack', sequence: 1 });
  expect(socket.unsubscribe).toHaveBeenCalledOnce();
  socket.request({ ...request, id: 'after-close' });
  expect(stream.call).toHaveBeenCalledOnce();
});

it('closes on an inbound byte flood before a multipart frame finishes', async () => {
  const f = setup(); const stream = await f.open();
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  const parts = encodeWorkspaceFrame({ type: 'response', re: 'diff', method: 'git.diff', outcome: 'accepted', result: diffResponse() }, 1);
  let bytes = 0;
  for (const part of parts) {
    bytes += Buffer.byteLength(JSON.stringify(part));
    socket.receive(part);
    if (bytes > WORKSPACE_STREAM_BYTES_PER_SECOND) break;
    expect(socket.unsubscribe).not.toHaveBeenCalled();
  }
  expect(bytes).toBeGreaterThan(WORKSPACE_STREAM_BYTES_PER_SECOND);
  expect(socket.unsubscribe).toHaveBeenCalledOnce();
  expect(stream.call).not.toHaveBeenCalled();
});

it('reserves no more than eight streams per session or 32 per host, including streams still joining', async () => {
  const f = setup();
  for (let index = 0; index < WORKSPACE_STREAMS_PER_HOST; index++) {
    await f.open({ channel: f.id(index + 1), target: f.id(100 + Math.floor(index / WORKSPACE_STREAMS_PER_SESSION)), requestedBy: f.id(200 + index) });
    if (index === WORKSPACE_STREAMS_PER_SESSION - 1) {
      await expect(f.open({ channel: f.id(1000), target: f.id(100) })).rejects.toMatchObject({ code: 'busy' });
    }
  }
  await expect(f.open({ channel: f.id(1001) })).rejects.toMatchObject({ code: 'busy' });
  await vi.advanceTimersByTimeAsync(0);
  expect(f.channels.size).toBe(WORKSPACE_STREAMS_PER_HOST);
  await f.manager.closeWorkspaceStreams(f.id(100));
  expect([...f.channels.values()].filter(channel => channel.state === 'closed')).toHaveLength(WORKSPACE_STREAMS_PER_SESSION);
  await expect(f.open({ channel: f.id(1001), target: f.id(100) })).resolves.toBeDefined();
});

it('replaces the least recent reservation for the requester before any topic has joined', async () => {
  const ready = gate(); const f = setup(undefined, ready.promise);
  const reservations = await Promise.all(Array.from({ length: WORKSPACE_STREAMS_PER_REQUESTER }, (_, index) =>
    f.open({ channel: f.id(index + 1), target: f.id(100 + index), access: index % 2 ? 'control' : 'view' })));
  try {
    expect(f.channels.size).toBe(0);
    await expect(f.open({ channel: f.id(), target: f.id(100) })).resolves.toBeDefined();
    await expect(f.open({ channel: f.id(20), target: f.id(120) })).resolves.toBeDefined();
    expect(reservations[0]!.close).toHaveBeenCalledOnce();
    await expect(f.open({ channel: f.id(21), target: f.id(120), requestedBy: f.id(200) })).resolves.toBeDefined();
    ready.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.channels.size).toBe(WORKSPACE_STREAMS_PER_REQUESTER + 1);
    expect(reservations[0]!.socket()).toBeUndefined();
    expect(reservations.slice(1).every(stream => !!stream.socket())).toBe(true);
  } finally { ready.resolve(); }
});

it('accepts five opens and tells the first viewer it was replaced without affecting another requester', async () => {
  const log = { workspaceOpening: vi.fn(), workspaceClosed: vi.fn(), workspaceFailure: vi.fn() };
  const f = setup(log);
  const other = await f.open({ channel: f.id(7), target: f.id(70), requestedBy: f.id(90) });
  const streams = [];
  for (let index = 1; index <= 5; index++) {
    const stream = await f.open({ channel: f.id(index) });
    await vi.advanceTimersByTimeAsync(0);
    stream.socket().viewer(true);
    streams.push(stream);
  }
  const [first, ...remaining] = streams;
  const socket = first!.socket();
  expect(socket.track).toHaveBeenLastCalledWith({ role: 'host', reason: 'replaced' });
  expect(socket.track.mock.invocationCallOrder.at(-1)).toBeLessThan(socket.unsubscribe.mock.invocationCallOrder[0]!);
  expect(first!.close).toHaveBeenCalledOnce();
  expect(log.workspaceClosed).toHaveBeenCalledExactlyOnceWith(session, 'remote', 'replaced');
  expect(remaining.every(stream => stream.socket().state === 'joined')).toBe(true);
  expect(other.socket().state).toBe('joined');
});

it('preserves an older topic when its viewer was active more recently', async () => {
  const f = setup();
  const streams = [];
  for (let index = 1; index <= 4; index++) {
    const stream = await f.open({ channel: f.id(index) });
    await vi.advanceTimersByTimeAsync(1);
    stream.socket().viewer(true);
    streams.push(stream);
  }
  streams[0]!.socket().request(request);
  await vi.advanceTimersByTimeAsync(0);
  await f.open({ channel: f.id(5) });
  expect(streams[0]!.close).not.toHaveBeenCalled();
  expect(streams[1]!.close).toHaveBeenCalledOnce();
});

it('releases each of nine abandoned topics as presence leaves and keeps the tenth', async () => {
  const closeAt: number[] = [];
  const f = setup({ workspaceOpening: vi.fn(), workspaceFailure: vi.fn(), workspaceClosed: (_session, _location, reason) => {
    if (reason === 'viewer_left') closeAt.push(Date.now());
  } });
  const delays: number[] = [];
  for (let index = 1; index <= 10; index++) {
    const stream = await f.open({ channel: f.id(index) });
    await vi.advanceTimersByTimeAsync(0);
    const socket = stream.socket();
    socket.viewer(true);
    if (index === 10) break;
    const left = Date.now();
    socket.viewer(false);
    await vi.advanceTimersByTimeAsync(1_250);
    expect(stream.close).toHaveBeenCalledOnce();
    delays.push(closeAt.at(-1)! - left);
  }
  expect([...f.channels.values()].filter(channel => channel.state === 'joined')).toHaveLength(1);
  expect(delays).toEqual(Array(9).fill(1_250));
  console.info(`Abandoned workspace topics: ${delays.length} closed in ${Math.max(...delays)} ms each, one remained open`);
  await f.manager.close();
});

it('keeps a topic if viewer presence returns during the leave grace period', async () => {
  const f = setup();
  const stream = await f.open();
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket();
  socket.viewer(true);
  socket.viewer(false);
  await vi.advanceTimersByTimeAsync(1_249);
  socket.viewer(true);
  await vi.advanceTimersByTimeAsync(1_250);
  expect(stream.close).not.toHaveBeenCalled();
});

it('checks current viewer presence at the idle deadline if it missed a sync notification', async () => {
  const f = setup(); const stream = await f.open();
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket();
  socket.viewer(true);
  socket.viewer(false, false);
  await vi.advanceTimersByTimeAsync(WORKSPACE_VIEWER_IDLE_MS - 1);
  expect(stream.close).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1 + 1_250);
  expect(stream.close).toHaveBeenCalledOnce();
});

it('caps the host at 100 sends per second under a multi-stream flood and echoes input within 10 ms', async () => {
  const f = setup();
  const bulk = await Promise.all(Array.from({ length: 16 }, (_, index) => f.open({
    channel: f.id(index + 1), target: f.id(100 + Math.floor(index / WORKSPACE_STREAMS_PER_SESSION)),
    requestedBy: f.id(200 + Math.floor(index / WORKSPACE_STREAMS_PER_REQUESTER)), access: 'control',
  })));
  const interactive = await f.open({ channel: f.id(50), target: f.id(150), access: 'control' });
  const browser = await f.open({ channel: f.id(51), target: f.id(151), access: 'control' });
  await vi.advanceTimersByTimeAsync(0);
  const sockets = [...bulk, interactive, browser].map(stream => stream.socket());
  for (const socket of sockets) socket.viewer(true);

  let offset = 0;
  for (let round = 0; round < 80; round++) {
    for (let index = 0; index < 4; index++, offset++) {
      for (const stream of bulk) stream.emit(terminalEvent(offset, 'x'));
    }
    browser.emit(picture(round), 'browser-frame');
    await vi.advanceTimersByTimeAsync(25);
  }
  const floodSends = sockets.flatMap(socket => socket.sent).sort((a, b) => a.at - b.at);
  expect(floodSends.filter(({ at }) => at > 1_000).length).toBeGreaterThan(20);
  expect(floodSends.filter(({ at }) => at > 1_000).length).toBeLessThanOrEqual(WORKSPACE_HOST_MESSAGES_PER_SECOND);
  expect(browser.socket().sent.filter(({ at }) => at > 1_000)).toEqual([]);
  expect(bulk.flatMap(stream => stream.socket().frames)).toContainEqual(expect.objectContaining({
    event: 'terminal.data', data: expect.objectContaining({ data: expect.stringMatching(/^xx+$/) }),
  }));

  const write = { type: 'request', id: 'key', method: 'terminal.write', params: { id: terminal, data: 'k' } } as const;
  interactive.call.mockImplementationOnce(async () => {
    interactive.emit(terminalEvent(0, 'k'));
    return null;
  });
  const sentInputAt = Date.now();
  interactive.socket().request(write);
  await vi.advanceTimersByTimeAsync(10);
  expect(interactive.call).toHaveBeenCalledExactlyOnceWith(write.method, write.params, 'control');
  expect(interactive.socket().frames).toContainEqual(terminalEvent(0, 'k'));
  expect(interactive.socket().frames).toContainEqual({ type: 'response', re: write.id, method: write.method, outcome: 'accepted', result: null });
  expect(interactive.socket().sent.every(({ at }) => at <= sentInputAt + 10)).toBe(true);
  await vi.advanceTimersByTimeAsync(3_000);

  const sent = sockets.flatMap(socket => socket.sent).map(entry => entry.at).sort((a, b) => a - b);
  let start = 0;
  for (const [end, at] of sent.entries()) {
    while (sent[start]! <= at - 1_000) start++;
    expect(end - start + 1).toBeLessThanOrEqual(WORKSPACE_HOST_MESSAGES_PER_SECOND);
  }
  for (const stream of bulk) {
    let received = 0;
    for (const frame of stream.socket().frames) {
      if (frame.type !== 'event' || frame.event !== 'terminal.data') continue;
      expect(frame.data.offset).toBe(received);
      received += frame.data.data.length;
    }
    expect(received).toBe(offset);
  }
  expect(browser.socket().frames.at(-1)).toEqual(picture(79));
  for (const socket of sockets) expect(socket.unsubscribe).not.toHaveBeenCalled();
});

const keyFrame = (index: number, data: string): WorkspaceRequest<'terminal.write'> => ({ type: 'request', id: `key-${index}`,
  method: 'terminal.write', params: { id: terminal, data, inlineOutput: true } });

function deliveredTerminal(socket: Channel) {
  return socket.sent.flatMap(({ at, payload }) => {
    if (payload.type !== 'frame') return [];
    const { frame } = payload;
    if (frame.type === 'event' && frame.event === 'terminal.data') return [{ at, ...frame.data }];
    if (frame.type === 'response' && frame.method === 'terminal.write' && frame.outcome === 'accepted' && frame.output) return [{ at, ...frame.output }];
    return [];
  });
}

function rollingPeak(sockets: Channel[], include: (entry: Channel['sent'][number]) => boolean = () => true) {
  const sends = sockets.flatMap(socket => socket.sent.filter(include).map(({ at }) => at)).sort((a, b) => a - b);
  let first = 0;
  let peak = 0;
  for (const [last, at] of sends.entries()) {
    while (sends[first]! <= at - 1_000) first++;
    peak = Math.max(peak, last - first + 1);
  }
  return peak;
}

it.each([12, 20, 30])('echoes 60 quiet keys at %i Hz in 60 replies when the shell echoes after 1 ms', async rate => {
  const f = setup(); const stream = await f.open({ access: 'control' });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  let offset = 0;
  stream.call.mockImplementation(async (_method, params) => {
    const key = (params as WorkspaceRequest<'terminal.write'>['params']).data;
    setTimeout(() => stream.emit(terminalEvent(offset++, key)), 1);
    return null;
  });
  const keys = Array.from({ length: 60 }, (_, index) => String.fromCharCode(0x410 + index));
  const times: number[] = [];
  for (const [index, key] of keys.entries()) {
    await vi.advanceTimersByTimeAsync(Math.round(index * 1_000 / rate) - Date.now());
    times.push(Date.now());
    socket.request(keyFrame(index, key));
  }
  await vi.advanceTimersByTimeAsync(20);
  const output = deliveredTerminal(socket);
  expect(output.map(({ data }) => data)).toEqual(keys);
  expect(output.map(({ offset }) => offset)).toEqual(keys.map((_, index) => index));
  const delays = output.map(({ at }, index) => at - times[index]!);
  const p95 = [...delays].sort((a, b) => a - b)[56]!;
  expect(p95).toBe(1);
  expect(delays.at(-1)).toBe(delays[0]);
  const data = socket.sent.filter(({ payload }) => payload.type !== 'ack');
  expect(data).toHaveLength(60);
  expect(data.every(({ payload }) => payload.type === 'frame' && payload.frame.type === 'response' &&
    payload.frame.method === 'terminal.write' && payload.frame.outcome === 'accepted' && !!payload.frame.output)).toBe(true);
  console.info(`Quiet terminal ${rate} Hz: p95 ${p95} ms, max ${Math.max(...delays)} ms, ${rollingPeak([socket])} peak sends/s`);
});

it('sends an accepted write without output after 5 ms when the shell does not echo', async () => {
  const f = setup(); const stream = await f.open({ access: 'control' });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  stream.call.mockResolvedValueOnce(null);
  const started = Date.now();
  socket.request(keyFrame(0, 'k'));
  await vi.advanceTimersByTimeAsync(4);
  expect(socket.frames).toEqual([]);
  await vi.advanceTimersByTimeAsync(1);
  expect(socket.frames).toEqual([{ type: 'response', method: 'terminal.write', outcome: 'accepted', re: 'key-0', result: null }]);
  expect(socket.sent[0]!.at - started).toBe(5);
  console.info(`Silent terminal write: ${socket.sent[0]!.at - started} ms reply delay`);
});

it.each([[8, 0], [12, 0], [12, 4]] as const)('keeps %i Hz echoes ordered with continuous output and %i other flooding streams', async (rate, floodStreams) => {
  const f = setup();
  const stream = await f.open({ access: 'control' });
  const bulk = await Promise.all(Array.from({ length: floodStreams }, (_, index) => f.open({
    channel: f.id(index + 2), target: f.id(index + 20), requestedBy: f.id(index + 40), access: 'control',
  })));
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  for (const other of bulk) other.socket().viewer(true);
  let expected = '';
  const emit = (data: string) => {
    stream.emit(terminalEvent(expected.length, data));
    expected += data;
  };
  let offset = 0;
  const prints = setInterval(() => {
    if (bulk.length) {
      for (const other of bulk) other.emit(terminalEvent(offset, 'x'));
      offset++;
    } else emit('x');
  }, 5);
  stream.call.mockImplementation(async (_method, params) => {
    const key = (params as WorkspaceRequest<'terminal.write'>['params']).data;
    setTimeout(() => emit(key), 6);
    return null;
  });
  const keys = Array.from({ length: rate * 2 }, (_, index) => String.fromCharCode(0x410 + index));
  const times: number[] = [];
  try {
    for (const [index, key] of keys.entries()) {
      await vi.advanceTimersByTimeAsync(1_000 + Math.round(index * 1_000 / rate) - Date.now());
      times.push(Date.now());
      socket.request(keyFrame(index, key));
    }
  } finally { clearInterval(prints); }
  await vi.advanceTimersByTimeAsync(1_200);
  const output = deliveredTerminal(socket);
  let received = '';
  for (const { offset, data } of output) { expect(offset).toBe(received.length); received += data; }
  expect(received).toBe(expected);
  const delays = keys.map((key, index) => output.find(({ data }) => data.includes(key))!.at - times[index]!);
  expect(Math.max(...delays)).toBeLessThan(100);
  if (!floodStreams) expect(Math.max(...delays) - 6).toBeLessThanOrEqual(50);
  const bulkPeaks = bulk.map(other => rollingPeak([other.socket()]));
  for (const peak of bulkPeaks) expect(peak).toBeLessThanOrEqual(20);
  const peak = rollingPeak([socket, ...bulk.map(other => other.socket())]);
  expect(peak).toBeLessThanOrEqual(100);
  console.info(`Terminal ${rate} Hz, ${floodStreams} other flooding streams: max echo ${Math.max(...delays)} ms, host peak ${peak} sends/s${bulkPeaks.length ? `, bulk peak ${Math.max(...bulkPeaks)} sends/s` : ''}`);
});

it('bounds sends from a terminal flood at the client input limit', async () => {
  const f = setup(); const stream = await f.open({ access: 'control' });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  stream.call.mockResolvedValue(null);
  let offset = 0;
  const prints = setInterval(() => stream.emit(terminalEvent(offset++, 'x')), 1);
  try {
    for (let index = 0; index < 120; index++) {
      await vi.advanceTimersByTimeAsync(Math.round(index * 1_000 / 60) - Date.now());
      socket.request(keyFrame(index, 'k'));
    }
  } finally { clearInterval(prints); }
  await vi.advanceTimersByTimeAsync(1_200);
  const peak = rollingPeak([socket]);
  const terminalPeak = rollingPeak([socket], ({ at, payload }) => at < 2_000 && payload.type !== 'ack');
  expect(terminalPeak).toBe(60);
  expect(peak).toBeLessThanOrEqual(80);
  console.info(`Terminal abuse at 60 writes/s: ${terminalPeak} terminal and ${peak} total peak sends/s on one stream`);
});

it('sends a burst immediately and delays the rest without exceeding the sustained rate', async () => {
  const f = setup(); const stream = await f.open();
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  const count = 3 * WORKSPACE_STREAM_MESSAGES_PER_SECOND;
  for (let index = 0; index < count; index++) stream.emit(watchEvent);
  await vi.advanceTimersByTimeAsync(0);
  expect(socket.frames).toHaveLength(WORKSPACE_STREAM_MESSAGE_BURST);
  const refill = 1_000 / WORKSPACE_STREAM_MESSAGES_PER_SECOND;
  await vi.advanceTimersByTimeAsync(refill - 1);
  expect(socket.frames).toHaveLength(WORKSPACE_STREAM_MESSAGE_BURST);
  await vi.advanceTimersByTimeAsync(1);
  expect(socket.frames).toHaveLength(WORKSPACE_STREAM_MESSAGE_BURST + 1);
  await vi.advanceTimersByTimeAsync(3_000);
  expect(socket.frames).toEqual(Array.from({ length: count }, () => watchEvent));
  for (const { at } of socket.sent) {
    expect(socket.sent.filter(entry => entry.at <= at && entry.at > at - 1_000).length).toBeLessThanOrEqual(WORKSPACE_STREAM_MESSAGES_PER_SECOND);
  }
  expect(socket.unsubscribe).not.toHaveBeenCalled();
});

it('sends individual terminal events while tokens are available and coalesces delayed output without changing offsets', async () => {
  const f = setup(); const stream = await f.open({ access: 'control' });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  for (let offset = 0; offset < 100; offset++) stream.emit(terminalEvent(offset, 'x'));
  await vi.advanceTimersByTimeAsync(0);
  const burst = Array.from({ length: WORKSPACE_STREAM_MESSAGE_BURST }, (_, offset) => terminalEvent(offset, 'x'));
  expect(socket.frames).toEqual(burst);
  const refill = 1_000 / WORKSPACE_STREAM_MESSAGES_PER_SECOND;
  await vi.advanceTimersByTimeAsync(refill);
  expect(socket.frames).toEqual([...burst, terminalEvent(burst.length, 'x'.repeat(100 - burst.length))]);
});

it('sends a queued reply and terminal echo before the newest waiting browser frame', async () => {
  const f = setup(); const stream = await f.open({ access: 'control' });
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  for (let index = 0; index < WORKSPACE_STREAM_MESSAGE_BURST; index++) stream.emit(watchEvent);
  await vi.advanceTimersByTimeAsync(0);
  stream.call.mockResolvedValueOnce(null);
  stream.emit(picture(0), 'browser-frame');
  const write = { type: 'request', id: 'write', method: 'terminal.write', params: { id: terminal, data: 'x' } } as const;
  socket.request(write);
  stream.emit(terminalEvent(0, 'x'));
  stream.emit(picture(1), 'browser-frame');
  await vi.advanceTimersByTimeAsync(3 * 1_000 / WORKSPACE_STREAM_MESSAGES_PER_SECOND);
  expect(socket.frames.slice(WORKSPACE_STREAM_MESSAGE_BURST)).toEqual([
    { type: 'response', re: write.id, method: write.method, outcome: 'accepted', result: null }, terminalEvent(0, 'x'), picture(1),
  ]);
});

it('sends the newest browser image at no more than eight frames a second', async () => {
  const f = setup(); const stream = await f.open();
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket(); socket.viewer(true);
  stream.emit(picture(0), 'browser-frame');
  await vi.advanceTimersByTimeAsync(0);
  const interval = 1_000 / WORKSPACE_BROWSER_FRAMES_PER_SECOND;
  for (let index = 0; index < 10; index++) {
    stream.emit(picture(index * 2 + 1), 'browser-frame'); stream.emit(picture(index * 2 + 2), 'browser-frame');
    await vi.advanceTimersByTimeAsync(interval);
  }
  expect(socket.frames).toEqual([picture(0), ...Array.from({ length: 10 }, (_, index) => picture(index * 2 + 2))]);
  expect(socket.sent.map(entry => entry.at)).toEqual(Array.from({ length: 11 }, (_, index) => index * interval));
});

it.each(['viewer idle', 'channel error', 'sequence loss'] as const)('retires the topic on %s and leaves the workspace session alive', async reason => {
  const f = setup(); const stream = await f.open();
  await vi.advanceTimersByTimeAsync(0);
  const socket = stream.socket();
  if (reason === 'viewer idle') {
    await vi.advanceTimersByTimeAsync(WORKSPACE_VIEWER_IDLE_MS - 1);
    expect(socket.unsubscribe).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
  } else {
    socket.viewer(true);
    await vi.advanceTimersByTimeAsync(WORKSPACE_VIEWER_IDLE_MS);
    expect(socket.unsubscribe).not.toHaveBeenCalled();
    if (reason === 'channel error') socket.status?.('CHANNEL_ERROR');
    else socket.receive(encodeWorkspaceFrame(request, WORKSPACE_LIMITS.reorderMessages + 2)[0]!);
  }
  expect(stream.close).toHaveBeenCalledOnce();
  expect(socket.unsubscribe).toHaveBeenCalledOnce();
  expect(stream.call).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(WORKSPACE_VIEWER_IDLE_MS);
  expect(f.channels.size).toBe(1);
});

async function streamSetup(tokenUrl = 'https://streams.example.test') {
  const endpoint = { url: 'https://streams.example.test', key: 'stream-public' };
  const mainChannel = vi.fn<RealtimeClientPort['channel']>(() => { throw new Error('main connection used'); });
  const main: RealtimeClientPort = { channel: mainChannel, realtime: { setAuth: vi.fn(async () => {}) } };
  const socket = new Channel();
  const setAuth = vi.fn(async (_token: string) => {});
  const disconnect = vi.fn();
  const streamClient: RealtimeClientPort = { channel: vi.fn(() => socket), realtime: { setAuth, disconnect } };
  const token = vi.fn(async (_channel: string) => ({ ...endpoint, url: tokenUrl, token: 'stream-token', expiresAt: Date.now() + 600_000 }));
  const report = vi.fn(async (_channel: string) => {});
  const createClient = vi.fn(async (_endpoint: typeof endpoint, _token: string) => streamClient);
  const manager = new RemoteRealtime(main, { authorize: vi.fn(async () => {}), workspaceStream: { token, report, createClient } });
  managers.push(manager);
  const close = vi.fn();
  const channel = '019a0000-0000-7000-8000-000000000001';
  await manager.openWorkspace({ channel, session, requester, access: 'view', stream: endpoint,
    subscribe: () => ({ call: vi.fn<WorkspaceSubscription['call']>(), close }) });
  return { endpoint, mainChannel, socket, setAuth, disconnect, token, report, createClient, close, channel };
}

it('uses a separate client and renews its token before expiry, then closes on refusal', async () => {
  const f = await streamSetup();
  await vi.advanceTimersByTimeAsync(0);
  expect(f.token).toHaveBeenCalledWith(f.channel);
  expect(f.createClient).toHaveBeenCalledExactlyOnceWith(f.endpoint, 'stream-token');
  expect(f.mainChannel).not.toHaveBeenCalled();
  expect(f.setAuth).toHaveBeenCalledWith('stream-token');
  f.socket.viewer(true);
  f.token.mockResolvedValueOnce({ ...f.endpoint, token: 'renewed-stream-token', expiresAt: 1_080_000 });
  await vi.advanceTimersByTimeAsync(480_000);
  expect(f.setAuth).toHaveBeenLastCalledWith('renewed-stream-token');
  f.token.mockRejectedValueOnce(Object.assign(new Error('refused'), { httpStatus: 403 }));
  await vi.advanceTimersByTimeAsync(480_000);
  expect(f.close).toHaveBeenCalledOnce();
  expect(f.disconnect).toHaveBeenCalledOnce();
});

it('rejects a host token response for a different endpoint', async () => {
  const f = await streamSetup('https://other.example.test');
  await vi.advanceTimersByTimeAsync(0);
  expect(f.createClient).not.toHaveBeenCalled();
  expect(f.mainChannel).not.toHaveBeenCalled();
  expect(f.close).toHaveBeenCalledOnce();
});

it('closes and reports a sustained viewer flood once', async () => {
  const f = await streamSetup();
  await vi.advanceTimersByTimeAsync(0);
  f.socket.viewer(true);
  for (let second = 0; second < 5; second++) {
    for (let n = 0; n < 31; n++) f.socket.receive({ type: 'ack', sequence: 1 });
    await vi.advanceTimersByTimeAsync(1_000);
  }
  expect(f.close).toHaveBeenCalledOnce();
  expect(f.report).toHaveBeenCalledExactlyOnceWith(f.channel);
  await vi.advanceTimersByTimeAsync(5_000);
  expect(f.report).toHaveBeenCalledOnce();
});

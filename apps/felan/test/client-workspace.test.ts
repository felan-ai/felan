import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import type { DatabaseWorkspaceOptions, WorkspaceTransport } from '@felan-ai/session-client';
import { WorkspaceFrameDecoder, encodeWorkspaceFrame, type WorkspaceFrame, type WorkspaceMessage } from '@felan-ai/session-protocol';
import { identityFor } from '../../daemon/src/daemon/target.js';
import { SessionClient, WorkspaceClient } from '../src/client/client.js';
import { RoutedSessions } from '../src/client/routed-sessions.js';
import { StoredSessions } from '../src/client/stored-sessions.js';
import { FakeTransport, snapshot } from './client-fixtures.js';
import { FakeWire, host, opened, session } from './stored-wire-fixture.js';

const disposals: Array<() => void | Promise<void>> = [];
afterEach(async () => { for (const dispose of disposals.splice(0).reverse()) await dispose(); });

async function fixture(supportsWorkspace = true, features?: string[]) {
  const fake = new FakeTransport();
  const directory = await mkdtemp(join(tmpdir(), 'workspace-client-'));
  disposals.push(() => rm(directory, { recursive: true, force: true }));
  const client = new SessionClient({ target: { kind: 'isolated', directory, namespaceId: 'workspace-test' },
    kind: 'headless', clientVersion: 'fixture', connector: fake.connector, reconnectAttempts: 0 });
  disposals.push(() => client.close());
  const hello = (request: Parameters<FakeTransport['onSend']>[0], connection: number) => fake.reply(request, {
    protocol: 1, attachmentId: 'attachment', principal: 'principal', daemonVersion: 'fixture', identity: identityFor(client.target, 'instance'),
    operations: ['attach', ...(supportsWorkspace ? ['workspace.open', 'workspace.send', 'workspace.close'] : [])], interactionKinds: [],
    ...(features && { features }),
  }, connection);
  fake.onSend = hello;
  await client.connect();
  return { client, fake, hello };
}

it('routes a local workspace to the socket, delivers batched events and acknowledges a multipart response', async () => {
  const { client, fake } = await fixture();
  const routed = new RoutedSessions(client);
  const changes = vi.fn();
  const content = 'x'.repeat(800_000);
  let sequence = 1;
  const emit = (frame: WorkspaceFrame) => {
    for (const message of encodeWorkspaceFrame(frame, sequence)) {
      fake.frame({ v: 1, workspace: 'local-channel', message });
      sequence++;
    }
  };
  const sent: WorkspaceMessage[] = [];
  fake.onSend = request => {
    if (request.op === 'attach') fake.reply(request, { attachmentId: 'local-attachment', snapshot: { ...snapshot(), session } });
    if (request.op === 'workspace.open') {
      fake.reply(request, { channel: 'local-channel' });
      emit({ type: 'event', event: 'watch.changed', data: {} });
    }
    if (request.op === 'workspace.send') {
      sent.push(request.params.message);
      fake.reply(request, {});
      if (request.params.message.type === 'frame' && request.params.message.frame.type === 'request') {
        emit({ type: 'response', re: request.params.message.frame.id, method: 'files.read', outcome: 'accepted',
          result: { kind: 'text', content, language: 'text' } });
      }
    }
    if (request.op === 'workspace.close') fake.reply(request, {});
  };
  expect(await routed.attach(session)).toMatchObject({ outcome: 'accepted' });
  const workspace = routed.openWorkspace(session, 'view');
  expect(workspace).toBeInstanceOf(WorkspaceClient);
  disposals.push(() => workspace.close());
  workspace.on('watch.changed', changes);
  workspace.connect();
  await vi.waitFor(() => expect(workspace.state).toBe('ready'));
  expect(fake.requests.find(request => request.op === 'workspace.open')).toMatchObject({ session, params: { access: 'control' } });
  expect(changes).toHaveBeenCalledExactlyOnceWith({});
  await expect(workspace.call('files.read', { path: 'example.txt' })).resolves.toEqual({ kind: 'text', content, language: 'text' });
  expect(sent).toContainEqual({ type: 'ack', sequence: 2 });
  workspace.close();
  emit({ type: 'event', event: 'watch.changed', data: {} });
  expect(changes).toHaveBeenCalledOnce();
  expect(client.status).toBe('ready');
  expect(fake.requests.at(-1)).toMatchObject({ op: 'workspace.close', params: { channel: 'local-channel' } });
});

it('uses features from the socket handshake to call repository discovery', async () => {
  const { client, fake } = await fixture(true, ['workspace.repositories']);
  fake.onSend = request => {
    if (request.op === 'workspace.open') fake.reply(request, { channel: 'local-channel' });
    if (request.op !== 'workspace.send') return;
    fake.reply(request, {});
    const message = request.params.message;
    if (message.type !== 'frame' || message.frame.type !== 'request') return;
    expect(message.frame).toMatchObject({ method: 'git.repositories', params: {} });
    fake.frame({ v: 1, workspace: 'local-channel', message: { type: 'frame', sequence: 1, frame: {
      type: 'response', re: message.frame.id, method: 'git.repositories', outcome: 'accepted', result: [{ path: 'app', name: 'app' }],
    } } });
  };
  const workspace = client.openWorkspace(session);
  disposals.push(() => workspace.close());
  workspace.connect();
  await vi.waitFor(() => expect(workspace.state).toBe('ready'));
  expect(workspace.features).toEqual(['workspace.repositories']);
  await expect(workspace.call('git.repositories', {})).resolves.toEqual([{ path: 'app', name: 'app' }]);
});

it('waits for the socket acknowledgement before sending the rest of a multipart request', async () => {
  const { client, fake } = await fixture();
  const decoder = new WorkspaceFrameDecoder();
  const sent: WorkspaceMessage[] = [];
  fake.onSend = request => {
    if (request.op === 'workspace.open') fake.reply(request, { channel: 'local-channel' });
    if (request.op === 'workspace.send') {
      fake.reply(request, {});
      if (request.params.message.type === 'ack') return;
      sent.push(request.params.message);
      const decoded = decoder.push(request.params.message);
      if (decoded.type === 'data' && decoded.frame?.type === 'request') {
        fake.frame({ v: 1, workspace: 'local-channel', message: { type: 'frame', sequence: 1, frame: {
          type: 'response', re: decoded.frame.id, method: 'files.resolve', outcome: 'accepted', result: [],
        } } });
      }
    }
  };
  const workspace = client.openWorkspace(session);
  disposals.push(() => workspace.close());
  workspace.connect();
  await vi.waitFor(() => expect(workspace.state).toBe('ready'));
  const paths = Array.from({ length: 240 }, (_, index) => `${index}${'x'.repeat(4_090)}`);
  const request = workspace.call('files.resolve', { paths });
  await vi.waitFor(() => expect(sent.map(message => message.sequence)).toEqual([1, 2]));
  fake.frame({ v: 1, workspace: 'local-channel', message: { type: 'ack', sequence: 2 } });
  await expect(request).resolves.toEqual([]);
  expect(sent.map(message => message.sequence)).toEqual([1, 2, 3]);
});

it('closes a channel awarded after the workspace client closed', async () => {
  const { client, fake } = await fixture();
  fake.onSend = request => { if (request.op === 'workspace.close') fake.reply(request, {}); };
  const workspace = client.openWorkspace(session);
  workspace.connect();
  const request = fake.requests.at(-1)!;
  expect(request.op).toBe('workspace.open');
  workspace.close();
  fake.reply(request, { channel: 'unused-channel' });
  expect(fake.requests.at(-1)).toMatchObject({ op: 'workspace.close', params: { channel: 'unused-channel' } });
  expect(workspace.state).toBe('offline');
});

it('opens a fresh channel after socket loss without replaying the interrupted call', async () => {
  const { client, fake, hello } = await fixture();
  fake.onSend = (request, connection) => {
    if (request.op === 'hello') hello(request, connection);
    if (request.op === 'workspace.open') fake.reply(request, { channel: `channel-${connection}` }, connection);
  };
  const workspace = client.openWorkspace(session);
  disposals.push(() => workspace.close());
  workspace.connect();
  await vi.waitFor(() => expect(workspace.state).toBe('ready'));
  const pending = workspace.call('watch.start', {});
  fake.lose();
  await expect(pending).rejects.toMatchObject({ code: 'offline' });
  expect(workspace.state).toBe('offline');
  await client.connect();
  await vi.waitFor(() => expect(workspace.state).toBe('ready'));
  expect(fake.requests.filter(request => request.op === 'workspace.open')).toHaveLength(2);
  expect(fake.requests.filter(request => request.op === 'workspace.send')).toHaveLength(1);
});

it('reports unsupported without opening a channel on an older daemon', async () => {
  const { client, fake } = await fixture(false);
  const workspace = client.openWorkspace(session);
  disposals.push(() => workspace.close());
  workspace.connect();
  await vi.waitFor(() => expect(workspace.state).toBe('unsupported'));
  expect(fake.requests.map(request => request.op)).toEqual(['hello']);
});

it('routes a session on another device to its stored wire with the caller access and host capabilities', async () => {
  const { client, fake } = await fixture();
  fake.onSend = request => fake.frame({ v: 1, re: request.id, outcome: 'rejected', error: { code: 'not_found', message: 'Not found.', retryable: false } });
  const capabilities = { ...host.capabilities, workspace: { access: 'view', views: ['files', 'changes'] } } satisfies typeof host.capabilities;
  const storedOpen = { ...opened(), host: { ...host, capabilities } };
  const closed = vi.fn();
  const workspaceTransport = vi.fn(({ access }: DatabaseWorkspaceOptions): WorkspaceTransport => {
    let deliver: Parameters<WorkspaceTransport['connect']>[0];
    return {
      connect(handlers, signal) {
        deliver = handlers;
        signal.addEventListener('abort', closed, { once: true });
        handlers.state(access === capabilities.workspace.access ? 'ready' : 'denied');
      },
      send(request) {
        deliver.frame({ type: 'response', re: request.id, method: 'files.read', outcome: 'accepted', result: { kind: 'missing' } });
      },
    };
  });
  const wire = Object.assign(new FakeWire(), { workspaceTransport });
  wire.open.mockResolvedValue(storedOpen);
  wire.rowsAfter.mockResolvedValue({ ...storedOpen, rows: [], more: false });
  const stored = new StoredSessions(() => wire);
  disposals.push(() => stored.close());
  const routed = new RoutedSessions(client, stored);
  expect(await routed.attach(session)).toMatchObject({ outcome: 'accepted' });
  expect(routed.readAttachment(session)?.stored?.host?.workspace).toEqual(capabilities.workspace);
  const view = routed.openWorkspace(session);
  const control = routed.openWorkspace(session, 'control');
  view.connect();
  control.connect();
  expect(view).toBeInstanceOf(WorkspaceClient);
  await expect(view.call('files.read', { path: 'example.txt' })).resolves.toEqual({ kind: 'missing' });
  expect(control.state).toBe('denied');
  expect(workspaceTransport.mock.calls).toEqual([[{ session, capabilities, access: 'view' }], [{ session, capabilities, access: 'control' }]]);
  expect(fake.requests.map(request => request.op)).toEqual(['hello', 'attach']);
  await routed.detach(session);
  expect(view.state).toBe('offline');
  expect(closed).toHaveBeenCalledTimes(2);
});

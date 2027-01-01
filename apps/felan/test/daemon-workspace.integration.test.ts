import { execFile } from 'node:child_process';
import { EventEmitter, once } from 'node:events';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';
import type { SupabaseClientOptions } from '@supabase/supabase-js';
import { DatabaseWire, WorkspaceClient, type DatabaseWireClient } from '@felan-ai/session-client';
import {
  CLIENT_API_PATHS, CLIENT_DATABASE_FUNCTIONS, parseClientCommandRequest, WORKSPACE_LIMITS, WORKSPACE_STREAM_PATHS, workspaceTopic,
  type ClientCommandOutcomes, type HostRegistration,
} from '@felan-ai/session-protocol';
import { afterEach, expect, it, vi } from 'vitest';
import { listenBrowserStream } from '../../../packages/agent-core/test/fixtures/browser-stream.js';
import { reportWorkspaceBrowserPort } from '../../daemon/src/daemon/provider.js';
import { SessionServer } from '../../daemon/src/daemon/server.js';
import { RemoteConnector, type ConnectorPlatform } from '../../daemon/src/remote/connector.js';
import { PlatformClient, type ClaimedCommand } from '../../daemon/src/remote/platform.js';
import type { HostTokenInfo } from '../../daemon/src/remote/token.js';
import { TestHostConfiguration } from '../../daemon/test/fixtures/host-services.js';
import { serverFixture, startedSession } from '../../daemon/test/fixtures/server.js';
import { SessionClient } from '../src/client/client.js';
import { StoredConnection } from '../src/client/stored-connection.js';
import { localConnector, type ClientTransport } from '../src/client/transport.js';
import { WorkspaceRealtimeHub } from './fixtures/workspace-realtime-hub.js';

const cleanups: (() => void | Promise<void>)[] = [];
afterEach(async () => {
  const errors: unknown[] = [];
  for (const close of cleanups.splice(0).reverse()) {
    try { await close(); } catch (error) { errors.push(error); }
  }
  if (errors.length) throw new AggregateError(errors, 'Workspace fixture cleanup failed.');
});

const exec = promisify(execFile);
const waitFor = { timeout: 10_000 };
const frame = JSON.stringify({ type: 'frame', data: '/9j/', metadata: { deviceWidth: 640, deviceHeight: 480 } });
const host = '019a0000-0000-7000-8000-000000000001';
const viewer = '019a0000-0000-7000-8000-000000000002';
const origin = 'https://platform.example.test';

async function fixture() {
  const f = await serverFixture();
  cleanups.push(f.dispose);
  const server = new SessionServer({ registry: f.registry, models: f.root.runtime.session.modelRuntime, version: 'fixture',
    configuration: new TestHostConfiguration({ definitions: [], assertCurrent: () => f.registry.assertAdmission() }) });
  cleanups.push(async () => { server.close(); await server.settleCommands(); });
  await server.start();
  const git = async (...args: string[]) => (await exec('git', args, { cwd: f.cwd, timeout: 10_000 })).stdout;
  await git('init', '--quiet');
  await git('config', 'user.name', 'Workspace test');
  await git('config', 'user.email', 'workspace@example.test');
  await git('config', 'core.autocrlf', 'false');
  const file = join(f.cwd, 'note.txt');
  await writeFile(file, 'original\n');
  await git('add', 'note.txt');
  await git('commit', '--quiet', '-m', 'Initial note');
  const browser = await listenBrowserStream(frame);
  cleanups.push(browser.close);
  const session = f.root.sessionId;
  reportWorkspaceBrowserPort(f.root.agentRuntime, session, browser.port);
  cleanups.push(() => reportWorkspaceBrowserPort(f.root.agentRuntime, session));
  return { ...f, server, git, file, browser, session };
}

type Fixture = Awaited<ReturnType<typeof fixture>>;

async function localWorkspace(f: Fixture) {
  const target = { kind: 'isolated', directory: f.directory, namespaceId: f.owner.target.namespaceId, storeRoots: f.owner.target.rootSet } as const;
  const connect = localConnector(f.owner.target);
  const connections: ClientTransport[] = [];
  const client = new SessionClient({ target, kind: 'headless', clientVersion: 'fixture', reconnectDelayMs: 1,
    connector: async receiver => {
      const transport = await connect(receiver);
      connections.push(transport);
      return transport;
    } });
  cleanups.push(() => client.close());
  await client.connect();
  return {
    workspace: client.openWorkspace(f.session),
    disconnect: () => connections[0]!.close(),
    reconnected: () => expect(connections).toHaveLength(2),
  };
}

async function remoteWorkspace(f: Fixture, separateProject = false) {
  startedSession(f.root);
  const mainHub = new WorkspaceRealtimeHub();
  const endpoint = separateProject ? { url: 'https://streams.example.test', key: 'stream-public-key' } : undefined;
  const hub = endpoint ? new WorkspaceRealtimeHub() : mainHub;
  const pending = new Map<string, ClaimedCommand>();
  const completed = new Map<string, ClientCommandOutcomes['commands'][number]>();
  const topics: string[] = [];
  const hostStreamRequests: string[] = [];
  const viewerStreamAuth: string[] = [];
  const timing = { refreshAt: Date.now() + 300_000, expiresAt: Date.now() + 600_000 };
  const info: HostTokenInfo = { ...timing, host: { id: host, teamId: viewer, userId: viewer },
    supabase: { url: 'https://database.example.test', publishableKey: 'database-public-key' } };
  const hostToken = 'host-database-token';
  const viewerAccountToken = 'viewer-account-token';
  const streamToken = (side: 'host' | 'viewer', topic: string) => `${side}-stream-token:${topic}`;

  const relayClient = (side: 'host' | 'viewer', url: string, key: string, options: SupabaseClientOptions<'public'>) => {
    const streamProject = endpoint?.url === url ? endpoint : undefined;
    expect([url, key]).toEqual(streamProject ? [streamProject.url, streamProject.key] : [info.supabase.url, info.supabase.publishableKey]);
    const relay = (streamProject ? hub : mainHub).client(side);
    type Channel = ReturnType<typeof relay.channel>;
    const channels = new Set<Channel>();
    let token: string | undefined;
    return {
      channel(topic: string) {
        expect(Boolean(streamProject)).toBe(Boolean(endpoint && topic.startsWith('workspace:')));
        if (streamProject) expect(token).toBe(streamToken(side, topic));
        const channel = relay.channel(topic);
        channels.add(channel);
        return channel;
      },
      removeChannel(channel: Channel) { channels.delete(channel); return relay.removeChannel(channel); },
      realtime: {
        async setAuth(next: string) {
          if (streamProject && side === 'viewer') {
            expect(await options.accessToken?.()).toBe(next);
            viewerStreamAuth.push(next);
          }
          token = next;
        },
        disconnect() {
          for (const channel of channels) void relay.removeChannel(channel);
          channels.clear();
        },
      },
    };
  };

  const fetcher: typeof fetch = async (url, request) => {
    if (request?.method !== 'POST' || typeof request.body !== 'string') throw new Error('Expected a workspace POST request.');
    const authorization = new Headers(request.headers).get('authorization');
    if (endpoint && String(url) === `${origin}${WORKSPACE_STREAM_PATHS.hostToken}`) {
      expect(authorization).toBe(`Bearer ${hostToken}`);
      const { channel } = JSON.parse(request.body) as { channel: string };
      const topic = workspaceTopic(channel);
      expect(topics).toContain(topic);
      hostStreamRequests.push(topic);
      return Response.json({ ...endpoint, token: streamToken('host', topic), expiresAt: timing.expiresAt });
    }
    if (endpoint && String(url) === `${origin}${WORKSPACE_STREAM_PATHS.viewerToken}`) {
      expect(authorization).toBe(`Bearer ${viewerAccountToken}`);
      const { channel } = JSON.parse(request.body) as { channel: string };
      const topic = workspaceTopic(channel);
      expect(topics).toContain(topic);
      return Response.json({ token: `${streamToken('viewer', topic)}:renewed`, expiresAt: timing.expiresAt });
    }
    expect(String(url)).toBe(`${origin}${CLIENT_API_PATHS.commands}`);
    expect(authorization).toBe(`Bearer ${viewerAccountToken}`);
    const { id, command } = parseClientCommandRequest(JSON.parse(request.body));
    if (command.op !== 'workspace.open' || command.session !== f.session) throw new Error('Expected a workspace.open for the fixture session.');
    const expiresAt = Date.now() + 60_000;
    const topic = workspaceTopic(id);
    // Give the viewer a token already inside the renewal window so the test exercises rotation without waiting for it.
    const accepted = endpoint ? { ...endpoint, token: streamToken('viewer', topic), expiresAt } : undefined;
    pending.set(id, { id, command: endpoint ? { ...command, params: { ...command.params, stream: endpoint } } : command,
      requester: viewer, expiresAt, state: 'claimed' });
    topics.push(topic);
    mainHub.notifyCommand(host, id);
    return Response.json({ id, state: 'pending', expiresAt, ...(accepted ? { stream: accepted } : {}) }, { status: 202 });
  };

  const source = { token: async () => hostToken, cachedToken: () => hostToken, current: () => info, onChange: () => () => {},
    stop: () => {}, invalidate: () => {} };
  const hostPlatform = await PlatformClient.connect(source, { apiUrl: origin, fetch: fetcher, clientFactory: (url, key, options) => ({
    ...relayClient('host', url, key, options),
    async rpc(name) { throw new Error(`Unexpected host RPC ${name}.`); },
  }) });
  const closeHost = () => hostPlatform.close();
  cleanups.push(closeHost);
  let registration: HostRegistration | undefined;
  const platform: ConnectorPlatform = {
    realtime: hostPlatform.realtime, close: closeHost, register: async value => { registration = value; }, heartbeat: async () => {},
    publish: async (_session, events) => events.at(-1)?.seq ?? 0, publishTasks: async () => {},
    claim: async () => [...pending.values()],
    complete: async (id, outcome) => {
      const row = pending.get(id);
      if (!row) throw new Error('The completed command was not submitted.');
      pending.delete(id);
      completed.set(id, { id, session: f.session, op: row.command.op, state: 'completed', outcome });
    },
  };
  const connector = new RemoteConnector({ database: f.store.database, registry: f.registry, owner: f.owner, server: f.server, apiUrl: origin,
    secretStorage: { read: async () => 'fln_pat_fixture', write: async () => {}, remove: async () => {} },
    tokenSource: () => source,
    connect: async () => platform,
  });
  connector.store.setWorkspaceAccess('control');
  connector.start();
  cleanups.push(() => connector.stop());
  await vi.waitFor(() => expect(connector.status()).toMatchObject({ state: 'connected', workspaceAccess: 'control' }), waitFor);
  connector.setShared(f.session, true);
  const capabilities = registration?.capabilities;
  expect(capabilities?.workspace).toEqual({ access: 'control', views: ['files', 'changes', 'terminal', 'browser'] });
  if (!capabilities) throw new Error('The daemon did not register its capabilities.');

  const rpc: DatabaseWireClient['rpc'] = async (name, args) => {
    if (name !== CLIENT_DATABASE_FUNCTIONS.outcomes || !('p_ids' in args)) throw new Error(`Unexpected client RPC ${name}.`);
    const commands = args.p_ids.flatMap(id => completed.get(id) ?? []);
    return { data: { commands }, error: null };
  };
  const user = { id: viewer };
  const account = {
    current: async () => ({ apiUrl: origin, user }),
    accessToken: async () => viewerAccountToken,
    databaseToken: async () => ({ token: 'viewer-database-token', user, supabase: info.supabase, ...timing }),
  };
  const connection = new StoredConnection(account, { fetch: fetcher, clientFactory: (url, key, options) => ({
    ...relayClient('viewer', url, key, options), rpc,
  }) });
  cleanups.push(() => connection.close());
  const wire = await connection.connect();
  if (!(wire instanceof DatabaseWire)) throw new Error('The stored connection did not expose a database wire.');
  const workspace = new WorkspaceClient(wire.workspaceTransport({ session: f.session, capabilities, access: 'control' }));
  const checkViewerRenewals = async () => {
    if (!endpoint) return;
    await vi.waitFor(() => expect(viewerStreamAuth).toEqual(topics.flatMap(topic => {
      const token = streamToken('viewer', topic);
      return [token, `${token}:renewed`];
    })), waitFor);
  };
  return {
    workspace, hub,
    topic: () => topics.at(-1)!,
    disconnect: async () => {
      await checkViewerRenewals();
      hub.disconnectHost(topics[0]!);
    },
    reconnected: async () => {
      expect(topics).toHaveLength(2);
      expect(topics[1]).not.toBe(topics[0]);
      expect(hub.roles(topics[0]!)).toEqual([]);
      expect(hub.roles(topics[1]!)).toEqual(['host', 'viewer']);
      if (endpoint) {
        expect(hostStreamRequests).toEqual(topics);
        expect(mainHub.messages).toEqual([]);
      }
      await checkViewerRenewals();
    },
  };
}

it.each(['socket', 'Realtime', 'a separate Realtime project'] as const)('drives all four workspace views over %s and reattaches to the same terminal', async transport => {
  const f = await fixture();
  const remote = transport === 'socket' ? undefined : await remoteWorkspace(f, transport === 'a separate Realtime project');
  const connection = remote ?? await localWorkspace(f);
  const { workspace } = connection;
  cleanups.push(() => workspace.close());
  workspace.connect();
  await vi.waitFor(() => expect(workspace.state).toBe('ready'), waitFor);

  await expect(workspace.call('files.list', { path: '.' })).resolves.toMatchObject({ available: true,
    entries: expect.arrayContaining([{ name: 'note.txt', path: 'note.txt', type: 'file' }]) });
  if (remote) {
    const topic = remote.topic();
    expect(remote.hub.roles(topic)).toEqual(['host', 'viewer']);
    await vi.waitFor(() => {
      expect(remote.hub.messages.filter(message => message.type === 'ack')).toEqual(expect.arrayContaining([
        { topic, side: 'host', type: 'ack', sequence: 1 }, { topic, side: 'viewer', type: 'ack', sequence: 1 },
      ]));
    }, waitFor);
  }
  await expect(workspace.call('files.read', { path: 'note.txt' })).resolves.toMatchObject({ kind: 'text', content: 'original\n' });

  await writeFile(f.file, 'edited\n');
  await expect(workspace.call('git.status', {})).resolves.toMatchObject({ repository: true,
    changes: [{ path: 'note.txt', status: 'modified', staged: false }] });
  await expect(workspace.call('git.diff', { path: 'note.txt', staged: false })).resolves.toMatchObject({
    original: { kind: 'text', content: 'original\n' }, modified: { kind: 'text', content: 'edited\n' },
  });
  await workspace.call('git.action', { type: 'stage', paths: ['note.txt'] });
  await expect(workspace.call('git.status', {})).resolves.toMatchObject({ repository: true,
    changes: [{ path: 'note.txt', status: 'modified', staged: true }] });
  await workspace.call('git.action', { type: 'commit', message: 'Edit note through workspace' });
  await expect(workspace.call('git.status', {})).resolves.toMatchObject({ repository: true, changes: [] });
  expect((await f.git('log', '-1', '--format=%s')).trim()).toBe('Edit note through workspace');
  expect(await f.git('show', 'HEAD:note.txt')).toBe('edited\n');

  const content = '0123456789\n'.repeat(Math.ceil(WORKSPACE_LIMITS.unacknowledgedBytes / 11));
  await writeFile(join(f.cwd, 'large.txt'), content);
  const read = await workspace.call('files.read', { path: 'large.txt' });
  expect(read.kind === 'text' && read.content === content).toBe(true);
  if (remote) {
    const parts = remote.hub.messages.filter(message => message.side === 'host' && message.type === 'part');
    expect(parts.length).toBeGreaterThan(2);
    const finalPart = parts.at(-1)!;
    await vi.waitFor(() => expect(remote.hub.messages).toContainEqual({ ...finalPart, side: 'viewer', type: 'ack' }), waitFor);
  }

  await expect(workspace.call('browser.status', {})).resolves.toBe('reported');
  const receivedFrame = vi.fn();
  cleanups.push(workspace.on('browser.event', receivedFrame));
  await workspace.call('browser.attach', { id: 'preview' });
  await vi.waitFor(() => expect(receivedFrame).toHaveBeenCalledWith({ id: 'preview', type: 'message', data: frame }), waitFor);
  expect(f.browser.urls).toEqual(['/?pacing=push&maxFps=12']);
  const click = ['mousePressed', 'mouseReleased'].map(eventType => JSON.stringify({
    type: 'input_mouse', eventType, button: 'left', x: 10, y: 20, clickCount: 1, modifiers: 0,
  }));
  for (const data of click) await workspace.call('browser.send', { id: 'preview', data });
  await vi.waitFor(() => expect(f.browser.received).toEqual(click), waitFor);
  await workspace.call('browser.detach', { id: 'preview' });

  const terminal = await workspace.call('terminal.open', { cols: 80, rows: 24 });
  const { id } = terminal;
  let output = '';
  cleanups.push(workspace.attachTerminal(id, chunk => { output += chunk.data; }));
  await workspace.call('terminal.resize', { id, cols: 101, rows: 37 });
  await workspace.call('terminal.write', { id, data: `node -p "process.stdout.rows + ' ' + process.stdout.columns + ' workspace_before_' + 42"\r` });
  await vi.waitFor(() => expect(output).toContain('37 101 workspace_before_42'), waitFor);

  const states = vi.fn();
  cleanups.push(workspace.onState(states));
  await connection.disconnect();
  await vi.waitFor(() => expect(states).toHaveBeenCalledWith('offline'), waitFor);
  await vi.waitFor(() => expect(workspace.state).toBe('ready'), waitFor);
  await connection.reconnected();
  await expect(workspace.call('terminal.list', {})).resolves.toEqual([terminal]);
  await expect(workspace.call('terminal.read', { id })).resolves.toMatchObject({ id, output: expect.stringContaining('37 101 workspace_before_42') });
  await workspace.call('terminal.write', { id, data: `node -p "'workspace_after_' + 42"\r` });
  await vi.waitFor(() => expect(output).toContain('workspace_after_42'), waitFor);
  expect(output.match(/workspace_before_42/gu)).toHaveLength(1);
  await workspace.call('terminal.close', { id });
}, 60_000);

it.runIf(process.platform === 'darwin')('adds at most 10 ms median keystroke echo over the Realtime relay', async () => {
  const f = await fixture();
  const probe = 'workspace-echo.cjs';
  const ready = '\x1e';
  await writeFile(join(f.cwd, probe), `process.stdin.setRawMode(true);
process.stdin.on('data', data => process.stdout.write(data));
process.stdout.write(String.fromCharCode(${ready.charCodeAt(0)}));
`);

  const measure = async (workspace: WorkspaceClient) => {
    workspace.connect();
    try {
      await vi.waitFor(() => expect(workspace.state).toBe('ready'), waitFor);
      const { id } = await workspace.call('terminal.open', { cols: 80, rows: 24 });
      const echo = async (input: string, expected: string) => {
        const events = new EventEmitter<{ echo: [number] }>();
        const unsubscribe = workspace.on('terminal.data', chunk => {
          if (chunk.id === id && chunk.data.endsWith(expected)) events.emit('echo', performance.now());
        });
        try {
          const received = once(events, 'echo', { signal: AbortSignal.timeout(waitFor.timeout) }) as Promise<[number]>;
          const start = performance.now();
          const [[end]] = await Promise.all([received, workspace.call('terminal.write', { id, data: input })]);
          return end - start;
        } finally { unsubscribe(); }
      };
      await echo(`exec node ${probe}\r`, ready);
      const samples: number[] = [];
      for (const key of 'abcdefghijklmnopqrstu') {
        // Sample interactive typing below the sustained rate limit, not a bulk paste.
        await delay(200);
        samples.push(await echo(key, key));
      }
      await workspace.call('terminal.close', { id });
      return samples.sort((a, b) => a - b)[Math.floor(samples.length / 2)]!;
    } finally { workspace.close(); }
  };

  const socketEchoMedianMs = await measure((await localWorkspace(f)).workspace);
  const realtimeEchoMedianMs = await measure((await remoteWorkspace(f)).workspace);
  const echoMedianGapMs = realtimeEchoMedianMs - socketEchoMedianMs;
  console.log(JSON.stringify({ socketEchoMedianMs, realtimeEchoMedianMs, echoMedianGapMs }));
  expect(echoMedianGapMs).toBeLessThanOrEqual(10);
}, 60_000);

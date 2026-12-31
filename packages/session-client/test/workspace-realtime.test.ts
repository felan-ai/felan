import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  CLIENT_API_PATHS, CLIENT_DATABASE_FUNCTIONS, PROTOCOL_VERSION, WORKSPACE_LIMITS, WORKSPACE_REALTIME_EVENTS, WORKSPACE_STREAM_PATHS, WorkspaceFrameDecoder,
  encodeWorkspaceFrame, workspaceTopic, type ClientCommandRequest, type HostCapabilities, type WorkspaceFrame, type WorkspaceMessage,
  type WorkspaceRequest, type WorkspaceResponse, type WorkspaceStreamConnection,
} from '@felan-ai/session-protocol';
import {
  DatabaseWire, WorkspaceClient, type DatabaseWireChannel, type DatabaseWireClient, type DatabaseWorkspaceOptions,
  type SessionClock, type WorkspaceState, type WorkspaceStreamRealtimeConnection,
} from '../src/index.js';

const session = '0199e6a4-8c1a-7c3e-9b1d-2f4a5b6c7d8e';
const streamEndpoint = { url: 'https://streams.example.test', key: 'stream-key' };
const origin = 'https://app.example.test';
const capabilities: HostCapabilities = { operations: [], interactionKinds: [], workspace: { access: 'control', views: ['files', 'terminal'] } };
const clock: SessionClock = { now: () => Date.now(), setTimeout(callback, ms) {
  const timer = setTimeout(callback, ms);
  return () => clearTimeout(timer);
} };
const tick = (ms = 0) => vi.advanceTimersByTimeAsync(ms);

class FakeChannel implements DatabaseWireChannel {
  state = 'joining';
  #connected = true;
  #present = false;
  #status?: (status: string, error?: Error) => void;
  #sync?: () => void;
  #broadcast = new Map<string, (value: unknown) => void>();
  #hostSequence = 1;
  readonly socket = { isConnected: () => this.#connected };
  readonly track = vi.fn(async (_payload: Record<string, unknown>) => 'ok');
  readonly untrack = vi.fn(async () => 'ok');
  readonly send = vi.fn(async (_args: { type: 'broadcast'; event: string; payload: WorkspaceMessage }) => 'ok');

  on(type: 'broadcast' | 'presence', { event }: { event: string }, callback: (value?: unknown) => void) {
    if (type === 'presence') this.#sync = callback;
    else this.#broadcast.set(event, callback);
  }
  subscribe(callback: (status: string, error?: Error) => void) { this.#status = callback; }
  presenceState() { return this.#present ? { host: [{ role: 'host' }] } : { viewer: [{ role: 'viewer' }] }; }
  presence(present: boolean) { this.#present = present; this.#sync?.(); }
  subscribed() { this.state = 'joined'; this.#status?.('SUBSCRIBED'); }
  lost() { this.disconnectSocket(); this.#status?.('CHANNEL_ERROR'); }
  denied() { this.#status?.('CHANNEL_ERROR', new Error('You are not authorized. Unauthorized')); }
  disconnectSocket() { this.state = 'closed'; this.#connected = false; }
  deliver(payload: WorkspaceMessage) { this.#broadcast.get(WORKSPACE_REALTIME_EVENTS.host)?.({ payload }); }
  host(frame: WorkspaceFrame) {
    const messages = encodeWorkspaceFrame(frame, this.#hostSequence);
    this.#hostSequence += messages.length;
    for (const message of messages) this.deliver(message);
    return messages;
  }
  requests(): WorkspaceRequest[] {
    const decoder = new WorkspaceFrameDecoder();
    return this.packets().flatMap(payload => {
      const decoded = decoder.push(payload);
      return decoded.type === 'data' && decoded.frame?.type === 'request' ? [decoded.frame] : [];
    });
  }
  packets(): WorkspaceMessage[] { return this.send.mock.calls.map(([{ payload }]) => payload); }
}

function fakeStreamConnection() {
  const channel = new FakeChannel();
  return {
    channel: vi.fn((_topic: string, _options: Parameters<DatabaseWireClient['channel']>[1]) => channel),
    removeChannel: vi.fn(async () => 'ok'),
    realtime: { setAuth: vi.fn(async (_token: string) => {}) },
    close: vi.fn(() => channel.disconnectSocket()),
  } satisfies WorkspaceStreamRealtimeConnection;
}

function make(overrides: Partial<DatabaseWorkspaceOptions> = {}, project?: 'configured' | 'unsupported') {
  const channels: FakeChannel[] = [];
  const submitted: ClientCommandRequest[] = [];
  const connections: ReturnType<typeof fakeStreamConnection>[] = [];
  const createConnection = vi.fn((_stream: WorkspaceStreamConnection, _signal: AbortSignal) => {
    const connection = fakeStreamConnection();
    connections.push(connection);
    return connection;
  });
  const renewToken = vi.fn(async () => Response.json({ token: 'renewed-stream-token', expiresAt: Date.now() + 600_000 }));
  const outcomes = vi.fn((id: string): unknown => ({ commands: [{ id, session, op: 'workspace.open', state: 'completed',
    outcome: { v: PROTOCOL_VERSION, re: id, outcome: 'accepted', result: { channel: id } },
  }] }));
  const database = {
    async rpc(name: string, params: Record<string, unknown>) {
      expect(name).toBe(CLIENT_DATABASE_FUNCTIONS.outcomes);
      return { data: outcomes((params.p_ids as string[])[0]!), error: null };
    },
    channel: vi.fn((_topic: string, _options: Parameters<DatabaseWireClient['channel']>[1]) => {
      const channel = new FakeChannel();
      channels.push(channel);
      return channel;
    }),
    removeChannel: vi.fn(async (_channel: FakeChannel) => 'ok'),
    realtime: { setAuth: vi.fn(async (_token: string) => {}) },
  } satisfies DatabaseWireClient<FakeChannel>;
  const fetch = vi.fn<typeof globalThis.fetch>(async (url, init) => {
    expect(init).toMatchObject({ method: 'POST' });
    if (url === `${origin}${WORKSPACE_STREAM_PATHS.viewerToken}`) return renewToken();
    expect(url).toBe(`${origin}${CLIENT_API_PATHS.commands}`);
    const request = JSON.parse(String(init?.body)) as ClientCommandRequest;
    submitted.push(request);
    return Response.json({ id: request.id, state: 'pending', expiresAt: Date.now() + 60_000,
      ...(project ? { stream: { ...streamEndpoint, token: `stream-token-${submitted.length}`, expiresAt: Date.now() + 600_000 } } : {}),
    });
  });
  const databaseToken = vi.fn(async (_options?: { force?: boolean }) => ({
    token: 'test-database-token', refreshAt: 10_000, expiresAt: (project ? Date.now() : 0) + 110_000,
  }));
  const wire: DatabaseWire<FakeChannel> = new DatabaseWire({
    database, api: { origin, fetch }, tokens: { databaseToken, accessToken: async () => 'test-api-token' }, clock,
    retry: { baseMs: 20, capMs: 100, random: () => 1 },
    ...(project === 'configured' ? { workspaceStream: { createConnection, renew: (id, signal) => wire.renewWorkspaceStreamToken(id, signal) } } : {}),
  });
  const client = new WorkspaceClient(wire.workspaceTransport({ session, capabilities, access: 'control', ...overrides }), { clock });
  const states: WorkspaceState[] = [];
  client.onState(state => states.push(state));
  async function ready(index = 0): Promise<FakeChannel> {
    const channel = channels[index]!;
    channel.subscribed();
    channel.presence(true);
    await tick();
    expect(client.state).toBe('ready');
    return channel;
  }
  return { client, database, databaseToken, channels, submitted, outcomes, fetch, states, ready, createConnection, connections, renewToken };
}

const respond = (channel: FakeChannel, frame: Omit<Extract<WorkspaceResponse<'terminal.read'>, { outcome: 'accepted' }>, 'type' | 'outcome'>) =>
  channel.host({ type: 'response', outcome: 'accepted', ...frame });

beforeEach(() => vi.useFakeTimers({ now: 0 }));
afterEach(() => vi.useRealTimers());

describe('workspace over the database wire', () => {
  it('uses the command ID as the private topic and waits for both host presence and acceptance before calls', async () => {
    const { client, database, channels, states, submitted } = make();
    client.connect();
    await tick();
    const { id } = submitted[0]!;
    expect(submitted).toEqual([{ id, command: { op: 'workspace.open', session, params: { access: 'control' } } }]);
    expect(database.channel).toHaveBeenCalledWith(workspaceTopic(id), { config: {
      private: true, presence: { key: expect.any(String), enabled: true }, broadcast: { self: false, ack: false },
    } });
    expect(database.realtime.setAuth).toHaveBeenCalledWith('test-database-token');
    expect(database.realtime.setAuth.mock.invocationCallOrder[0]).toBeLessThan(database.channel.mock.invocationCallOrder[0]!);
    const channel = channels[0]!;
    channel.subscribed();
    await tick(1_000);
    await expect(client.call('files.list', { path: '.' })).rejects.toMatchObject({ code: 'connecting', retryable: true });
    expect(channel.send).not.toHaveBeenCalled();
    expect(channel.track).toHaveBeenCalledWith({ role: 'viewer' });
    channel.presence(true);
    expect(states).toEqual(['connecting', 'ready']);
    const result = client.call('files.list', { path: '.' });
    const [request] = channel.requests();
    expect(request).toMatchObject({ method: 'files.list', params: { path: '.' } });
    channel.host({ type: 'response', re: request!.id, method: 'files.list', outcome: 'accepted', result: { available: true, entries: [] } });
    await expect(result).resolves.toEqual({ available: true, entries: [] });
    client.close();
    await tick();
    expect(database.removeChannel).toHaveBeenCalledWith(channel);
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each([403, 404])('renews on the stream project and opens a new channel after HTTP %i', async status => {
    const { client, database, createConnection, connections, fetch, renewToken, submitted } = make({}, 'configured');
    client.connect();
    await tick();
    const { id } = submitted[0]!;
    const connection = connections[0]!;
    expect(createConnection).toHaveBeenCalledWith({ ...streamEndpoint, token: 'stream-token-1', expiresAt: 600_000 }, expect.any(AbortSignal));
    expect(connection.channel).toHaveBeenCalledWith(workspaceTopic(id), expect.objectContaining({ config: expect.objectContaining({ private: true }) }));
    expect(connection.realtime.setAuth).toHaveBeenCalledWith('stream-token-1');
    expect(connection.realtime.setAuth.mock.invocationCallOrder[0]).toBeLessThan(connection.channel.mock.invocationCallOrder[0]!);
    const channel = connection.channel.mock.results[0]!.value;
    channel.subscribed();
    channel.presence(true);
    await tick();
    expect(client.state).toBe('ready');

    await tick(479_999);
    expect(renewToken).not.toHaveBeenCalled();
    await tick(1);
    expect(renewToken).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenLastCalledWith(`${origin}${WORKSPACE_STREAM_PATHS.viewerToken}`, expect.objectContaining({
      method: 'POST', body: JSON.stringify({ channel: id }),
      headers: expect.objectContaining({ authorization: 'Bearer test-api-token' }),
    }));
    expect(connection.realtime.setAuth.mock.calls).toEqual([['stream-token-1'], ['renewed-stream-token']]);
    expect(connection.close).not.toHaveBeenCalled();

    renewToken.mockResolvedValueOnce(new Response(null, { status }));
    await tick(480_000);
    expect(client.state).toBe('denied');
    expect(connection.close).toHaveBeenCalledTimes(1);
    expect(channel.state).toBe('closed');
    await tick(20);
    expect(submitted).toHaveLength(2);
    expect(submitted[1]!.id).not.toBe(id);
    const next = connections[1]!;
    expect(next.channel.mock.calls[0]?.[0]).toBe(workspaceTopic(submitted[1]!.id));
    const newChannel = next.channel.mock.results[0]!.value;
    newChannel.subscribed();
    newChannel.presence(true);
    await tick();
    expect(client.state).toBe('ready');
    expect(database.channel).not.toHaveBeenCalled();
    expect(database.realtime.setAuth.mock.calls).toEqual([['test-database-token']]);
    client.close();
    expect(next.close).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('reports an unsupported stream project without joining the main project', async () => {
    const { client, database, createConnection } = make({}, 'unsupported');
    client.connect();
    await tick();
    expect(client.state).toBe('unsupported');
    expect(createConnection).not.toHaveBeenCalled();
    expect(database.channel).not.toHaveBeenCalled();
    client.close();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('does not open for calls when host presence arrives before the command outcome', async () => {
    const { client, channels, outcomes } = make();
    outcomes.mockReturnValueOnce({ commands: [] });
    client.connect();
    await tick();
    const channel = channels[0]!;
    channel.subscribed();
    channel.presence(true);
    await tick();
    expect(channel.track).toHaveBeenCalledWith({ role: 'viewer' });
    expect(client.state).toBe('connecting');
    await tick(1_000);
    expect(client.state).toBe('ready');
    client.close();
  });

  it('streams typed events and acknowledges small messages on the idle timer', async () => {
    const { client, ready } = make();
    const event = vi.fn();
    const off = client.on('watch.changed', event);
    client.connect();
    await tick();
    const channel = await ready();
    channel.host({ type: 'event', event: 'watch.changed', data: {} });
    off();
    channel.host({ type: 'event', event: 'watch.changed', data: {} });
    expect(event.mock.calls).toEqual([[{}]]);
    await tick(WORKSPACE_LIMITS.acknowledgementIdleMs - 1);
    expect(channel.send).not.toHaveBeenCalled();
    await tick(1);
    expect(channel.send).toHaveBeenCalledWith({ type: 'broadcast', event: WORKSPACE_REALTIME_EVENTS.client, payload: { type: 'ack', sequence: 2 } });
    client.close();
  });

  it('reassembles a large result from out-of-order parts and sends immediate acknowledgements', async () => {
    const { client, ready } = make();
    client.connect();
    await tick();
    const channel = await ready();
    const response = client.call('files.read', { path: 'file.txt' });
    const [request] = channel.requests();
    const result = { kind: 'text', content: 'abc🌍'.repeat(160_000), language: 'text' } as const;
    const messages = encodeWorkspaceFrame({ type: 'response', re: request!.id, method: 'files.read', outcome: 'accepted', result }, 1);
    expect(messages.length).toBeGreaterThan(2);
    for (const message of [...messages].reverse()) channel.deliver(message);
    await expect(response).resolves.toEqual(result);
    expect(channel.packets()).toContainEqual({ type: 'ack', sequence: messages.length });
    client.close();
  });

  it('holds a large outbound request at the send-window limit until the host acknowledges', async () => {
    const { client, ready } = make();
    client.connect();
    await tick();
    const channel = await ready();
    const paths = Array.from({ length: 350 }, (_, index) => `${index}/${'x'.repeat(2_900)}`);
    const result = client.call('files.resolve', { paths });
    await tick();
    expect(channel.packets().map(packet => [packet.type, packet.sequence])).toEqual([['part', 1], ['part', 2]]);
    channel.deliver({ type: 'ack', sequence: 2 });
    await tick();
    const [request] = channel.requests();
    expect(request).toMatchObject({ method: 'files.resolve', params: { paths } });
    channel.host({ type: 'response', re: request!.id, method: 'files.resolve', outcome: 'accepted', result: [] });
    await expect(result).resolves.toEqual([]);
    client.close();
  });

  it.each([
    { reason: 'a lost channel', lose: (channel: FakeChannel) => channel.lost() },
    { reason: 'a refused rejoin after 15 minutes', lose: (channel: FakeChannel) => channel.denied(), elapsed: 15 * 60_000 + 1 },
    { reason: 'host presence disappears', lose: (channel: FakeChannel) => channel.presence(false) },
  ])('opens a new topic after $reason and resumes a terminal without replaying output or requests', async ({ lose, elapsed }) => {
    const { client, database, databaseToken, ready, states, submitted } = make();
    const output = vi.fn();
    const detach = client.attachTerminal('terminal-1', output, { offset: 2 });
    client.connect();
    await tick();
    const first = await ready();
    const terminal = { id: 'terminal-1', session };
    const live = (offset: number, data: string): WorkspaceFrame => ({ type: 'event', event: 'terminal.data', data: { id: terminal.id, offset, data } });
    const [initialRead] = first.requests();
    expect(initialRead).toMatchObject({ method: 'terminal.read', params: { id: terminal.id } });
    respond(first, { re: initialRead!.id, method: 'terminal.read', result: { ...terminal, offset: 0, output: 'ab🌍c' } });
    await tick();
    first.host(live(5, 'def'));
    if (elapsed) {
      vi.setSystemTime(elapsed);
      databaseToken.mockResolvedValue({ token: 'test-refreshed-token', refreshAt: elapsed + 10_000, expiresAt: elapsed + 110_000 });
    }
    const failed = expect(client.call('terminal.write', { id: terminal.id, data: 'command' })).rejects.toMatchObject({ code: 'offline', retryable: true });
    lose(first);
    await failed;
    expect(client.state).toBe('offline');
    await tick(19);
    expect(submitted).toHaveLength(1);
    await tick(1);
    const second = await ready(1);
    expect(database.removeChannel).toHaveBeenCalledWith(first);
    expect(submitted.map(command => command.id)).toHaveLength(2);
    expect(submitted[1]!.id).not.toBe(submitted[0]!.id);
    expect(second.packets()[0]).toMatchObject({ sequence: 1, frame: { method: 'terminal.read', params: { id: terminal.id } } });
    const [replay] = second.requests();
    first.host(live(8, 'stale'));
    second.host(live(10, 'next'));
    respond(second, { re: replay!.id, method: 'terminal.read', result: { ...terminal, offset: 4, output: 'cdefgh' } });
    await tick();
    const [, catchup] = second.requests();
    expect(catchup).toMatchObject({ method: 'terminal.read' });
    respond(second, { re: catchup!.id, method: 'terminal.read', result: { ...terminal, offset: 4, output: 'cdefghnext' } });
    await tick();
    expect(output.mock.calls).toEqual(['🌍c', 'def', 'gh', 'next'].map((data, index) => [{ id: terminal.id, data, offset: [2, 5, 8, 10][index] }]));
    expect(states).toEqual(['connecting', 'ready', 'offline', 'connecting', 'ready']);
    detach();
    client.close();
  });

  it('resynchronises when the decoder reports a lost message', async () => {
    const { client, ready, submitted } = make();
    client.connect();
    await tick();
    const channel = await ready();
    const event = vi.fn();
    client.on('watch.changed', event);
    const failed = expect(client.call('watch.start', {})).rejects.toMatchObject({ retryable: true });
    channel.deliver({ type: 'frame', sequence: WORKSPACE_LIMITS.reorderMessages + 1, frame: { type: 'event', event: 'watch.changed', data: {} } });
    await failed;
    expect(event).not.toHaveBeenCalled();
    expect(client.state).toBe('offline');
    await tick(20);
    await ready(1);
    expect(submitted).toHaveLength(2);
    client.close();
  });

  it('does not send workspace content when the socket can no longer broadcast', async () => {
    const { client, ready } = make();
    client.connect();
    await tick();
    const channel = await ready();
    channel.disconnectSocket();
    await expect(client.call('terminal.write', { id: 'terminal-1', data: 'command' })).rejects.toMatchObject({ retryable: true });
    expect(channel.send).not.toHaveBeenCalled();
    expect(client.state).toBe('offline');
    client.close();
  });

  it('refreshes the database token while only the workspace topic is subscribed', async () => {
    const { client, ready, databaseToken, database } = make();
    client.connect();
    await tick();
    await ready();
    databaseToken.mockResolvedValue({ token: 'test-refreshed-token', refreshAt: 20_000, expiresAt: 120_000 });
    await tick(9_000);
    expect(databaseToken).toHaveBeenLastCalledWith({ force: true });
    expect(database.realtime.setAuth).toHaveBeenLastCalledWith('test-refreshed-token');
    client.close();
    await tick();
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each([
    ['unsupported', { operations: [], interactionKinds: [] }],
    ['access-off', { ...capabilities, workspace: { access: 'off', views: [] } }],
    ['denied', { ...capabilities, workspace: { access: 'view', views: ['files'] } }],
  ] satisfies [WorkspaceState, HostCapabilities][])('maps a capability refusal to %s without sending a command', async (state, host) => {
    const { client, fetch } = make({ capabilities: host });
    client.connect();
    expect(client.state).toBe(state);
    expect(fetch).not.toHaveBeenCalled();
    await expect(client.call('git.status', {})).rejects.toMatchObject({ code: state, retryable: false });
    client.close();
  });

  it.each([
    [409, 'host_offline', 'offline'], [409, 'not_shared', 'not-shared'], [403, 'forbidden', 'denied'],
    [426, 'unsupported_operation', 'unsupported'], [401, 'unauthorized', 'denied'],
  ])('maps API status %i and code %s to %s', async (status, code, state) => {
    const { client, fetch, database } = make();
    fetch.mockImplementation(async () => Response.json({ code, message: 'Refused' }, { status }));
    client.connect();
    await tick();
    expect(client.state).toBe(state);
    expect(database.channel).not.toHaveBeenCalled();
    const attempts = fetch.mock.calls.length;
    await tick(1_000);
    expect(fetch).toHaveBeenCalledTimes(attempts);
    client.close();
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each([
    ['forbidden', 'denied'], ['access_off', 'access-off'], ['not_shared', 'not-shared'],
    ['unsupported_operation', 'unsupported'], ['host_offline', 'offline'],
  ])('stops reconnecting after the new command returns %s and sets state to %s', async (code, state) => {
      const { client, outcomes, ready, submitted } = make();
      client.connect();
      await tick();
      const channel = await ready();
      outcomes.mockImplementation(id => ({ commands: [{ id, session, op: 'workspace.open', state: 'completed',
        outcome: { v: PROTOCOL_VERSION, re: id, outcome: 'rejected', error: { code, message: 'Refused', retryable: false } },
      }] }));
      channel.presence(false);
      await tick(20);
      expect(client.state).toBe(state);
      await tick(1_000);
      expect(submitted).toHaveLength(2);
      expect(client.state).toBe(state);
      client.close();
  });

  it('maps a private topic authorization failure to denied and does not retry', async () => {
    const { client, channels, submitted } = make();
    client.connect();
    await tick();
    channels[0]!.denied();
    expect(client.state).toBe('denied');
    await tick(1_000);
    expect(submitted).toHaveLength(1);
    client.close();
  });

  it('denies a command outcome that names a different topic', async () => {
    const { client, outcomes, database, submitted } = make();
    outcomes.mockImplementation(id => ({ commands: [{ id, session, op: 'workspace.open', state: 'completed',
      outcome: { v: PROTOCOL_VERSION, re: id, outcome: 'accepted', result: { channel: session } },
    }] }));
    client.connect();
    await tick();
    expect(client.state).toBe('denied');
    expect(database.channel).toHaveBeenCalledTimes(1);
    expect(database.channel.mock.calls[0]![0]).toBe(workspaceTopic(submitted[0]!.id));
    client.close();
  });
});

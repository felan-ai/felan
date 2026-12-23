import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  CLIENT_API_PATHS, CLIENT_DATABASE_FUNCTIONS, PROTOCOL_VERSION, ROW_SCHEMA_VERSION, clientSessionArchivePath,
  type ClientCommandAccepted, type ClientCommandRequest, type ClientOpenSession, type ClientStoredRow, type TextStreamEvent,
} from '@felan-ai/session-protocol';
import { DatabaseWire, type DatabaseWireChannel, type DatabaseWireOptions } from '../src/database-wire.js';
import { StoredWireError } from '../src/stored-wire.js';

const origin = 'https://app.example.test';
const session = '0199e6a4-8c1a-7c3e-9b1d-2f4a5b6c7d8e';
const otherSession = '0199e6a4-8c1a-7c3e-9b1d-2f4a5b6c7d8f';
const id = '0199e6a4-8c1a-7c3e-9b1d-2f4a5b6c7d90';
const access = 'synthetic-access-secret';
const token = { token: 'synthetic-database-secret', refreshAt: 10_000, expiresAt: 15_000 };
const renewed = { token: 'synthetic-renewed-secret', refreshAt: 20_000, expiresAt: 25_000 };
const row: ClientStoredRow = {
  session, schemaVersion: ROW_SCHEMA_VERSION, seq: 1, rev: 1, occurredAt: 10, change: { type: 'queue.updated', queue: [] },
};
const page = { rows: [row], more: false };
const opened: ClientOpenSession = {
  session: { session, title: 'Fix login', directory: 'felan', shared: true, state: 'open', runState: 'idle', lastSeq: 1, updatedAt: 10 },
  host: {
    id: '00000000-0000-0000-0000-000000000001', teamId: '00000000-0000-0000-0000-000000000002',
    status: 'online', kind: 'workstation', name: 'Test host', capabilities: { operations: ['prompt'], interactionKinds: [] },
  },
  page,
};
const command: ClientCommandRequest = { id, command: { op: 'cancel', session, params: {} } };
const accepted: ClientCommandAccepted = { id, state: 'pending', expiresAt: 42 };
const text: TextStreamEvent = {
  v: PROTOCOL_VERSION, session, stream: { id: 'stream', message: 'message', kind: 'assistant', offset: 0 }, text: 'hello',
};
const packet = { seq: 1, rows: [row] };
const outcome = { id, state: 'completed' };

class FakeChannel implements DatabaseWireChannel {
  #broadcasts = new Map<string, (message: unknown) => void>();
  #status?: (status: string, error?: Error) => void;
  readonly track = vi.fn<(payload: Record<string, never>) => Promise<string>>().mockResolvedValue('ok');
  readonly untrack = vi.fn<() => Promise<string>>().mockResolvedValue('ok');
  readonly subscribe = vi.fn((callback: (status: string, error?: Error) => void) => { this.#status = callback; return this; });

  on(_type: 'broadcast', { event }: { event: string }, callback: (message: unknown) => void) {
    this.#broadcasts.set(event, callback);
    return this;
  }

  status(status: string, error?: Error) { this.#status?.(status, error); }
  broadcast(event: string, payload: unknown) { this.#broadcasts.get(event)?.({ event, payload }); }
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(fulfill => { resolve = fulfill; });
  return { promise, resolve };
}

function handlers() { return { events: vi.fn(), outcome: vi.fn(), text: vi.fn(), status: vi.fn() }; }

function make(overrides: Partial<DatabaseWireOptions<FakeChannel>> = {}) {
  const active = new Map<string, FakeChannel>();
  const channels: FakeChannel[] = [];
  const remove = (channel: FakeChannel) => {
    for (const [topic, value] of active) if (value === channel) active.delete(topic);
    return Promise.resolve('ok');
  };
  const database = {
    rpc: vi.fn<(name: string, args: unknown) => Promise<{ data: unknown; error: unknown; status?: number }>>()
      .mockResolvedValue({ data: opened, error: null }),
    channel: vi.fn((topic: string, _options: Parameters<DatabaseWireOptions<FakeChannel>['database']['channel']>[1]) => {
      const current = active.get(topic);
      if (current) return current;
      const channel = new FakeChannel();
      active.set(topic, channel);
      channels.push(channel);
      return channel;
    }),
    removeChannel: vi.fn(remove),
    realtime: { setAuth: vi.fn<(token: string) => Promise<void>>().mockResolvedValue(undefined) },
  };
  const fetch = vi.fn<typeof globalThis.fetch>();
  const tokens = {
    databaseToken: vi.fn<DatabaseWireOptions['tokens']['databaseToken']>().mockResolvedValue(token),
    accessToken: vi.fn<DatabaseWireOptions['tokens']['accessToken']>().mockResolvedValue(access),
  };
  const wire = new DatabaseWire({
    database, api: { origin: `${origin}/`, fetch }, tokens,
    clock: { now: () => Date.now(), setTimeout: (callback, delay) => {
      const timer = setTimeout(callback, delay);
      return () => clearTimeout(timer);
    } },
    retry: { baseMs: 100, capMs: 400, random: () => 0.5 }, ...overrides,
  });
  return { wire, database, tokens, fetch, channels, active, remove };
}

const tick = (ms = 0) => vi.advanceTimersByTimeAsync(ms);

beforeEach(() => vi.useFakeTimers({ now: 0 }));
afterEach(() => vi.useRealTimers());

describe('database calls', () => {
  it('ends a database call that never answers and accepts the next one', async () => {
    const { wire, database } = make({ requestTimeoutMs: 1_000 });
    const reply = deferred<{ data: unknown; error: unknown }>();
    database.rpc.mockReturnValueOnce(reply.promise);
    const stuck = expect(wire.open(session, { limit: 50 })).rejects.toMatchObject({ code: 'unavailable' });
    await tick(999);
    expect(database.rpc).toHaveBeenCalledTimes(1);
    await tick(1);
    await stuck;
    await expect(wire.open(session, { limit: 50 })).resolves.toEqual(opened);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('settles a command with an unreadable outcome and keeps the other outcomes', async () => {
    const { wire, database } = make();
    const other = (n: number) => `${id.slice(0, -1)}${n}`;
    const accepted = { v: 1, re: other(3), outcome: 'accepted', result: { unknown: true } };
    const pending = { id: other(1), session, op: 'cancel', state: 'pending' };
    const completed = (command: string, outcome: unknown) => ({ id: command, session, op: 'prompt', state: 'completed', outcome });
    database.rpc.mockResolvedValueOnce({ data: { commands: [pending, completed(other(2), {}), completed(other(3), accepted), { id: 'broken' }] }, error: null });
    await expect(wire.outcomes([other(1), other(2), other(3)])).resolves.toEqual({ commands: [pending,
      completed(other(2), { v: 1, re: other(2), outcome: 'indeterminate', error: { code: 'indeterminate', message: 'The result was unreadable', retryable: false } }),
      completed(other(3), accepted),
    ] });
  });

  it('uses the protocol RPC names and argument types and parses each reply', async () => {
    const { wire, database, tokens } = make();
    const after = { session: opened.session, host: opened.host, ...page };
    const before = { ...page, archived: true };
    const outcomes = { commands: [{ id, session, op: 'cancel', state: 'pending' }] };
    for (const data of [opened, after, before, outcomes]) database.rpc.mockResolvedValueOnce({ data, error: null });
    await expect(wire.open(session.toUpperCase(), { limit: 50 })).resolves.toEqual(opened);
    await expect(wire.rowsAfter(session, 0, { limit: 40 })).resolves.toEqual(after);
    await expect(wire.rowsBefore(session, 2, { limit: 30 })).resolves.toEqual(before);
    await expect(wire.outcomes([id])).resolves.toEqual(outcomes);
    expect(database.rpc.mock.calls).toEqual([
      [CLIENT_DATABASE_FUNCTIONS.open, { p_session: session.toUpperCase(), p_limit: 50 }],
      [CLIENT_DATABASE_FUNCTIONS.rowsAfter, { p_session: session, p_after: 0, p_limit: 40 }],
      [CLIENT_DATABASE_FUNCTIONS.rowsBefore, { p_session: session, p_before: 2, p_limit: 30 }],
      [CLIENT_DATABASE_FUNCTIONS.outcomes, { p_ids: [id] }],
    ]);
    expect(tokens.databaseToken).toHaveBeenCalledTimes(4);
    expect(database.realtime.setAuth.mock.calls).toEqual([[token.token]]);
    expect(database.realtime.setAuth.mock.invocationCallOrder[0]).toBeLessThan(database.rpc.mock.invocationCallOrder[0]!);
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each([
    ['PT400', 400, 'invalid_request'], ['PT401', 401, 'unauthorized'], ['PT403', 403, 'forbidden'],
    ['PT404', 404, 'not_found'], ['PT410', 410, 'not_found'], ['PT409', 409, 'conflict'],
    ['PT426', 426, 'unsupported'], ['PT429', 429, 'rate_limited'], ['PT500', 500, 'unavailable'],
    ['PT418', 404, 'unavailable'], ['PGRST202', 400, 'unsupported'], [null, 404, 'unsupported'],
    ['PGRST301', undefined, 'unauthorized'], ['PGRST302', undefined, 'unauthorized'], ['PGRST303', undefined, 'unauthorized'],
    [null, 401, 'unauthorized'], [null, 503, 'unavailable'], ['PGRST301', 502, 'unavailable'], ['PGRST000', 400, 'unavailable'],
  ] as const)('maps database error %s with status %s to %s', async (code, status, expected) => {
    const { wire, database, tokens } = make();
    database.rpc.mockResolvedValue({ data: null, error: code === null ? null : { code, message: token.token }, ...(status === undefined ? {} : { status }) });
    await expect(wire.open(session, { limit: 50 })).rejects.toEqual(new StoredWireError(expected));
    expect(tokens.databaseToken.mock.calls).toEqual(expected === 'unauthorized' ? [[undefined], [{ force: true }]] : [[undefined]]);
    expect(database.rpc).toHaveBeenCalledTimes(expected === 'unauthorized' ? 2 : 1);
  });

  it('sets the new token and repeats the same call once after a JWT error', async () => {
    const { wire, database, tokens } = make();
    tokens.databaseToken.mockResolvedValueOnce(token).mockResolvedValueOnce(renewed);
    database.rpc.mockResolvedValueOnce({ data: null, error: { code: 'PGRST301' }, status: 401 });
    await expect(wire.open(session, { limit: 50 })).resolves.toEqual(opened);
    expect(database.rpc.mock.calls).toHaveLength(2);
    expect(database.rpc.mock.calls[0]).toEqual(database.rpc.mock.calls[1]);
    expect(database.realtime.setAuth.mock.calls).toEqual([[token.token], [renewed.token]]);
    expect(database.realtime.setAuth.mock.invocationCallOrder[1]).toBeLessThan(database.rpc.mock.invocationCallOrder[1]!);
  });

  it('rejects malformed, other-session, and rejected database replies without the original diagnostic', async () => {
    const { wire, database } = make();
    database.rpc.mockResolvedValueOnce({ data: {}, error: null })
      .mockResolvedValueOnce({ data: { ...opened, session: { ...opened.session, session: otherSession }, page: { rows: [], more: false } }, error: null })
      .mockRejectedValueOnce(new Error(token.token));
    for (let attempt = 0; attempt < 3; attempt++) {
      await expect(wire.open(session, { limit: 50 })).rejects.toEqual(new StoredWireError('unavailable'));
    }
  });
});

describe('HTTP calls', () => {
  it('gets the archive and sends JSON commands with the API token and no redirects', async () => {
    const { wire, fetch, tokens } = make();
    fetch.mockResolvedValueOnce(Response.json(page)).mockResolvedValueOnce(Response.json(accepted, { status: 202 }));
    await expect(wire.archive(session, 2, { limit: 20 })).resolves.toEqual(page);
    await expect(wire.send(command)).resolves.toEqual(accepted);
    expect(fetch.mock.calls).toEqual([
      [`${origin}${clientSessionArchivePath(session, { before: 2, limit: 20 })}`, {
        method: 'GET', redirect: 'error', signal: expect.any(AbortSignal), headers: { authorization: `Bearer ${access}`, accept: 'application/json' },
      }],
      [`${origin}${CLIENT_API_PATHS.commands}`, {
        method: 'POST', redirect: 'error', signal: expect.any(AbortSignal), body: JSON.stringify(command),
        headers: { authorization: `Bearer ${access}`, accept: 'application/json', 'content-type': 'application/json' },
      }],
    ]);
    expect(tokens.databaseToken).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each([
    [401, 'unauthorized', 'unauthorized'], [403, 'forbidden', 'forbidden'], [404, 'not_found', 'not_found'],
    [400, 'invalid_request', 'invalid_request'], [409, 'conflict', 'conflict'], [409, 'not_shared', 'not_shared'],
    [409, 'host_offline', 'host_offline'], [426, 'unsupported_schema', 'unsupported'], [422, 'unsupported_operation', 'unsupported'],
    [402, 'limit_reached', 'limit_reached'], [429, 'rate_limited', 'rate_limited'], [408, 'unavailable', 'unavailable'], [503, 'forbidden', 'unavailable'],
    [404, 'unrecognized', 'unsupported'], [403, 'unrecognized', 'unavailable'],
  ] as const)('maps HTTP %s and body code %s to %s and keeps only the wording of a known refusal', async (status, code, expected) => {
    const { wire, fetch, tokens } = make();
    const message = 'Cloud minutes for this month are used up.';
    fetch.mockImplementation(async () => Response.json({ code, message }, { status }));
    const refusal = status !== 401 && status < 500 && code !== 'unrecognized';
    await expect(wire.send(command)).rejects.toEqual(new StoredWireError(expected, refusal ? message : undefined));
    expect(tokens.accessToken.mock.calls).toEqual(expected === 'unauthorized' ? [[undefined], [{ force: true }]] : [[undefined]]);
    expect(fetch).toHaveBeenCalledTimes(expected === 'unauthorized' ? 2 : 1);
  });

  it('retries a bare 401 with a fresh API token and the same command ID', async () => {
    const { wire, fetch, tokens } = make();
    tokens.accessToken.mockResolvedValueOnce(access).mockResolvedValueOnce('renewed-api-token');
    fetch.mockResolvedValueOnce(new Response(null, { status: 401 })).mockResolvedValueOnce(Response.json(accepted));
    await expect(wire.send(command)).resolves.toEqual(accepted);
    expect(fetch.mock.calls[1]?.[1]).toMatchObject({
      headers: { authorization: 'Bearer renewed-api-token' }, body: JSON.stringify(command),
    });
  });

  it('rejects malformed successes, redacts transport errors, and handles a missing route', async () => {
    const { wire, fetch } = make();
    fetch.mockResolvedValueOnce(Response.json({})).mockResolvedValueOnce(new Response('not json'))
      .mockRejectedValueOnce(new Error(access)).mockResolvedValueOnce(new Response('<p>Not found</p>', { status: 404 }))
      .mockResolvedValueOnce(new Response(new Uint8Array([0xff, 0xff]), { status: 404 }));
    for (let attempt = 0; attempt < 3; attempt++) await expect(wire.send(command)).rejects.toEqual(new StoredWireError('unavailable'));
    for (let attempt = 0; attempt < 2; attempt++) {
      await expect(wire.archive(session, 2, { limit: 1 })).rejects.toEqual(new StoredWireError('unsupported'));
    }
  });

  it('rejects an oversized reply with or without a content length and cancels its body', async () => {
    const { wire, fetch } = make({ maxReplyBytes: 16 });
    for (const length of [undefined, '17']) {
      const cancel = vi.fn();
      const stream = new ReadableStream<Uint8Array>({
        start(controller) {
          controller.enqueue(new Uint8Array(12));
          controller.enqueue(new Uint8Array(5));
        }, cancel,
      });
      fetch.mockResolvedValueOnce(new Response(stream, length ? { headers: { 'content-length': length } } : {}));
      await expect(wire.send(command)).rejects.toEqual(new StoredWireError('unavailable'));
      expect(cancel).toHaveBeenCalledOnce();
    }
  });

  it('times out a pending fetch or body and aborts the underlying operation', async () => {
    const { wire, fetch } = make({ requestTimeoutMs: 25 });
    const cancel = vi.fn();
    fetch.mockImplementationOnce(() => new Promise(() => {}))
      .mockResolvedValueOnce(new Response(new ReadableStream({ cancel })));
    for (let attempt = 0; attempt < 2; attempt++) {
      const assertion = expect(wire.send(command)).rejects.toEqual(new StoredWireError('unavailable'));
      await tick(25);
      await assertion;
      expect(fetch.mock.calls[attempt]?.[1]?.signal?.aborted).toBe(true);
    }
    expect(cancel).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe('abort', () => {
  it('rejects with the original reason before any network call', async () => {
    const { wire, tokens } = make();
    const reason = { type: 'caller_cancelled' };
    const signal = AbortSignal.abort(reason);
    await expect(wire.open(session, { limit: 50, signal })).rejects.toBe(reason);
    await expect(wire.archive(session, 2, { limit: 5, signal })).rejects.toBe(reason);
    expect(tokens.databaseToken).not.toHaveBeenCalled();
    expect(tokens.accessToken).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('aborts a pending RPC and does not retry if it later reports unauthorized', async () => {
    const { wire, database } = make();
    const controller = new AbortController();
    const reply = deferred<{ data: unknown; error: unknown; status: number }>();
    database.rpc.mockReturnValueOnce(reply.promise);
    const reason = new Error('test abort');
    const assertion = expect(wire.open(session, { limit: 50, signal: controller.signal })).rejects.toBe(reason);
    await tick();
    controller.abort(reason);
    await assertion;
    reply.resolve({ data: null, error: null, status: 401 });
    await tick();
    expect(database.rpc).toHaveBeenCalledOnce();
  });

  it('aborts a pending fetch with the caller reason and clears the deadline', async () => {
    const { wire, fetch } = make();
    fetch.mockImplementation(() => new Promise(() => {}));
    const controller = new AbortController();
    const reason = { cancelled: true };
    const assertion = expect(wire.send(command, { signal: controller.signal })).rejects.toBe(reason);
    await tick();
    controller.abort(reason);
    await assertion;
    expect(fetch.mock.calls[0]?.[1]?.signal?.reason).toBe(reason);
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe('realtime', () => {
  it('refreshes authorization before refreshAt and stops the timer with the last subscription', async () => {
    const { wire, database, tokens, channels } = make();
    tokens.databaseToken.mockResolvedValueOnce(token).mockResolvedValueOnce(renewed);
    const sub = wire.subscribe(session, handlers());
    await tick();
    expect(database.realtime.setAuth.mock.invocationCallOrder[0]).toBeLessThan(database.channel.mock.invocationCallOrder[0]!);
    channels[0]!.status('SUBSCRIBED');
    await tick(8_999);
    expect(tokens.databaseToken.mock.calls).toEqual([[undefined]]);
    await tick(1);
    expect(tokens.databaseToken.mock.calls).toEqual([[undefined], [{ force: true }]]);
    expect(database.realtime.setAuth.mock.calls).toEqual([[token.token], [renewed.token]]);
    sub.close();
    await tick(30_000);
    expect(tokens.databaseToken.mock.calls).toHaveLength(2);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('backs off after an unsuccessful refresh without replacing the channel', async () => {
    const { wire, database, tokens, channels } = make();
    tokens.databaseToken.mockResolvedValueOnce(token).mockRejectedValueOnce(new Error('refresh failed'))
      .mockResolvedValueOnce(renewed);
    const listener = handlers();
    const sub = wire.subscribe(session, listener);
    await tick();
    channels[0]!.status('SUBSCRIBED');
    await tick(9_000);
    expect(tokens.databaseToken).toHaveBeenCalledTimes(2);
    expect(database.realtime.setAuth.mock.calls).toEqual([[token.token]]);
    await tick(75);
    expect(tokens.databaseToken.mock.calls).toEqual([[undefined], [{ force: true }], [{ force: true }]]);
    expect(database.realtime.setAuth.mock.calls).toEqual([[token.token], [renewed.token]]);
    expect(database.channel).toHaveBeenCalledOnce();
    expect(listener.status.mock.calls).toEqual([['joined']]);
    sub.close();
  });

  it('reports all loss statuses and rejoins with jittered exponential delays until joined', async () => {
    const { wire, database, channels } = make();
    const listener = handlers();
    const sub = wire.subscribe(session, listener);
    await tick();
    expect(database.channel).toHaveBeenCalledWith(`session:${session}`, {
      config: { private: true, presence: { key: expect.any(String), enabled: true } },
    });
    expect(listener.status).not.toHaveBeenCalled();
    for (const [status, delay] of [['CLOSED', 75], ['CHANNEL_ERROR', 150], ['TIMED_OUT', 300]] as const) {
      const count = channels.length;
      channels.at(-1)!.status(status);
      expect(listener.status).toHaveBeenLastCalledWith('lost');
      await tick(delay - 1);
      expect(channels).toHaveLength(count);
      await tick(1);
      expect(channels).toHaveLength(count + 1);
    }
    channels.at(-1)!.status('SUBSCRIBED');
    expect(listener.status.mock.calls).toEqual([['lost'], ['lost'], ['lost'], ['joined']]);
    channels.at(-1)!.status('CLOSED');
    await tick(75);
    expect(channels).toHaveLength(5);
    channels.at(-1)!.status('CLOSED');
    sub.close();
    await tick(1_000);
    expect(channels).toHaveLength(5);
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each([
    ['CHANNEL_ERROR', 'Join rejected: Unauthorized.', { denied: true }],
    ['CHANNEL_ERROR', 'UnauthorizedRequest', undefined],
    ['TIMED_OUT', 'Unauthorized', undefined],
  ])('reports denial only for an Unauthorized channel error (%s, %s)', async (status, message, detail) => {
    const { wire, channels } = make();
    const listener = handlers();
    const sub = wire.subscribe(session, listener);
    await tick();
    channels[0]!.status(status, new Error(message));
    expect(listener.status.mock.calls).toEqual([detail ? ['lost', detail] : ['lost']]);
    await tick(75);
    expect(channels).toHaveLength(2);
    channels[1]!.status('SUBSCRIBED');
    expect(listener.status).toHaveBeenLastCalledWith('joined');
    sub.close();
  });

  it('tracks one empty payload only while watching, retries once, and tracks after rejoin', async () => {
    const { wire, database, channels } = make();
    const listener = handlers();
    const sub = wire.subscribe(session, listener);
    await tick();
    const first = channels[0]!;
    sub.setWatching(true);
    expect(first.track).not.toHaveBeenCalled();
    first.track.mockResolvedValueOnce('timed out').mockRejectedValueOnce(new Error('presence unavailable'));
    first.status('SUBSCRIBED');
    await tick();
    expect(first.track.mock.calls).toEqual([[{}], [{}]]);
    expect(listener.status.mock.calls).toEqual([['joined']]);
    first.status('CHANNEL_ERROR');
    await tick(75);
    const second = channels[1]!;
    second.status('SUBSCRIBED');
    await tick();
    const keys = database.channel.mock.calls.map(([, options]) => options.config.presence.key);
    expect(keys[0]).not.toBe(keys[1]);
    expect(second.track.mock.calls).toEqual([[{}]]);
    sub.setWatching(false);
    await tick();
    expect(second.untrack).toHaveBeenCalledOnce();
    sub.setWatching(true);
    await tick();
    expect(second.track.mock.calls).toEqual([[{}], [{}]]);
    sub.close();
  });

  it('waits for an in-flight track before untracking on stop', async () => {
    const { wire, channels } = make();
    const sub = wire.subscribe(session, handlers());
    await tick();
    const channel = channels[0]!;
    const tracked = deferred<string>();
    channel.track.mockReturnValueOnce(tracked.promise);
    channel.status('SUBSCRIBED');
    expect(channel.track).not.toHaveBeenCalled();
    sub.setWatching(true);
    sub.setWatching(false);
    expect(channel.untrack).not.toHaveBeenCalled();
    tracked.resolve('ok');
    await tick();
    expect(channel.untrack).toHaveBeenCalledOnce();
    sub.close();
  });

  it('forwards valid broadcasts and ignores bad shapes or messages for another session', async () => {
    const { wire, channels } = make();
    const listener = handlers();
    const sub = wire.subscribe(session, listener);
    await tick();
    const channel = channels[0]!;
    channel.status('SUBSCRIBED');
    for (const [event, valid, invalid] of [
      ['events', packet, { seq: 'invalid' }], ['text', text, { ...text, text: false }], ['outcome', outcome, { id, state: 'pending' }],
    ] as const) {
      channel.broadcast(event, valid);
      channel.broadcast(event, invalid);
      channel.broadcast(event, { ...valid, session: otherSession });
      expect(listener[event].mock.calls).toEqual([[valid]]);
    }
    channel.broadcast('events', { seq: 1, rows: [{ ...row, session: otherSession }] });
    expect(listener.events).toHaveBeenCalledOnce();
    sub.close();
  });

  it('shares a channel across subscriptions without sharing close or watching state', async () => {
    const { wire, database, channels, active } = make();
    const first = handlers();
    first.events.mockImplementation(() => { throw new Error('observer failure'); });
    first.status.mockImplementation(() => { throw new Error('observer failure'); });
    const a = wire.subscribe(session, first);
    await tick();
    const channel = channels[0]!;
    channel.status('SUBSCRIBED');
    const second = handlers();
    const b = wire.subscribe(session.toUpperCase(), second);
    a.setWatching(true);
    b.setWatching(true);
    await tick();
    expect(second.status.mock.calls).toEqual([['joined']]);
    expect(database.channel).toHaveBeenCalledOnce();
    expect(channel.subscribe).toHaveBeenCalledOnce();
    channel.broadcast('events', packet);
    expect(first.events.mock.calls).toEqual([[packet]]);
    expect(second.events.mock.calls).toEqual([[packet]]);
    expect(channel.track).toHaveBeenCalledOnce();
    a.close();
    expect(channel.untrack).not.toHaveBeenCalled();
    expect(database.removeChannel).not.toHaveBeenCalled();
    channel.broadcast('events', packet);
    expect(first.events).toHaveBeenCalledOnce();
    expect(second.events).toHaveBeenCalledTimes(2);
    b.setWatching(false);
    expect(channel.untrack).toHaveBeenCalledOnce();
    b.close();
    b.close();
    await tick();
    expect(database.removeChannel).toHaveBeenCalledExactlyOnceWith(channel);
    expect(active.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('does not open a channel after the last subscriber closes during authorization', async () => {
    const { wire, database, tokens } = make();
    const pending = deferred<typeof token>();
    tokens.databaseToken.mockReturnValueOnce(pending.promise);
    const listener = handlers();
    const sub = wire.subscribe(session, listener);
    await tick();
    expect(tokens.databaseToken).toHaveBeenCalledOnce();
    sub.close();
    pending.resolve(token);
    await tick();
    expect(database.channel).not.toHaveBeenCalled();
    expect(listener.status).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('ignores callbacks after close during join and waits for removal before reopening the topic', async () => {
    const { wire, database, channels, active, remove } = make();
    const listener = handlers();
    const sub = wire.subscribe(session, listener);
    await tick();
    const channel = channels[0]!;
    const removal = deferred<void>();
    database.removeChannel.mockImplementationOnce(async value => { await removal.promise; return remove(value); });
    sub.close();
    channel.status('SUBSCRIBED');
    channel.status('CLOSED');
    channel.broadcast('events', packet);
    await tick();
    expect(listener.status).not.toHaveBeenCalled();
    expect(listener.events).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
    const nextListener = handlers();
    const next = wire.subscribe(session, nextListener);
    await tick(1_000);
    expect(database.channel).toHaveBeenCalledOnce();
    removal.resolve();
    await tick();
    expect(channels).toHaveLength(2);
    channels[1]!.status('SUBSCRIBED');
    expect(nextListener.status).toHaveBeenCalledExactlyOnceWith('joined');
    next.close();
    await tick();
    expect(active.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });
});

import type { SupabaseClientOptions } from '@supabase/supabase-js';
import { CLIENT_DATABASE_FUNCTIONS, type ClientDatabaseTokenResponse } from '@felan-ai/session-protocol';
import { afterEach, expect, it, vi } from 'vitest';

const origin = 'https://app.felan.test';
const session = '12345678-1234-1234-1234-123456789abc';
const user = { id: '22345678-1234-1234-1234-123456789abc' };
const secret = 'fixture-database-credential';
const reply: ClientDatabaseTokenResponse = { token: secret, user, refreshAt: 4_000_000_000_000, expiresAt: 4_000_000_060_000,
  supabase: { url: 'https://db.felan.test', publishableKey: 'fixture-public-key' } };

function fixture() {
  const identity = { apiUrl: origin, user };
  const account = {
    current: vi.fn(async (): Promise<typeof identity | undefined> => identity),
    databaseToken: vi.fn(async (_options?: { force?: boolean }) => reply),
    accessToken: vi.fn(async (_options?: { force?: boolean }) => 'fixture-web-credential'),
  };
  const channel = {
    on: vi.fn(), subscribe: vi.fn((notify: (status: string) => void) => notify('SUBSCRIBED')),
    track: vi.fn(async () => 'ok'), untrack: vi.fn(async () => 'ok'),
  };
  const database = {
    rpc: vi.fn(async (_name: string, _args: unknown) => ({ data: { commands: [] }, error: null })),
    channel: vi.fn(() => channel), removeChannel: vi.fn(async () => 'ok'),
    realtime: { setAuth: vi.fn(async () => {}), disconnect: vi.fn() },
  };
  const clientFactory = vi.fn((_url: string, _key: string, _options: SupabaseClientOptions<'public'>) => database);
  const fetcher = vi.fn<typeof fetch>(async () => { throw new Error('Unexpected request'); });
  return { identity, account, channel, database, clientFactory, fetch: fetcher, fetcher };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.doUnmock('@supabase/supabase-js');
  vi.resetModules();
});

it('loads Supabase only on the first successful connect and shares a wire across stored sessions', async () => {
  const f = fixture(); const loaded = vi.fn();
  vi.doMock('@supabase/supabase-js', () => { loaded(); return { createClient: f.clientFactory }; });
  const { StoredConnection } = await import('../src/client/stored-connection.js');
  const { FelanAccountError } = await import('../src/client/account/error.js');
  const connection = new StoredConnection(f.account, { fetch: f.fetcher });
  expect(loaded).not.toHaveBeenCalled();
  expect(f.account.databaseToken).not.toHaveBeenCalled();

  f.account.databaseToken.mockRejectedValueOnce(new FelanAccountError('unsupported'));
  await expect(connection.connect()).rejects.toMatchObject({ code: 'unsupported' });
  expect(loaded).not.toHaveBeenCalled();
  const [wire, same] = await Promise.all([connection.connect(), connection.connect()]);
  expect(same).toBe(wire);
  expect(loaded).toHaveBeenCalledTimes(1);
  expect(f.clientFactory).toHaveBeenCalledTimes(1);
  expect(f.clientFactory).toHaveBeenCalledWith(reply.supabase.url, reply.supabase.publishableKey, expect.objectContaining({
    auth: { persistSession: false, autoRefreshToken: false, detectSessionInUrl: false },
    realtime: { heartbeatIntervalMs: 25_000 },
  }));
  await expect(wire.outcomes([])).resolves.toEqual({ commands: [] });
  expect(f.database.rpc).toHaveBeenCalledWith(CLIENT_DATABASE_FUNCTIONS.outcomes, { p_ids: [] });
  await connection.close();
  expect(f.database.realtime.disconnect).toHaveBeenCalledTimes(1);
  expect(await connection.connect()).not.toBe(wire);
  expect(loaded).toHaveBeenCalledTimes(1);
  await connection.close();
});

it('uses the pinned SDK with the current database token on RPC and the web token on API calls', async () => {
  const f = fixture();
  f.fetcher.mockResolvedValueOnce(Response.json({ commands: [] })).mockResolvedValueOnce(Response.json({ commands: [] }))
    .mockResolvedValueOnce(new Response(null, { status: 401 })).mockResolvedValueOnce(Response.json({ rows: [], more: false }));
  const { StoredConnection } = await import('../src/client/stored-connection.js');
  const connection = new StoredConnection(f.account, { fetch: f.fetcher });
  try {
    const wire = await connection.connect();
    await expect(wire.outcomes([])).resolves.toEqual({ commands: [] });
    f.account.databaseToken.mockResolvedValue({ ...reply, token: 'fixture-rotated-database-credential' });
    await expect(wire.outcomes([])).resolves.toEqual({ commands: [] });
    f.account.accessToken.mockResolvedValueOnce('fixture-web-credential').mockResolvedValueOnce('fixture-refreshed-web-credential');
    await expect(wire.archive(session, 3, { limit: 1 })).resolves.toEqual({ rows: [], more: false });
    expect(f.account.accessToken.mock.calls).toEqual([[undefined], [{ force: true }]]);
    expect(f.fetcher.mock.calls.map(([url, init]) => [new URL(String(url)).origin, new Headers(init?.headers).get('authorization'), init?.redirect])).toEqual([
      [reply.supabase.url, `Bearer ${secret}`, 'error'], [reply.supabase.url, 'Bearer fixture-rotated-database-credential', 'error'],
      [origin, 'Bearer fixture-web-credential', 'error'], [origin, 'Bearer fixture-refreshed-web-credential', 'error'],
    ]);
    expect(new Headers(f.fetcher.mock.calls[0]![1]?.headers).get('apikey')).toBe(reply.supabase.publishableKey);
  } finally { await connection.close(); }
});

it.each(['user', 'apiUrl', 'sign-out'] as const)('closes the old wire when it sees a different %s', async which => {
  const f = fixture(); const loaded = vi.fn();
  vi.doMock('@supabase/supabase-js', () => { loaded(); return {}; });
  const { StoredConnection } = await import('../src/client/stored-connection.js');
  const connection = new StoredConnection(f.account, f);
  const wire = await connection.connect();
  const joined = Promise.withResolvers<void>();
  wire.subscribe(session, { events: vi.fn(), text: vi.fn(), outcome: vi.fn(), status: status => { if (status === 'joined') joined.resolve(); } });
  await joined.promise;
  const next = which === 'user' ? { ...f.identity, user: { id: session } }
    : which === 'apiUrl' ? { ...f.identity, apiUrl: 'https://other.felan.test' } : undefined;
  f.account.current.mockResolvedValue(next);
  if (next) {
    f.account.databaseToken.mockResolvedValue({ ...reply, user: next.user });
    expect(await connection.connect()).not.toBe(wire);
    expect(f.clientFactory).toHaveBeenCalledTimes(2);
  } else {
    await expect(connection.connect()).rejects.toMatchObject({ code: 'unauthorized' });
    expect(f.clientFactory).toHaveBeenCalledTimes(1);
  }
  expect(f.database.realtime.disconnect).toHaveBeenCalledTimes(1);
  expect(f.database.removeChannel).toHaveBeenCalledWith(f.channel);
  expect(loaded).not.toHaveBeenCalled();
  await expect(wire.outcomes([])).rejects.toMatchObject({ code: 'unauthorized' });
  expect(f.database.rpc).not.toHaveBeenCalled();
  await connection.close();
});

it('forwards workspace features and cancels an open when the signed-in connection closes', async () => {
  const f = fixture();
  const started = Promise.withResolvers<AbortSignal>();
  f.fetcher.mockImplementation(async (_url, init) => new Promise((_resolve, reject) => {
    const signal = init!.signal!;
    signal.addEventListener('abort', () => reject(signal.reason), { once: true });
    started.resolve(signal);
  }));
  const { StoredConnection } = await import('../src/client/stored-connection.js');
  const { DatabaseWire, WorkspaceClient } = await import('@felan-ai/session-client');
  const connection = new StoredConnection(f.account, f);
  const wire = await connection.connect();
  if (!(wire instanceof DatabaseWire)) throw new Error('Expected a database wire');
  const workspace = new WorkspaceClient(wire.workspaceTransport({ session, access: 'view', capabilities: {
    operations: [], interactionKinds: [], features: ['workspace.repositories'], workspace: { access: 'view', views: ['files', 'changes'] },
  } }));
  try {
    expect(workspace.features).toEqual(['workspace.repositories']);
    workspace.connect();
    const signal = await started.promise;
    await connection.close();
    expect(workspace.state).toBe('offline');
    expect(signal.aborted).toBe(true);
    expect(f.database.channel).not.toHaveBeenCalled();
  } finally { workspace.close(); await connection.close(); }
});

it('discards an opening connection if it closes during token exchange', async () => {
  const f = fixture(); const started = Promise.withResolvers<void>(); const release = Promise.withResolvers<ClientDatabaseTokenResponse>();
  f.account.databaseToken.mockImplementationOnce(() => { started.resolve(); return release.promise; });
  const { StoredConnection } = await import('../src/client/stored-connection.js');
  const connection = new StoredConnection(f.account, f);
  const opening = expect(connection.connect()).rejects.toMatchObject({ code: 'unauthorized' });
  await started.promise;
  await connection.close();
  release.resolve(reply);
  await opening;
  expect(f.clientFactory).not.toHaveBeenCalled();
  await connection.connect();
  expect(f.clientFactory).toHaveBeenCalledTimes(1);
  await connection.close();
});

it.each([
  ['signed_out', 'unauthorized'], ['unsupported', 'unsupported'], ['denied', 'forbidden'],
  ['rate_limited', 'rate_limited'], ['update_required', 'unavailable'],
] as const)('maps a %s account error to %s', async (kind, code) => {
  const f = fixture();
  const { StoredConnection } = await import('../src/client/stored-connection.js');
  const { FelanAccountError } = await import('../src/client/account/error.js');
  const connection = new StoredConnection(f.account, f);
  const wire = await connection.connect();
  f.account.databaseToken.mockRejectedValue(new FelanAccountError(kind));
  await expect(wire.outcomes([])).rejects.toMatchObject({ name: 'StoredWireError', code });
  await connection.close();
});

it('forces a new database token and retries the RPC on 401', async () => {
  const f = fixture();
  f.fetcher.mockResolvedValueOnce(Response.json({ code: 'PGRST301', message: secret }, { status: 401 }))
    .mockResolvedValueOnce(Response.json({ commands: [] }));
  let token = reply;
  f.account.databaseToken.mockImplementation(async options => {
    if (options?.force) token = { ...reply, token: 'fixture-forced-credential' };
    return token;
  });
  const { StoredConnection } = await import('../src/client/stored-connection.js');
  const connection = new StoredConnection(f.account, { fetch: f.fetcher });
  try {
    const wire = await connection.connect();
    await expect(wire.outcomes([])).resolves.toEqual({ commands: [] });
    expect(f.account.databaseToken.mock.calls.filter(([options]) => options?.force)).toEqual([[{ force: true }]]);
    expect(f.fetcher.mock.calls.map(([, init]) => new Headers(init?.headers).get('authorization')))
      .toEqual([`Bearer ${secret}`, 'Bearer fixture-forced-credential']);
  } finally { await connection.close(); }
});

it('rejects a token for a changed database endpoint before it can reach the old connection', async () => {
  const f = fixture();
  const { StoredConnection } = await import('../src/client/stored-connection.js');
  const connection = new StoredConnection(f.account, f);
  const wire = await connection.connect();
  f.account.databaseToken.mockResolvedValue({ ...reply, supabase: { ...reply.supabase, url: 'https://new-db.felan.test' } });
  await expect(wire.outcomes([])).rejects.toMatchObject({ code: 'unavailable' });
  expect(f.database.realtime.setAuth).not.toHaveBeenCalled();
  expect(f.database.rpc).not.toHaveBeenCalled();
  expect(f.database.realtime.disconnect).toHaveBeenCalledTimes(1);
  expect(await connection.connect()).not.toBe(wire);
  expect(f.clientFactory.mock.calls[1]![0]).toBe('https://new-db.felan.test');
  await connection.close();
});

it('does not expose credentials in errors or log a failed SDK import or client setup', async () => {
  const f = fixture(); const loaded = vi.fn();
  const logs = (['error', 'warn', 'log'] as const).map(method => vi.spyOn(console, method).mockImplementation(() => {}));
  vi.doMock('@supabase/supabase-js', () => {
    loaded();
    if (loaded.mock.calls.length === 1) throw new Error(secret);
    return { createClient: f.clientFactory };
  });
  f.clientFactory.mockImplementationOnce(() => { throw new Error(secret); });
  const { StoredConnection } = await import('../src/client/stored-connection.js');
  const connection = new StoredConnection(f.account, { fetch: f.fetcher });
  for (let i = 0; i < 2; i++) {
    const failure = await connection.connect().catch(value => value);
    expect(failure).toMatchObject({ name: 'StoredWireError', code: 'unavailable', message: 'Stored sessions are unavailable.' });
    expect(`${String(failure)} ${JSON.stringify(failure)} ${failure.stack}`).not.toContain(secret);
    expect(failure.cause).toBeUndefined();
  }
  await connection.connect();
  expect(loaded).toHaveBeenCalledTimes(2);
  expect(f.clientFactory).toHaveBeenCalledTimes(2);
  for (const log of logs) expect(log).not.toHaveBeenCalled();
  await connection.close();
});

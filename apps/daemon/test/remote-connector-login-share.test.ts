import { afterEach, describe, expect, it, vi } from 'vitest';
import type { PublishedEvent, PublishedSession } from '@felan-ai/session-protocol';
import { RemoteConnector, type ConnectorPlatform, type ConnectorTokenSource, type RemoteConnectorOptions } from '../src/remote/connector.js';
import type { RemoteClock, TimerHandle } from '../src/remote/backoff.js';
import { HostTokenExchangeError, type HostTokenInfo } from '../src/remote/token.js';
import { offlineModel } from './fixtures/registry.js';
import { now, serverFixture, startedSession } from './fixtures/server.js';

const host = '019a0000-0000-7000-8000-000000000001';
const user = '019a0000-0000-7000-8000-000000000003';
const credential = 'fln_pat_existing';
const loginParams = { action: 'login', apiUrl: 'https://api.example.test', credential: 'fln_pat_new' } as const;
const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { vi.restoreAllMocks(); for (const dispose of cleanups.splice(0).reverse()) await dispose(); });

class Clock implements RemoteClock {
  time = now;
  jobs = new Map<TimerHandle, { at: number; run(): void }>();
  now = () => this.time;
  setTimeout(run: () => void, ms: number): TimerHandle { const id = {}; this.jobs.set(id, { at: this.time + ms, run }); return id; }
  clearTimeout(id: TimerHandle): void { this.jobs.delete(id); }
  async tick(ms = 0): Promise<void> {
    this.time += ms;
    for (let turn = 0; turn < 40; turn++) {
      await new Promise<void>(resolve => setImmediate(resolve));
      for (const [id, job] of this.jobs) if (job.at <= this.time) { this.jobs.delete(id); job.run(); }
    }
  }
}

class Token implements ConnectorTokenSource {
  failure: Error | undefined;
  token = vi.fn(async () => { if (this.failure) throw this.failure; return 'host-token'; });
  cachedToken = () => 'host-token';
  current = (): HostTokenInfo => ({ expiresAt: now + 100_000, refreshAt: now + 90_000,
    host: { id: host, teamId: user, userId: user }, supabase: { url: 'https://db.example.test', publishableKey: 'public' } });
  onChange = () => () => {};
  invalidate = vi.fn();
  stop = vi.fn();
}

async function fixture(options: { credential?: string; revoked?: boolean; remote?: RemoteConnectorOptions['remote'] } = {}) {
  const f = await serverFixture(); startedSession(f.root);
  await f.registry.sessionGit.bind(f.root.sessionId, f.root.resources.cwd, f.root.agentRuntime);
  const clock = new Clock(); const token = new Token();
  if (options.revoked) token.failure = new HostTokenExchangeError('host_revoked', 'revoked');
  let secret = options.credential;
  const secrets = { read: vi.fn(async () => secret), write: vi.fn(async (_n: string, _k: string, value: string) => { secret = value; }), remove: vi.fn(async () => { secret = undefined; }) };
  const platform = {
    register: vi.fn(async () => {}), heartbeat: vi.fn(async () => {}),
    publish: vi.fn(async (_session: PublishedSession, events: PublishedEvent[]) => events.at(-1)?.seq ?? 0),
    publishTasks: vi.fn(async () => {}), claim: vi.fn(async () => []), complete: vi.fn(async () => {}), close: vi.fn(async () => {}),
    realtime: { subscribeCommands: vi.fn(() => () => {}), sendText: vi.fn(), completeText: vi.fn(), discardText: vi.fn() },
  } satisfies ConnectorPlatform;
  const connectorOptions: RemoteConnectorOptions = { database: f.store.database, registry: f.registry, owner: f.owner, secretStorage: secrets,
    server: { submitRemote: vi.fn(), hasRemoteRequest: () => false }, clock, requestTimeoutMs: 1_000, shutdownTimeoutMs: 10,
    ...(options.remote ? { remote: options.remote } : {}), tokenSource: () => token,
    connect: async source => { await source.token(); return platform; } };
  let connector = new RemoteConnector(connectorOptions);
  cleanups.push(async () => { await connector.stop(); await f.dispose(); });
  connector.start(); await clock.tick();
  return { ...f, clock, token, secrets, platform,
    get connector() { return connector; },
    async login() { const status = await connector.configure(loginParams); await clock.tick(); return status; },
    async restart() { await connector.stop(); connector = new RemoteConnector(connectorOptions); connector.start(); await clock.tick(); } };
}

describe('RemoteConnector sharing after login', () => {
  it('shares and queues the history of every existing root and child session on a fresh machine', async () => {
    const f = await fixture();
    startedSession(await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: offlineModel }));
    startedSession(await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, parentSessionId: f.root.sessionId, rootSessionId: f.root.sessionId, model: offlineModel }));
    const initialize = vi.spyOn(f.connector.outbox, 'initialize');
    f.secrets.read.mockClear();
    const configure = vi.spyOn(f.connector.store, 'configure');
    const write = f.secrets.write.getMockImplementation()!; let release!: () => void;
    f.secrets.write.mockImplementationOnce(async (...args) => { await new Promise<void>(resolve => { release = resolve; }); await write(...args); });
    const login = f.connector.configure(loginParams); await f.clock.tick();
    expect(configure.mock.calls).toEqual([[{ share: 'all' }], [{ apiUrl: loginParams.apiUrl }]]);
    expect(configure).toHaveBeenCalledBefore(f.secrets.write);
    expect(f.connector.status()).toMatchObject({ configured: false, state: 'off', share: 'all' });
    startedSession(await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: offlineModel }));
    const rows = f.registry.list();
    const ids = rows.map(row => row.id).sort();
    await Promise.all(rows.filter(row => !row.parent).map(({ id }) => f.registry.sessionGit.bind(id, f.store.sessionMetadata(id).cwd, f.registry.binding(id)!.agentRuntime)));
    expect(f.connector.outbox.pendingCount()).toBe(0);
    release(); await login; await f.clock.tick();
    expect(f.secrets.read).toHaveBeenCalledExactlyOnceWith('remote', 'pat');
    expect(f.connector.store.settings()).toMatchObject({ share: 'all', appliedShare: 'all' });
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', share: 'all', sessions: ids.length });
    expect(initialize.mock.calls.map(([id]) => id).sort()).toEqual(ids);
    expect(f.platform.publish.mock.calls.map(([session]) => session.session).sort()).toEqual(ids);
    for (const id of ids) {
      expect(f.connector.isShared(id)).toBe(true);
      expect(f.connector.store.session(id)).toMatchObject({ backfilled: true });
      const events = f.platform.publish.mock.calls.filter(([session]) => session.session === id).flatMap(([, events]) => events);
      expect(events[0]).toMatchObject({ seq: 1, change: { type: 'message.completed', message: { content: [{ type: 'text', text: 'start' }] } } });
    }
  });

  it.each([false, true])('keeps on-request when replacing a saved credential, revoked=%s', async revoked => {
    const f = await fixture({ credential, revoked });
    expect(f.connector.status()).toMatchObject({ share: 'on-request', state: revoked ? 'stopped' : 'connected' });
    f.secrets.read.mockClear();
    f.token.failure = undefined; await f.login();
    expect(f.secrets.read).toHaveBeenCalledExactlyOnceWith('remote', 'pat');
    expect(f.connector.store.settings().share).toBe('on-request');
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', share: 'on-request', sessions: 0 });
    expect(f.connector.isShared(f.root.sessionId)).toBe(false);
    expect(f.platform.publish).not.toHaveBeenCalled();
  });

  it.each(['on-request', 'all'] as const)('keeps host.json-managed sharing at %s without changing the stored share', async share => {
    const f = await fixture({ remote: { share, projects: [] } });
    await f.login();
    expect(f.connector.store.settings().share).toBe('on-request');
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', share });
    expect(f.connector.isShared(f.root.sessionId)).toBe(share === 'all');
    expect(f.platform.publish).toHaveBeenCalledTimes(share === 'all' ? 1 : 0);
  });

  it('treats login after logout as a fresh login', async () => {
    const f = await fixture({ credential });
    expect(await f.connector.configure({ action: 'logout' })).toMatchObject({ configured: false, share: 'on-request', state: 'off' });
    expect(f.secrets.remove).toHaveBeenCalledExactlyOnceWith('remote', 'pat');
    await f.login();
    expect(f.connector.store.settings().share).toBe('all');
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', share: 'all', sessions: 1 });
    expect(f.platform.publish).toHaveBeenCalledOnce();
  });

  it('keeps the fresh sharing default without publishing when credential saving fails', async () => {
    const f = await fixture(); f.secrets.write.mockRejectedValueOnce(new Error('credential storage unavailable'));
    await expect(f.login()).rejects.toMatchObject({ code: 'unavailable' });
    expect(f.connector.store.settings().share).toBe('all');
    expect(f.connector.status()).toMatchObject({ configured: false, share: 'all', state: 'off' });
    expect(f.token.token).not.toHaveBeenCalled();
    expect(f.platform.publish).not.toHaveBeenCalled();
  });

  it('recovers the sharing default after shutdown during a credential write that later succeeds', async () => {
    const f = await fixture(); const write = f.secrets.write.getMockImplementation()!;
    let release!: () => void;
    f.secrets.write.mockImplementationOnce(async (...args) => {
      await new Promise<void>(resolve => { release = resolve; }); await write(...args);
    });
    const login = f.connector.configure(loginParams);
    const rejected = expect(login).rejects.toMatchObject({ code: 'unavailable' });
    await f.clock.tick();
    expect(f.secrets.write).toHaveBeenCalledOnce(); expect(f.platform.publish).not.toHaveBeenCalled();
    const stopped = f.connector.stop(); await f.clock.tick(11); await stopped;
    release(); await rejected; await f.restart();
    expect(f.connector.store.settings().share).toBe('all');
    expect(f.connector.status()).toMatchObject({ configured: true, share: 'all', state: 'connected', sessions: 1 });
    expect(f.platform.publish).toHaveBeenCalledOnce();
  });

  it('does not persist the credential if saving the sharing default fails, and can retry as a fresh login', async () => {
    const f = await fixture();
    vi.spyOn(f.connector.store, 'configure').mockImplementationOnce(() => { throw new Error('local storage unavailable'); });
    await expect(f.login()).rejects.toMatchObject({ code: 'unavailable', message: expect.stringContaining('Remote sharing settings could not be saved') });
    expect(f.connector.store.settings().share).toBe('on-request');
    expect(f.connector.status()).toMatchObject({ configured: false, state: 'off' });
    expect(f.secrets.write).not.toHaveBeenCalled(); expect(f.platform.publish).not.toHaveBeenCalled();
    await f.login();
    expect(f.connector.store.settings().share).toBe('all');
    expect(f.connector.status()).toMatchObject({ configured: true, share: 'all', state: 'connected', sessions: 1 });
    expect(f.platform.publish).toHaveBeenCalledOnce();
  });

  it.each(['rejected', 'hung'] as const)('does not assume the machine is fresh when credential storage is %s', async failure => {
    const f = await fixture({ credential });
    if (failure === 'rejected') f.secrets.read.mockRejectedValueOnce(new Error(credential));
    else f.secrets.read.mockImplementationOnce(() => new Promise(() => {}));
    const login = f.connector.configure(loginParams);
    const rejected = expect(login).rejects.toMatchObject({ code: 'unavailable' });
    await f.clock.tick(); await f.clock.tick(1_001); await rejected;
    expect(f.connector.store.settings().apiUrl).toBeUndefined();
    expect(f.connector.store.settings().share).toBe('on-request');
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', share: 'on-request' });
    expect(JSON.stringify(f.connector.status())).not.toContain(credential);
    expect(f.secrets.write).not.toHaveBeenCalled();
  });
});

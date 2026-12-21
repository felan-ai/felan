import { afterEach, describe, expect, it, vi } from 'vitest';
import type { PublishedEvent, PublishedSession } from '@felan-ai/session-protocol';
import { RemoteConnector, type ConnectorPlatform, type ConnectorTokenSource, type RemoteConnectorOptions } from '../src/remote/connector.js';
import type { RemoteClock, TimerHandle } from '../src/remote/backoff.js';
import { HostTokenExchangeError, type HostTokenInfo } from '../src/remote/token.js';
import { FakePairing } from './fixtures/remote-pairing.js';
import { offlineModel } from './fixtures/registry.js';
import { now, serverFixture, startedSession } from './fixtures/server.js';

const host = '019a0000-0000-7000-8000-000000000001';
const user = '019a0000-0000-7000-8000-000000000003';
const credential = 'fln_pat_existing';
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
  const clock = new Clock(); const pairing = new FakePairing(); const token = new Token();
  if (options.revoked) token.failure = new HostTokenExchangeError('host_revoked', 'revoked');
  let secret = options.credential;
  const secrets = { read: vi.fn(async () => secret), write: vi.fn(async (_n: string, _k: string, value: string) => { secret = value; }), remove: vi.fn(async () => { secret = undefined; }) };
  const platform = {
    register: vi.fn(async () => {}), heartbeat: vi.fn(async () => {}),
    publish: vi.fn(async (_session: PublishedSession, events: PublishedEvent[]) => events.at(-1)?.seq ?? 0),
    publishTasks: vi.fn(async () => {}), claim: vi.fn(async () => []), complete: vi.fn(async () => {}), close: vi.fn(async () => {}),
    realtime: { subscribeCommands: vi.fn(() => () => {}), sendText: vi.fn() },
  } satisfies ConnectorPlatform;
  const connectorOptions: RemoteConnectorOptions = { database: f.store.database, registry: f.registry, owner: f.owner, secretStorage: secrets,
    server: { submitRemote: vi.fn(), hasRemoteRequest: () => false }, clock, requestTimeoutMs: 1_000, shutdownTimeoutMs: 10,
    ...(options.remote ? { remote: options.remote } : {}), tokenSource: () => token, pairingSource: () => pairing,
    connect: async source => { await source.token(); return platform; } };
  let connector = new RemoteConnector(connectorOptions);
  cleanups.push(async () => { await connector.stop(); await f.dispose(); });
  connector.start(); await clock.tick();
  return { ...f, clock, pairing, token, secrets, platform,
    get connector() { return connector; },
    async approve() { pairing.approve(); await clock.tick(); },
    async restart() { await connector.stop(); connector = new RemoteConnector(connectorOptions); connector.start(); await clock.tick(); } };
}

describe('RemoteConnector sharing after browser pairing', () => {
  it('shares and queues the history of every existing root and child session on a fresh machine', async () => {
    const f = await fixture();
    startedSession(await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: offlineModel }));
    startedSession(await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, parentSessionId: f.root.sessionId, rootSessionId: f.root.sessionId, model: offlineModel }));
    const initialize = vi.spyOn(f.connector.outbox, 'initialize');
    f.secrets.read.mockClear();
    expect(await f.connector.configure({ action: 'login' })).toMatchObject({ configured: false, share: 'on-request' });
    startedSession(await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: offlineModel }));
    const ids = f.registry.list().map(row => row.id).sort();
    expect(f.connector.outbox.pendingCount()).toBe(0);
    await f.approve();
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

  it.each([false, true])('keeps on-request when re-approving a machine with a credential, revoked=%s', async revoked => {
    const f = await fixture({ credential, revoked });
    expect(f.connector.status()).toMatchObject({ share: 'on-request', state: revoked ? 'stopped' : 'connected' });
    f.secrets.read.mockClear();
    await f.connector.configure({ action: 'login' });
    f.token.failure = undefined; await f.approve();
    expect(f.secrets.read).toHaveBeenCalledExactlyOnceWith('remote', 'pat');
    expect(f.connector.store.settings().share).toBe('on-request');
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', share: 'on-request', sessions: 0 });
    expect(f.connector.isShared(f.root.sessionId)).toBe(false);
    expect(f.platform.publish).not.toHaveBeenCalled();
  });

  it.each(['on-request', 'all'] as const)('keeps host.json-managed sharing at %s without changing the stored share', async share => {
    const f = await fixture({ remote: { share, projects: [] } });
    await f.connector.configure({ action: 'login' }); await f.approve();
    expect(f.connector.store.settings().share).toBe('on-request');
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', share });
    expect(f.connector.isShared(f.root.sessionId)).toBe(share === 'all');
    expect(f.platform.publish).toHaveBeenCalledTimes(share === 'all' ? 1 : 0);
  });

  it('treats login after logout removes the credential as a fresh pairing', async () => {
    const f = await fixture({ credential });
    expect(await f.connector.configure({ action: 'logout' })).toMatchObject({ configured: false, share: 'on-request', state: 'off' });
    expect(f.secrets.remove).toHaveBeenCalledExactlyOnceWith('remote', 'pat');
    await f.connector.configure({ action: 'login' }); await f.approve();
    expect(f.connector.store.settings().share).toBe('all');
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', share: 'all', sessions: 1 });
    expect(f.platform.publish).toHaveBeenCalledOnce();
  });

  it('shares every session when cancelling a fresh pairing whose grant already arrived', async () => {
    const f = await fixture();
    const initialize = vi.spyOn(f.connector.outbox, 'initialize');
    await f.connector.configure({ action: 'login' });
    f.pairing.approve();
    const status = await f.connector.configure({ action: 'cancel_pairing' });
    expect(status).toMatchObject({ configured: true, share: 'all', message: expect.stringContaining('already approved') });
    expect(f.connector.store.settings().share).toBe('all');
    expect(f.secrets.write).toHaveBeenCalledExactlyOnceWith('remote', 'pat', 'fln_pat_approved');
    expect(f.pairing.cancel).not.toHaveBeenCalled();
    await f.clock.tick();
    expect(initialize).toHaveBeenCalledExactlyOnceWith(f.root.sessionId, expect.any(Array));
    expect(f.platform.publish).toHaveBeenCalledOnce();
  });

  it.each(['deny', 'expire', 'cancel'] as const)('does not change sharing when a fresh pairing ends with %s', async outcome => {
    const f = await fixture(); await f.connector.configure({ action: 'login' });
    if (outcome === 'cancel') await f.connector.configure({ action: 'cancel_pairing' });
    else f.pairing[outcome]();
    await f.clock.tick();
    expect(f.connector.store.settings().share).toBe('on-request');
    expect(f.connector.status().configured).toBe(false);
    expect(f.secrets.write).not.toHaveBeenCalled(); expect(f.platform.publish).not.toHaveBeenCalled();
  });

  it('keeps the approved sharing default without publishing when credential saving fails', async () => {
    const f = await fixture(); f.secrets.write.mockRejectedValueOnce(new Error('credential storage unavailable'));
    await f.connector.configure({ action: 'login' }); await f.approve();
    expect(f.connector.store.settings().share).toBe('all');
    expect(f.connector.status()).toMatchObject({ configured: false, share: 'all', state: 'stopped', reason: 'unavailable' });
    expect(f.token.token).not.toHaveBeenCalled();
    expect(f.platform.publish).not.toHaveBeenCalled();
  });

  it('recovers the sharing default after shutdown during a credential write that later succeeds', async () => {
    const f = await fixture(); const write = f.secrets.write.getMockImplementation()!;
    let release!: () => void;
    f.secrets.write.mockImplementationOnce(async (...args) => {
      await new Promise<void>(resolve => { release = resolve; }); await write(...args);
    });
    await f.connector.configure({ action: 'login' }); await f.approve();
    expect(f.secrets.write).toHaveBeenCalledOnce(); expect(f.platform.publish).not.toHaveBeenCalled();
    const stopped = f.connector.stop(); await f.clock.tick(11); await stopped;
    release(); await f.clock.tick(); await f.restart();
    expect(f.connector.store.settings().share).toBe('all');
    expect(f.connector.status()).toMatchObject({ configured: true, share: 'all', state: 'connected', sessions: 1 });
    expect(f.platform.publish).toHaveBeenCalledOnce();
  });

  it('does not persist the credential if saving the sharing default fails, and retries as a fresh pairing', async () => {
    const f = await fixture();
    vi.spyOn(f.connector.store, 'configure').mockImplementationOnce(() => { throw new Error('local storage unavailable'); });
    await f.connector.configure({ action: 'login' }); await f.approve();
    expect(f.connector.store.settings().share).toBe('on-request');
    expect(f.connector.status()).toMatchObject({ configured: false, state: 'stopped', reason: 'unavailable' });
    expect(f.secrets.write).not.toHaveBeenCalled(); expect(f.platform.publish).not.toHaveBeenCalled();
    await f.connector.configure({ action: 'login' }); await f.approve();
    expect(f.connector.store.settings().share).toBe('all');
    expect(f.connector.status()).toMatchObject({ configured: true, share: 'all', state: 'connected', sessions: 1 });
    expect(f.platform.publish).toHaveBeenCalledOnce();
  });

  it.each(['rejected', 'hung'] as const)('does not assume the machine is fresh when credential storage is %s', async failure => {
    const f = await fixture({ credential });
    if (failure === 'rejected') f.secrets.read.mockRejectedValueOnce(new Error(credential));
    else f.secrets.read.mockImplementationOnce(() => new Promise(() => {}));
    const login = f.connector.configure({ action: 'login' });
    const rejected = expect(login).rejects.toMatchObject({ code: 'unavailable' });
    await f.clock.tick(); await f.clock.tick(1_001); await rejected;
    expect(f.pairing.start).not.toHaveBeenCalled();
    expect(f.connector.store.settings().share).toBe('on-request');
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', share: 'on-request' });
    expect(JSON.stringify(f.connector.status())).not.toContain(credential);
    expect(f.secrets.write).not.toHaveBeenCalled();
  });
});

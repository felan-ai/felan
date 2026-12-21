import { afterEach, expect, it, vi } from 'vitest';
import { RemoteConnector, type ConnectorTokenSource } from '../src/remote/connector.js';
import type { RemoteClock, TimerHandle } from '../src/remote/backoff.js';
import { PlatformError } from '../src/remote/platform.js';
import { fixture, fixtures, now, offlineModel } from './fixtures/registry.js';
import { startedSession } from './fixtures/server.js';

const residentCount = 18;
afterEach(async () => { for (const dispose of fixtures.splice(0).reverse()) await dispose(); });

class Clock implements RemoteClock {
  time = now;
  private readonly jobs = new Map<TimerHandle, { at: number; run(): void }>();
  now = () => this.time;
  setTimeout(run: () => void, ms: number): TimerHandle {
    const timer = {};
    this.jobs.set(timer, { at: this.time + ms, run });
    return timer;
  }
  clearTimeout(timer: TimerHandle): void { this.jobs.delete(timer); }
  runTurn(): void {
    for (const [timer, job] of [...this.jobs]) {
      if (job.at <= this.time && this.jobs.delete(timer)) job.run();
    }
  }
  get pending(): number { return this.jobs.size; }
}

async function setup({ commitMs = 0, evicted = false } = {}) {
  const f = await fixture();
  const create = async () => startedSession(await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: offlineModel })).sessionId;
  const evictedId = evicted ? await create() : undefined;
  if (evictedId) await f.registry.evictIdle();
  const ids = [];
  for (let i = 0; i < residentCount; i++) ids.push(await create());
  const clock = new Clock();
  const token: ConnectorTokenSource = { token: async () => 'fixture', cachedToken: () => undefined, current: () => undefined,
    onChange: () => () => {}, stop: () => {}, invalidate: () => {} };
  const connector = new RemoteConnector({ database: f.store.database, registry: f.registry, owner: f.owner, clock,
    server: { submitRemote: vi.fn(), hasRemoteRequest: () => false },
    secretStorage: { read: async () => 'fixture', write: async () => {}, remove: async () => {} },
    tokenSource: () => token, connect: async () => { throw new PlatformError('retry', 'Offline fixture'); } });
  fixtures.push(() => connector.stop());
  const initialize = connector.outbox.initialize.bind(connector.outbox);
  const commits = vi.spyOn(connector.outbox, 'initialize').mockImplementation((id, items) => {
    initialize(id, items); clock.time += commitMs;
  });
  connector.start();
  await new Promise<void>(resolve => setImmediate(resolve));
  expect(connector.status()).toMatchObject({ state: 'offline', share: 'on-request', configured: true });
  return { ...f, connector, clock, commits, ids, evictedId };
}

it.each([{ commitMs: 0, slice: 8 }, { commitMs: 9, slice: 3 }])('bounds each share-all slice to $slice sessions at $commitMs ms per commit', async ({ commitMs, slice }) => {
  const f = await setup({ commitMs });
  const sharing = f.connector.configure({ action: 'share', share: 'all' });
  expect(f.commits).not.toHaveBeenCalled();
  await sharing;
  expect(f.commits).toHaveBeenCalledTimes(slice);
  for (let done = slice; done < residentCount; done += slice) {
    f.clock.runTurn();
    expect(f.commits).toHaveBeenCalledTimes(Math.min(done + slice, residentCount));
  }
  expect(f.commits.mock.calls.map(([id]) => id).sort()).toEqual([...f.ids].sort());
  expect(f.ids.every(id => f.connector.store.session(id)?.backfilled)).toBe(true);
});

it.each(['stop', 'logout'] as const)('cancels the queued slices on %s', async action => {
  const f = await setup();
  await f.connector.configure({ action: 'share', share: 'all' });
  expect(f.commits).toHaveBeenCalledTimes(8);
  if (action === 'stop') await f.connector.stop();
  else await f.connector.configure({ action: 'logout' });
  expect(f.clock.pending).toBe(0);
  f.clock.runTurn();
  expect(f.commits).toHaveBeenCalledTimes(8);
});

it('skips a queued session after it is unshared', async () => {
  const f = await setup();
  await f.connector.configure({ action: 'share', share: 'all' });
  expect(f.commits).toHaveBeenCalledTimes(8);
  const id = f.ids.find(id => !f.connector.store.session(id)?.backfilled)!;
  f.connector.setShared(id, false);
  f.clock.runTurn(); f.clock.runTurn();
  expect(f.commits.mock.calls.map(([id]) => id).sort()).toEqual(f.ids.filter(session => session !== id).sort());
  expect(f.connector.outbox.pending(id)).toHaveLength(0);
});

it('adds an evicted session to the queue only after it becomes resident', async () => {
  const f = await setup({ evicted: true });
  const id = f.evictedId!;
  expect(f.registry.binding(id)).toBeUndefined();
  await f.connector.configure({ action: 'share', share: 'all' });
  expect(f.commits).toHaveBeenCalledTimes(8);
  f.clock.runTurn();
  expect(f.commits).toHaveBeenCalledTimes(16);
  expect(f.commits.mock.calls.map(([id]) => id)).not.toContain(id);
  await f.registry.restore(id);
  expect(f.commits).toHaveBeenCalledTimes(16);
  f.clock.runTurn();
  expect(f.commits.mock.calls.map(([id]) => id).sort()).toEqual([...f.ids, id].sort());
  expect(f.connector.store.session(id)?.backfilled).toBe(true);
});

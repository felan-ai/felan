import { randomUUID } from 'node:crypto';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { acquireDaemonOwnership } from '../src/daemon/ownership.js';
import { DaemonControlStore } from '../src/daemon/control-store.js';
import type { ControlState } from '../src/daemon/control-state.js';
import { ControlDatabase } from '../src/daemon/persistence.js';

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => { vi.restoreAllMocks(); for (const cleanup of cleanups.splice(0)) await cleanup(); });
type Internals = { validSession: (...args: unknown[]) => boolean; validRequest: (...args: unknown[]) => boolean;
  validInteraction: (...args: unknown[]) => boolean; validResource: (...args: unknown[]) => boolean;
  commit: (change: (state: ControlState) => void) => unknown };

async function fixture(count: number) {
  const directory = await mkdtemp(join(tmpdir(), 'control-commits-'));
  const owner = await acquireDaemonOwnership({ kind: 'isolated', directory, namespaceId: randomUUID() });
  const store = new DaemonControlStore(owner, { now: () => 1_800_000_000_000 });
  cleanups.push(async () => { store.close(); await owner.release(); await rm(directory, { recursive: true, force: true }); });
  const create = (id: string, parent?: { id: string; root: string }) => store.createSession({ id, root: parent?.root ?? id, ...(parent ? { parent: parent.id } : {}), cwd: owner.target.agentDir, piPath: join(owner.target.agentDir, `${id}.jsonl`),
    state: 'open', residency: 'evicted', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, title: id });
  for (let index = 0; index < count; index++) create(`session-${index}`);
  const internal = store as unknown as Internals;
  return { store, create, internal, validate: vi.spyOn(internal, 'validSession') };
}

it.each([4, 128])('validates one replaced session among %i sessions', async count => {
  const { store, validate } = await fixture(count);
  store.updateSession('session-0', { title: 'changed' });
  expect(validate).toHaveBeenCalledTimes(1);
  validate.mockClear(); store.project('session-0', [{ type: 'message', id: 'message', entryId: 'entry', state: 'observed' }]);
  expect(validate).toHaveBeenCalledTimes(1);
});

it('reuses session positions without mapping the session table during an update', async () => {
  const { store } = await fixture(32); const map = Array.prototype.map; let scans = 0;
  const spy = vi.spyOn(Array.prototype, 'map').mockImplementation(function(this: unknown[], ...args: Parameters<typeof map>) {
    if (this[0] && typeof this[0] === 'object' && 'piPath' in this[0]) scans++;
    return map.apply(this, args);
  });
  store.updateSession('session-16', { title: 'changed' }); spy.mockRestore();
  expect(scans).toBe(0); expect(store.sessionMetadata('session-16').title).toBe('changed');
});

it('does not install an appended draft index when the write fails', async () => {
  const { store, create } = await fixture(8); const before = store.session('session-7');
  const write = vi.spyOn(ControlDatabase.prototype, 'write').mockImplementationOnce(() => { throw new Error('injected write failure'); });
  expect(() => create('appended')).toThrow('injected write failure'); write.mockRestore();
  expect(store.findSessionMetadata('appended')).toBeUndefined(); expect(store.session('session-7')).toBe(before);
  store.updateSession('session-7', { title: 'after failure' }); create('appended');
  expect(store.sessionMetadata('appended').title).toBe('appended'); expect(store.sessionMetadata('session-7').title).toBe('after failure');
});

it('validates only changed requests, interactions and resources when session references stay valid', async () => {
  const { store, internal } = await fixture(2);
  const ids = ['01a3185c-5000-7000-8000-000000000001', '01a3185c-5000-7000-8000-000000000002'];
  for (const [index, id] of ids.entries()) {
    const session = `session-${index}`;
    store.admit({ v: 1, id, op: 'prompt', session, params: { text: 'test' } }, 'owner');
    store.putInteraction({ id: `interaction-${index}`, scope: { kind: 'session', session, root: session }, request: { kind: 'input', title: 'Continue?' }, state: 'waiting', createdAt: store.clock });
    store.putResource({ id: `resource-${index}`, session, root: session, kind: 'detached', state: 'running', updatedAt: store.clock });
  }
  const requests = vi.spyOn(internal, 'validRequest'); const interactions = vi.spyOn(internal, 'validInteraction'); const resources = vi.spyOn(internal, 'validResource');
  store.updateSession('session-0', { title: 'changed' });
  expect(requests).not.toHaveBeenCalled(); expect(interactions).not.toHaveBeenCalled(); expect(resources).not.toHaveBeenCalled();
  store.markDispatched(ids[0]!); expect(requests).toHaveBeenCalledTimes(1);
  store.cancelInteraction('interaction-0', 'abort'); expect(interactions).toHaveBeenCalledTimes(1);
  store.putResource({ ...store.resource('resource-0')!, state: 'exited' }); expect(resources).toHaveBeenCalledTimes(1);
});

it('rechecks unchanged descendants when an ancestor changes its root and parent', async () => {
  const { store, create, internal, validate } = await fixture(2);
  const child = create('child', { id: 'session-0', root: 'session-0' }).value;
  create('grandchild', child); validate.mockClear(); const before = store.snapshot();
  expect(() => internal.commit(state => { state.sessions[2] = { ...state.sessions[2]!, root: 'session-1', parent: 'session-1' }; }))
    .toThrow('Session metadata or root lineage is inconsistent.');
  expect(validate).toHaveBeenCalledTimes(4); expect(store.snapshot()).toEqual(before);
});

it('rechecks unchanged continuations when their interaction changes or is removed', async () => {
  const { store, internal } = await fixture(2); const now = store.clock;
  store.putInteraction({ id: 'interaction', scope: { kind: 'session', session: 'session-0', root: 'session-0' }, deferrable: true,
    request: { kind: 'input', title: 'Continue?' }, state: 'waiting', createdAt: now });
  const id = '01a3185c-5000-7000-8000-000000000001'; const answer = { kind: 'input' as const, text: 'yes' };
  store.admit({ v: 1, id, op: 'interaction.answer', session: 'session-0', params: { interactionId: 'interaction', answer } }, 'owner');
  store.answerInteraction(id, answer, 'continuation'); const before = store.snapshot();
  for (const remove of [false, true]) {
    expect(() => internal.commit(state => {
      state.interactions = remove ? [] : [{ id: 'interaction', scope: { kind: 'session', session: 'session-0', root: 'session-0' },
        deferrable: true, request: { kind: 'input', title: 'Continue?' }, state: 'waiting', createdAt: now }];
    })).toThrow('Continuation lacks a committed winning answer.');
    expect(store.snapshot()).toEqual(before);
  }
});

it('rechecks all sessions on append, removal and root or parent changes', async () => {
  const { create, internal, validate } = await fixture(8);
  create('last'); expect(validate).toHaveBeenCalledTimes(9);
  validate.mockClear(); internal.commit(state => { state.sessions = state.sessions.filter(row => row.id !== 'last'); });
  expect(validate).toHaveBeenCalledTimes(8);
  for (const patch of [{ root: 'missing' }, { parent: 'missing' }]) {
    validate.mockClear();
    expect(() => internal.commit(state => { state.sessions[7] = { ...state.sessions[7]!, ...patch }; })).toThrow('Session metadata or root lineage is inconsistent.');
    expect(validate).toHaveBeenCalledTimes(8);
  }
});

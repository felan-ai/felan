import { randomUUID } from 'node:crypto';
import { mkdtemp, readdir, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { acquireDaemonOwnership } from '../src/daemon/ownership.js';
import { DaemonControlStore } from '../src/daemon/control-store.js';
import * as controlState from '../src/daemon/control-state.js';
import type { ContinueRecord } from '../src/daemon/run-hold.js';
import { ControlDatabase, type ControlChanges } from '../src/daemon/persistence.js';
import { execControlDatabase, readControlDatabase, writeControlDatabase, type PersistedControlState } from './fixtures/control-database.js';

const now = 1_800_000_000_000;
const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => { vi.restoreAllMocks(); for (const cleanup of cleanups.splice(0)) await cleanup(); });

async function fixture() {
  const directory = await mkdtemp(join(tmpdir(), 'control-load-'));
  const owner = await acquireDaemonOwnership({ kind: 'isolated', directory, namespaceId: randomUUID() });
  const opened: DaemonControlStore[] = [];
  cleanups.push(async () => { for (const store of opened) store.close(); await owner.release(); await rm(directory, { recursive: true, force: true }); });
  const open = () => { const store = new DaemonControlStore(owner, { now: () => now }); opened.push(store); return store; };
  const store = open();
  for (const id of ['root', 'other']) {
    store.createSession({ id, root: id, cwd: owner.target.agentDir, piPath: join(owner.target.agentDir, `${id}.jsonl`),
      state: 'open', residency: 'evicted', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, title: id });
    store.project(id, [{ type: 'message', id: 'message', entryId: 'entry', state: 'observed' }]);
  }
  const id = '01a3185c-5000-7000-8000-000000000001';
  store.admit({ v: 1, id, op: 'prompt', session: 'root', params: { text: 'test' } }, 'owner');
  store.finishRequest(id, { v: 1, re: id, outcome: 'rejected', error: { code: 'unavailable', message: 'Test outcome', retryable: false } });
  store.putInteraction({ id: 'answer', scope: { kind: 'session', session: 'root', root: 'root' }, deferrable: true,
    request: { kind: 'input', title: 'Continue?' }, state: 'waiting', createdAt: now });
  const answerId = '01a3185c-5000-7000-8000-000000000002'; const answer = { kind: 'input' as const, text: 'yes' };
  store.admit({ v: 1, id: answerId, op: 'interaction.answer', session: 'root', params: { interactionId: 'answer', answer } }, 'owner');
  store.answerInteraction(answerId, answer, 'continuation'); store.transitionContinuation('continuation', 'dispatch_intent'); store.transitionContinuation('continuation', 'completed');
  store.putResource({ id: 'resource', session: 'root', root: 'root', kind: 'detached', state: 'exited', updatedAt: now });
  store.close();
  return { store, owner, open };
}
function committed(store: DaemonControlStore): controlState.ControlState {
  return (store as unknown as { state: controlState.ControlState }).state;
}
function writeState(directory: string, state: controlState.ControlState): void {
  writeControlDatabase(directory, state as unknown as PersistedControlState);
}
function expectFrozen(value: unknown): void {
  if (!value || typeof value !== 'object') return;
  expect(Object.isFrozen(value)).toBe(true);
  for (const child of Object.values(value)) expectFrozen(child);
}

it('validates the stored schema once on reopening', async () => {
  const f = await fixture(); const parse = vi.spyOn(controlState, 'parseControlState');
  f.open(); expect(parse).toHaveBeenCalledTimes(1);
});

it('recovers unchanged loaded rows without serializing or writing any row', async () => {
  const f = await fixture(); const store = f.open(); const rows = committed(store);
  const stringify = vi.spyOn(JSON, 'stringify'); const write = vi.spyOn(ControlDatabase.prototype, 'write');
  const result = store.recover();
  expect(result.revisions).toEqual({}); expect(result.value.changedSessions.size).toBe(0);
  expect(write).not.toHaveBeenCalled(); expect(stringify).not.toHaveBeenCalled();
  for (const table of ['sessions', 'requests', 'interactions', 'continuations', 'resources'] as const) {
    for (const [index, row] of rows[table].entries()) { expect(committed(store)[table][index]).toBe(row); expectFrozen(row); }
  }
});

it('copies only changed recovery rows and preserves their frozen projections and nested inputs', async () => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  state.sessions[0]!.residency = 'warm'; state.sessions[0]!.run = { state: 'running', id: 'run' };
  state.sessions.push({ ...state.sessions[0]!, id: 'child', parent: 'root', piPath: join(f.owner.target.agentDir, 'child.jsonl'),
    execution: { request: { prompt: 'x'.repeat(3072), description: 'Child' }, createdAt: new Date(now - 1000).toISOString(), deliveryId: 'delivery', completionPending: false } });
  writeState(f.store.directory, state);
  const store = f.open(); const before = committed(store); const write = vi.spyOn(ControlDatabase.prototype, 'write');
  const stringify = vi.spyOn(JSON, 'stringify');
  expect(store.recover().value.changedSessions).toEqual(new Set(['root', 'child']));
  const after = committed(store);
  expect(after.sessions[1]).toBe(before.sessions[1]); expect(after.requests[0]).toBe(before.requests[0]);
  expect(after.interactions[0]).toBe(before.interactions[0]); expect(after.resources[0]).toBe(before.resources[0]);
  for (const index of [0, 2]) {
    expect(after.sessions[index]).not.toBe(before.sessions[index]);
    expect(after.sessions[index]!.projections).toBe(before.sessions[index]!.projections);
    expect(Object.isFrozen(after.sessions[index])).toBe(true); expect(Object.isFrozen(after.sessions[index]!.projections[0]!.value)).toBe(true);
  }
  expect(after.sessions[2]!.execution!.request).toBe(before.sessions[2]!.execution!.request);
  expect(Object.isFrozen(after.sessions[2]!.execution)).toBe(true);
  expect(before.sessions[0]!.run.state).toBe('running'); expect(before.sessions[2]!.execution!.completedAt).toBeUndefined();
  expect(write.mock.calls.flatMap(([changes]) => changes.upserts.map(([table, row]) => [table, row.id]))).toEqual([['sessions', 'root'], ['sessions', 'child']]);
  expect(stringify.mock.calls.some(([value]) => before.sessions.some(session => session.projections.includes(value as never)))).toBe(false);
});

it.each(['namespace', 'agentDir', 'schema'] as const)('quarantines a store with invalid %s', async mode => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory);
  if (mode === 'namespace') state.namespace = 'foreign';
  if (mode === 'agentDir') state.agentDir = join(f.owner.target.agentDir, 'foreign');
  if (mode === 'schema') state.sessions[0]!.revision = 'invalid';
  writeControlDatabase(f.store.directory, state);
  const store = f.open(); expect(store.needsRecovery).toBe(false); expect(store.snapshot().sessions).toEqual([]);
  expect((await readdir(store.directory)).filter(name => name.startsWith('control-corrupt-'))).toHaveLength(1);
});

it('deletes repaired rows and all their dependents on recovery without rewriting surviving rows', async () => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  state.sessions[0]!.parent = 'missing';
  state.sessions.push({ ...state.sessions[0]!, id: 'child', parent: 'root', piPath: join(f.owner.target.agentDir, 'child.jsonl') });
  state.interactions[0] = { id: 'answer', scope: { kind: 'session', session: 'root', root: 'root' }, deferrable: true,
    request: { kind: 'input', title: 'Continue?' }, createdAt: now, state: 'answered', resolvedAt: now, responder: 'owner', result: { kind: 'input', text: 'yes' } };
  state.continuations[0]!.phase = 'ready';
  writeState(f.store.directory, state);
  const store = f.open(); expect(store.snapshot().sessions.map(row => row.id)).toEqual(['other']);
  expect(readControlDatabase(store.directory).sessions).toHaveLength(3);
  const write = vi.spyOn(ControlDatabase.prototype, 'write'); store.recover();
  expect(write).toHaveBeenCalledTimes(1); expect(write.mock.calls[0]![0].upserts).toEqual([]);
  expect(readControlDatabase(store.directory)).toEqual(store.snapshot());
  expect(store.snapshot()).toMatchObject({ requests: [], interactions: [], continuations: [], resources: [] });
  expect((await readdir(store.directory)).filter(name => name.startsWith('control-corrupt-'))).toEqual([]);
});

it('persists activity repairs without serializing unchanged projections', async () => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  delete state.sessions[0]!.activityAt; writeState(f.store.directory, state);
  const store = f.open(); const write = vi.spyOn(ControlDatabase.prototype, 'write'); store.recover();
  expect(write.mock.calls[0]![0].upserts.map(([table, row]) => [table, row.id])).toEqual([['sessions', 'root']]);
  expect(readControlDatabase(store.directory).sessions[0]!.activityAt).toBe(now);
});

it('keeps recovery required after a failed recovery commit', async () => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  state.sessions[0]!.residency = 'warm'; writeState(f.store.directory, state);
  const store = f.open(); expect(store.needsRecovery).toBe(true);
  expect(() => store.updateSession('root', { title: 'blocked' })).toThrow(/Recover/);
  const write = vi.spyOn(ControlDatabase.prototype, 'write').mockImplementation((_changes: ControlChanges) => { throw new Error('injected write failure'); });
  expect(() => store.recover()).toThrow('injected write failure'); expect(store.needsRecovery).toBe(true);
  expect(committed(store).sessions[0]!.residency).toBe('warm'); write.mockRestore();
  store.recover(); expect(store.needsRecovery).toBe(false); expect(() => store.recover()).toThrow(/only valid/);
});

it('rejects duplicate identities in a commit', async () => {
  const f = await fixture(); const store = f.open(); store.recover();
  committed(store).sessions.push(committed(store).sessions[0]!);
  expect(() => store.compact()).toThrow(/Duplicate control identities/);
});

it('drops duplicate persisted identities while keeping the first row', async () => {
  const f = await fixture();
  execControlDatabase(f.store.directory, "INSERT INTO sessions SELECT 'duplicate-storage-key', ord + 100, data FROM sessions WHERE id = 'root'");
  const store = f.open(); expect(store.snapshot().sessions.map(row => row.id)).toEqual(['root', 'other']);
  store.recover(); expect(readControlDatabase(store.directory).sessions.map(row => row.id)).toEqual(['root', 'other']);
});

it('repairs swapped projection storage keys without linking the wrong payload objects', async () => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  state.sessions[0]!.projections.push({ key: 'message:second', updatedAt: now,
    value: { type: 'message', id: 'second', entryId: 'second-entry', state: 'observed' } });
  writeState(f.store.directory, state);
  execControlDatabase(f.store.directory, `UPDATE projections SET data = json_set(data, '$.key', CASE id
    WHEN '["root","message:message"]' THEN 'message:second' ELSE 'message:message' END)
    WHERE id IN ('["root","message:message"]', '["root","message:second"]')`);
  const store = f.open(); store.recover();
  expect(readControlDatabase(store.directory)).toEqual(store.snapshot());
  store.project('root', [{ type: 'message', id: 'message', entryId: 'second-entry', state: 'missing' }]);
  const before = store.snapshot(); store.close();
  expect(f.open().snapshot()).toEqual(before);
});

it('keeps lineage checks and activity propagation linear for a reversed deep tree', async () => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  const count = 1024; state.sessions[0]!.activityAt = 0;
  for (let index = 0; index < count; index++) state.sessions.push({ ...state.sessions[0]!, id: `chain-${index}`,
    parent: index === 0 ? 'root' : `chain-${index - 1}`, piPath: join(f.owner.target.agentDir, `chain-${index}.jsonl`), activityAt: index === count - 1 ? now : 0 });
  state.sessions.reverse(); writeState(f.store.directory, state);
  let lookups = 0; let scans = 0;
  const get = Map.prototype.get; const find = Array.prototype.find; const findIndex = Array.prototype.findIndex;
  const getSpy = vi.spyOn(Map.prototype, 'get').mockImplementation(function(this: Map<unknown, unknown>, key: unknown) {
    if (typeof key === 'string' && key.startsWith('chain-')) lookups++;
    return get.call(this, key);
  });
  const scan = (rows: unknown[]) => { if (rows[0] && typeof rows[0] === 'object' && 'piPath' in rows[0]) scans++; };
  const findSpy = vi.spyOn(Array.prototype, 'find').mockImplementation(function(this: unknown[], ...args: Parameters<typeof find>) { scan(this); return find.apply(this, args); });
  const findIndexSpy = vi.spyOn(Array.prototype, 'findIndex').mockImplementation(function(this: unknown[], ...args: Parameters<typeof findIndex>) { scan(this); return findIndex.apply(this, args); });
  let store: DaemonControlStore;
  try { store = f.open(); } finally { getSpy.mockRestore(); findSpy.mockRestore(); findIndexSpy.mockRestore(); }
  expect(scans).toBe(0); expect(lookups).toBeLessThan(count * 30);
  expect(store.snapshot().sessions).toHaveLength(count + 2);
  expect(store.snapshot().sessions.every(session => session.activityAt === now)).toBe(true);
});

it('preserves row ordinals and writes only changed data or order after reopening', async () => {
  const f = await fixture(); const store = f.open(); store.recover();
  for (const id of ['second', 'third']) store.putResource({ id, session: 'root', root: 'root', kind: 'detached', state: 'exited', updatedAt: now });
  const before = (store.database as ControlDatabase).read()!;
  const write = vi.spyOn(ControlDatabase.prototype, 'write');
  store.updateSession('other', { title: 'changed metadata' });
  expect(write.mock.calls[0]![0].upserts.map(([table, row]) => [table, row.id])).toEqual([['sessions', 'other']]);
  const updated = (store.database as ControlDatabase).read()!;
  for (const table of Object.keys(before.rows) as (keyof typeof before.rows)[]) {
    expect(updated.rows[table].map(row => [row.id, row.ord])).toEqual(before.rows[table].map(row => [row.id, row.ord]));
  }
  write.mockClear(); store.putResource({ ...store.resource('resource')!, command: 'updated command' });
  expect(write.mock.calls[0]![0].upserts.map(([table, row]) => [table, row.id])).toEqual([['sessions', 'root'], ['resources', 'resource']]);
  const moved = (store.database as ControlDatabase).read()!;
  expect(moved.rows.resources.map(row => row.id)).toEqual(['second', 'third', 'resource']);
  expect(moved.rows.resources.slice(0, 2)).toEqual(before.rows.resources.slice(1));
  expect(moved.rows.resources[2]!.ord).toBeGreaterThan(Math.max(...Object.values(before.rows).flat().map(row => row.ord)));
});

it('preserves the recovery plan and outcomes for mixed persisted work', async () => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  state.sessions[0]!.residency = 'warm'; state.sessions[0]!.run = { state: 'waiting', id: 'root-run' };
  state.sessions[1]!.residency = 'warm'; state.sessions[1]!.run = { state: 'running', id: 'other-run' };
  state.sessions.push({ ...state.sessions[0]!, id: 'child', parent: 'root', piPath: join(f.owner.target.agentDir, 'child.jsonl'),
    execution: { request: { prompt: 'child', description: 'Child', notifyOnCompletion: true }, createdAt: new Date(now - 1000).toISOString(),
      startedAt: new Date(now - 500).toISOString(), deliveryId: 'delivery', completionPending: false, message: 'Remove this interrupted result' } });
  state.requests[0]!.phase = 'intent'; delete state.requests[0]!.response;
  state.requests[1]!.phase = 'dispatch_intent'; delete state.requests[1]!.response;
  for (const [id, deferrable, expiresAt] of [['wait', false, undefined], ['defer', true, now + 1000], ['expire', true, now]] as const) {
    state.interactions.push({ id, scope: { kind: 'session', session: 'root', root: 'root' }, request: { kind: 'input', title: 'Continue?' },
      state: 'waiting', deferrable, createdAt: now - 1000, ...(expiresAt === undefined ? {} : { expiresAt }) });
  }
  for (const [id, phase] of [['ready', 'ready'], ['dispatched', 'dispatch_intent']] as const) state.continuations.push({
    id, interaction: 'answer', session: 'root', phase, createdAt: now, updatedAt: now });
  state.resources.push({ id: 'detached', session: 'root', root: 'root', kind: 'detached', state: 'reconciling', updatedAt: now - 100 },
    { id: 'foreground', session: 'child', root: 'root', kind: 'foreground', state: 'running', updatedAt: now - 100 });
  writeState(f.store.directory, state);
  const held: ContinueRecord = { version: 1, session: 'other', root: 'other', run: { id: 'other-run' }, leaf: 'leaf', queue: [] };
  const store = f.open(); const plan = store.recover([held]).value;
  expect(plan).toEqual({ resumableContinuations: ['ready'], reconcileDetached: ['detached'], missingResources: ['foreground'],
    restoreSessions: ['root'], continueRuns: [held], changedSessions: new Set(['root', 'other', 'child']),
    changedInteractions: new Map([['wait', 'root'], ['defer', 'root'], ['expire', 'root']]) });
  const recovered = store.snapshot();
  expect(recovered.requests.map(row => [row.phase, row.response?.outcome])).toEqual([['terminal', 'rejected'], ['terminal', 'indeterminate']]);
  expect(recovered.sessions.map(row => [row.residency, row.run.state])).toEqual([['evicted', 'interrupted'], ['evicted', 'running'], ['evicted', 'interrupted']]);
  expect(recovered.sessions[2]!.execution).toEqual({ request: state.sessions[2]!.execution!.request,
    createdAt: new Date(now - 1000).toISOString(), startedAt: new Date(now - 500).toISOString(), deliveryId: 'delivery',
    completedAt: new Date(now).toISOString(), outcome: 'cancelled', error: { code: 'host_shutdown', message: 'Execution was interrupted by daemon restart.' }, completionPending: true });
  expect(recovered.interactions.map(row => row.state)).toEqual(['answered', 'cancelled', 'deferred', 'expired']);
  expect(recovered.continuations.map(row => row.phase)).toEqual(['completed', 'ready', 'indeterminate']);
  expect(recovered.resources.map(row => row.state)).toEqual(['exited', 'reconciling', 'missing']);
  for (const table of ['sessions', 'requests', 'interactions', 'continuations', 'resources'] as const) for (const row of committed(store)[table]) expectFrozen(row);
});

it.each([
  ['request retention', (state: controlState.ControlState) => { state.requests[0]!.retainUntil = 0; }, 'requests'],
  ['request outcome', (state: controlState.ControlState) => { delete state.requests[0]!.response; }, 'requests'],
  ['request response identity', (state: controlState.ControlState) => { state.requests[0]!.response!.re = state.requests[1]!.id; }, 'requests'],
  ['nondurable operation', (state: controlState.ControlState) => { state.requests[0]!.op = 'attach'; }, 'requests'],
  ['interaction root', (state: controlState.ControlState) => { state.interactions[0]!.scope = { kind: 'session', session: 'root', root: 'other' }; }, 'interactions'],
  ['continuation answer', (state: controlState.ControlState) => { state.continuations[0]!.interaction = 'missing'; }, 'continuations'],
  ['resource root', (state: controlState.ControlState) => { state.resources[0]!.root = 'other'; }, 'resources'],
] as const)('drops an inconsistent %s and checks the remaining references', async (_label, mutate, table) => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  mutate(state); writeState(f.store.directory, state);
  const store = f.open(); const repaired = store.snapshot();
  expect(repaired[table]).toHaveLength(state[table].length - 1);
  if (table === 'interactions') expect(repaired.continuations).toEqual([]);
  expect(repaired.sessions.map(session => session.id)).toEqual(['root', 'other']);
  store.recover(); expect(readControlDatabase(store.directory)).toEqual(store.snapshot());
});

it.each(['execution', 'tombstone', 'lineage cycle', 'projection identity'] as const)('drops a session with inconsistent %s and its dependents', async mode => {
  const f = await fixture(); const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  state.sessions.push({ ...state.sessions[0]!, id: 'child', parent: 'root', piPath: join(f.owner.target.agentDir, 'child.jsonl') });
  if (mode === 'execution') state.sessions[0]!.execution = { request: { prompt: 'invalid root execution', description: 'Root' },
    createdAt: new Date(now).toISOString(), deliveryId: 'delivery', completionPending: false };
  if (mode === 'tombstone') state.sessions[0]!.deletedAt = now;
  if (mode === 'lineage cycle') state.sessions[0]!.parent = 'child';
  writeState(f.store.directory, state);
  if (mode === 'projection identity') execControlDatabase(f.store.directory,
    `INSERT INTO projections SELECT '["root","duplicate-storage-key"]', ord + 100, data FROM projections WHERE id = '["root","message:message"]'`);
  const store = f.open();
  expect(store.snapshot()).toMatchObject({ sessions: [{ id: 'other' }], requests: [], interactions: [], continuations: [], resources: [] });
  store.recover(); expect(readControlDatabase(store.directory)).toEqual(store.snapshot());
});

it('drops sessions with missing unowned roots without copying surviving committed views', async () => {
  const f = await fixture(); const directory = await mkdtemp(join(tmpdir(), 'control-unowned-'));
  cleanups.push(() => rm(directory, { recursive: true, force: true }));
  const missing = await realpath(directory); await rm(directory, { recursive: true });
  const state = readControlDatabase(f.store.directory) as unknown as controlState.ControlState;
  state.sessions[0]!.piPath = join(missing, 'root.jsonl'); writeState(f.store.directory, state);
  const store = f.open(); const dropped = store.sessionMetadata('root'); const surviving = store.sessionMetadata('other');
  await store.ownPersistedRoots();
  expect(store.findSessionMetadata('root')).toBeUndefined(); expect(store.sessionMetadata('other')).toBe(surviving);
  expect(store.sessionMetadatas()).toEqual([surviving]); expectFrozen(surviving); expect(dropped.piPath).toBe(join(missing, 'root.jsonl'));
  expect(readControlDatabase(store.directory).sessions.map(row => row.id)).toEqual(['other']);
  store.recover(); store.updateSession('other', { title: 'survived' }); expect(store.sessionMetadata('other').title).toBe('survived');
  expect(surviving.title).toBe('other');
});

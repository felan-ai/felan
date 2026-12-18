import { randomUUID } from 'node:crypto';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { LIMITS } from '@felan-ai/session-protocol';
import { acquireDaemonOwnership } from '../src/daemon/ownership.js';
import { DaemonControlStore } from '../src/daemon/control-store.js';
import { ControlDatabase } from '../src/daemon/persistence.js';

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => { vi.restoreAllMocks(); for (const cleanup of cleanups.splice(0)) await cleanup(); });

async function fixture() {
  const directory = await mkdtemp(join(tmpdir(), 'control-reads-'));
  const owner = await acquireDaemonOwnership({ kind: 'isolated', directory, namespaceId: randomUUID() });
  let now = 1_800_000_000_000; const opened: DaemonControlStore[] = [];
  cleanups.push(async () => { for (const store of opened) store.close(); await owner.release(); await rm(directory, { recursive: true, force: true }); });
  const open = () => { const store = new DaemonControlStore(owner, { now: () => now }); opened.push(store); return store; };
  const store = open();
  const create = (id: string) => store.createSession({ id, root: id, cwd: owner.target.agentDir, piPath: join(owner.target.agentDir, `${id}.jsonl`),
    state: 'open', residency: 'evicted', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, title: id, draft: true });
  create('root'); create('other');
  store.project('root', [{ type: 'message', id: 'message', entryId: 'entry', state: 'observed' }]);
  const request = '01a3185c-5000-7000-8000-000000000001';
  store.admit({ v: 1, id: request, op: 'prompt', session: 'root', params: { text: 'test' } }, 'owner');
  store.putInteraction({ id: 'interaction', scope: { kind: 'session', session: 'root', root: 'root' }, deferrable: true,
    request: { kind: 'input', title: 'Continue?' }, state: 'waiting', createdAt: now });
  return { store, open, create, request, advance: () => { now += LIMITS.requestRetentionMs + 1; } };
}

it('shares frozen committed session, metadata, interaction and request views', async () => {
  const { store, request } = await fixture(); const session = store.session('root'); const metadata = store.sessionMetadata('root');
  expect(store.session('root')).toBe(session);
  expect(store.sessionMetadata('root')).toBe(metadata);
  expect(store.findSessionMetadata('root')).toBe(metadata);
  expect(store.sessionMetadatas().find(row => row.id === 'root')).toBe(metadata);
  expect(store.sessionMetadatas('root')).toEqual([metadata]);
  expect(metadata).not.toHaveProperty('projections'); expect(metadata.run).toBe(session.run);
  expect(store.interactions()[0]).toBe(store.interactions()[0]);
  expect(store.request(request)).toBe(store.request(request));
});

it('rejects mutation of returned views and their nested values', async () => {
  const { store, request } = await fixture();
  expect(() => { (store.sessionMetadata('root').run as { state: string }).state = 'running'; }).toThrow(TypeError);
  expect(() => { (store.session('root') as { title: string }).title = 'mutated'; }).toThrow(TypeError);
  expect(() => { (store.session('root').projections as unknown[]).push({}); }).toThrow(TypeError);
  expect(() => { (store.interactions()[0]!.request as { title: string }).title = 'mutated'; }).toThrow(TypeError);
  expect(() => { (store.interactions() as unknown[]).pop(); }).toThrow(TypeError);
  expect(() => { (store.request(request)!.identity as { bytes: number }).bytes = 0; }).toThrow(TypeError);
  expect(store.sessionMetadata('root').run.state).toBe('idle');
});

it('preserves old views and unchanged sessions across commits and transient revisions', async () => {
  const { store } = await fixture();
  const before = store.sessionMetadata('root'); const row = store.session('root'); const other = store.sessionMetadata('other');
  const interactions = store.interactions();
  store.updateSession('root', { title: 'changed', run: { state: 'running', id: 'run' } });
  expect(store.sessionMetadata('other')).toBe(other); expect(store.session('root')).not.toBe(row);
  expect(store.sessionMetadata('root').title).toBe('changed'); expect(before.title).toBe('root'); expect(row.run.state).toBe('idle');
  expect(store.interactions()[0]).toBe(interactions[0]);
  const changed = store.sessionMetadata('root');
  store.advanceTransientRevision('root'); store.advanceTransientRevision('root');
  expect(store.sessionMetadata('root').revision).toBe(changed.revision + 2); expect(changed.revision).toBe(before.revision + 1);
  expect(store.sessionMetadata('other')).toBe(other);
});

it('indexes session IDs after creation, draft edits, deletion, pruning and reopening', async () => {
  const f = await fixture(); const { store } = f;
  expect(store.findSessionMetadata('missing')).toBeUndefined(); expect(() => store.sessionMetadata('missing')).toThrow('Session not found.');
  f.create('new'); expect(store.sessionMetadata('new').title).toBe('new');
  store.updateSession('new', { title: 'updated' }); expect(store.findSessionMetadata('new')!.title).toBe('updated');
  store.discardDraft('new'); expect(store.sessionMetadata('new').deletedAt).toBeDefined();
  f.advance(); store.compact(); expect(store.findSessionMetadata('new')).toBeUndefined(); expect(() => store.session('new')).toThrow('Session not found.');
  expect(store.sessionMetadata('other').id).toBe('other');
  f.create('new'); store.updateSession('new', { title: 'recreated' }); store.close();
  const reopened = f.open(); expect(reopened.sessionMetadata('new').title).toBe('recreated');
  const view = reopened.sessionMetadata('new'); reopened.recover(); expect(reopened.sessionMetadata('new')).toBe(view);
  reopened.updateSession('new', { title: 'after reopen' }); expect(reopened.findSessionMetadata('new')!.title).toBe('after reopen');
});

it('looks up session IDs without scanning the sessions array', async () => {
  const { store } = await fixture(); const find = Array.prototype.find; let scans = 0;
  vi.spyOn(Array.prototype, 'find').mockImplementation(function(this: unknown[], ...args: Parameters<typeof find>) {
    if (this[0] && typeof this[0] === 'object' && 'piPath' in this[0]) scans++;
    return find.apply(this, args);
  });
  for (let index = 0; index < 10; index++) {
    expect(store.session('other').id).toBe('other'); expect(store.sessionMetadata('root').id).toBe('root');
    expect(store.findSessionMetadata('other')!.id).toBe('other'); expect(store.findSessionMetadata('missing')).toBeUndefined();
  }
  expect(scans).toBe(0);
});

it('preserves interaction and request views when their rows change', async () => {
  const { store, request } = await fixture(); const interactions = store.interactions(); const pending = store.request(request)!;
  store.markDispatched(request); store.cancelInteraction('interaction', 'abort');
  expect(pending.phase).toBe('intent'); expect(store.request(request)!.phase).toBe('dispatch_intent'); expect(store.request(request)).not.toBe(pending);
  expect(interactions[0]!.state).toBe('waiting'); expect(store.interactions()[0]!.state).toBe('cancelled');
});

it('keeps ID positions correct when pruning shifts surviving rows', async () => {
  const f = await fixture(); f.create('last'); f.store.discardDraft('other'); f.advance(); f.store.compact();
  expect(f.store.findSessionMetadata('other')).toBeUndefined();
  f.store.updateSession('last', { title: 'shifted' }); expect(f.store.sessionMetadata('last').title).toBe('shifted');
  expect(f.store.sessionMetadata('root').title).toBe('root');
});

it('keeps committed views and ID lookups after a failed write', async () => {
  const f = await fixture(); const before = f.store.sessionMetadata('root');
  const write = vi.spyOn(ControlDatabase.prototype, 'write').mockImplementationOnce(() => { throw new Error('injected write failure'); });
  expect(() => f.store.updateSession('root', { title: 'not committed' })).toThrow('injected write failure');
  expect(f.store.sessionMetadata('root')).toBe(before); expect(f.store.findSessionMetadata('root')!.title).toBe('root');
  write.mockRestore(); f.store.updateSession('root', { title: 'committed' });
  expect(f.store.sessionMetadata('root').title).toBe('committed'); expect(before.title).toBe('root');
});

it('reads paths, clock and frozen continuations without a snapshot', async () => {
  const { store } = await fixture(); const snapshot = vi.spyOn(store, 'snapshot'); const paths = store.sessionPaths();
  expect(paths).toHaveLength(2); paths.pop(); expect(store.sessionPaths()).toHaveLength(2); expect(store.clock).toBe(1_800_000_000_000);
  const id = '01a3185c-5000-7000-8000-000000000002'; const answer = { kind: 'input' as const, text: 'yes' };
  store.admit({ v: 1, id, op: 'interaction.answer', session: 'root', params: { interactionId: 'interaction', answer } }, 'owner');
  store.answerInteraction(id, answer, 'continuation'); const ready = store.continuation('continuation')!;
  expect(store.continuations()[0]).toBe(ready); expect(store.continuation('missing')).toBeUndefined();
  expect(() => { (ready as { phase: string }).phase = 'completed'; }).toThrow(TypeError);
  expect(() => { (store.continuations() as unknown[]).pop(); }).toThrow(TypeError);
  store.transitionContinuation('continuation', 'dispatch_intent'); expect(ready.phase).toBe('ready');
  expect(store.continuation('continuation')!.phase).toBe('dispatch_intent'); expect(snapshot).not.toHaveBeenCalled();
});

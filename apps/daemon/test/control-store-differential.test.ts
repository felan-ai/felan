import { randomUUID } from 'node:crypto';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it, vi } from 'vitest';
import { LIMITS } from '@felan-ai/session-protocol';
import { acquireDaemonOwnership } from '../src/daemon/ownership.js';
import { DaemonControlStore } from '../src/daemon/control-store.js';
import type { ControlState } from '../src/daemon/control-state.js';
import { ControlDatabase } from '../src/daemon/persistence.js';
import { readControlDatabase } from './fixtures/control-database.js';

// The work is fixed by the seed, and its duration is not: the same run took 5 s on a developer machine, 22 s on a Linux
// runner and 72 s on a Windows runner. The loop checks this budget itself so a slow run reports how far it got.
const BUDGET_MS = 240_000;

it('matches full persistence over seeded operations, failures and recovery', async () => {
  const started = performance.now(); let reopens = 0; let reopenMs = 0;
  const directory = await mkdtemp(join(tmpdir(), 'control-differential-'));
  const owner = await acquireDaemonOwnership({ kind: 'isolated', directory, namespaceId: randomUUID() });
  let now = 1_800_000_000_000; let serial = 0; let seed = 0x9e3779b9; let step = 0;
  const random = (length: number) => { seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5; return (seed >>> 0) % length; };
  const next = (prefix: string) => `${prefix}-${++serial}`;
  const requestId = () => {
    const timestamp = now.toString(16).padStart(12, '0');
    return `${timestamp.slice(0, 8)}-${timestamp.slice(8)}-7000-8000-${(++serial).toString(16).padStart(12, '0')}`;
  };
  const open = (forceFullScan: boolean) => new DaemonControlStore(owner, {
    directory: join(owner.target.agentDir, forceFullScan ? 'full' : 'fast'), now: () => now, forceFullScan,
  });
  let fast = open(false); let full = open(true);
  let fastWrite = vi.spyOn(fast.database as ControlDatabase, 'write'); let fullWrite = vi.spyOn(full.database as ControlDatabase, 'write');
  const successful = new Set<string>(); const failures = new Set<string>(); let commits = 0;
  const both = async (name: string, operation: (store: DaemonControlStore) => unknown) => {
    step++;
    const run = async (store: DaemonControlStore) => {
      try { return { value: await operation(store), error: undefined }; }
      catch (error) { const item = error as Error & { code?: string }; return { value: undefined, error: { class: item.constructor.name, code: item.code, message: item.message } }; }
    };
    const a = await run(fast); const b = await run(full); const label = `step ${step}, ${name}, seed ${seed >>> 0}`;
    expect(a, label).toEqual(b);
    expect(fastWrite.mock.calls, label).toEqual(fullWrite.mock.calls);
    expect((fast.database as ControlDatabase).read(), label).toEqual((full.database as ControlDatabase).read());
    expect(fast.snapshot(), label).toEqual(full.snapshot());
    expect(fast.heldRuns(), label).toEqual(full.heldRuns());
    if (a.error) failures.add(a.error.class); else successful.add(name);
    commits += fastWrite.mock.calls.length;
    fastWrite.mockClear(); fullWrite.mockClear();
    return a;
  };
  const create = async (parent?: { id: string; root: string }, draft = false) => {
    const id = next('session');
    await both('createSession', store => store.createSession({ id, root: parent?.root ?? id, ...(parent ? { parent: parent.id } : {}),
      cwd: owner.target.agentDir, piPath: join(owner.target.agentDir, `${id}.jsonl`), state: 'open', residency: 'evicted',
      run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, title: id, draft }));
    return { id, root: parent?.root ?? id };
  };
  const admit = async (session: string, op: 'prompt' | 'session.delete' = 'prompt', maintenance = false) => {
    const id = requestId();
    await both('admit', store => store.admit({ v: 1, id, session, op, params: op === 'prompt' ? { text: 'test' } : {} }, 'owner', maintenance ? () => {} : undefined));
    return id;
  };
  const rejected = async (id: string) => both('finishRequest', store => store.finishRequest(id, { v: 1, re: id, outcome: 'rejected',
    error: { code: 'unavailable', message: 'Test outcome', retryable: false } }));
  const interaction = async (session: { id: string; root: string }) => {
    const id = next('interaction');
    await both('putInteraction', store => store.putInteraction({ id, scope: { kind: 'session', session: session.id, root: session.root },
      deferrable: true, request: { kind: 'input', title: 'Continue?' }, state: 'waiting', createdAt: now }));
    return id;
  };
  const answer = async (session: string, interactionId: string) => {
    const id = requestId(); const value = { kind: 'input' as const, text: 'yes' }; const continuation = next('continuation');
    await both('admit', store => store.admit({ v: 1, id, session, op: 'interaction.answer', params: { interactionId, answer: value } }, 'owner'));
    await both('answerInteraction', store => store.answerInteraction(id, value, continuation));
    return continuation;
  };
  const reopen = async () => {
    const reopenStarted = performance.now();
    fastWrite.mockRestore(); fullWrite.mockRestore(); fast.close(); full.close(); fast = open(false); full = open(true);
    reopens++; reopenMs += performance.now() - reopenStarted;
    fastWrite = vi.spyOn(fast.database as ControlDatabase, 'write'); fullWrite = vi.spyOn(full.database as ControlDatabase, 'write');
    await both('recover', store => store.recover(store.heldRuns()));
  };
  const internal = (store: DaemonControlStore, change: (state: ControlState) => void) =>
    (store as unknown as { commit: (change: (state: ControlState) => void) => unknown }).commit(change);
  const summary = () => JSON.stringify({ seed: 0x9e3779b9, randomOperations: 2400, mutationCalls: step, commits, reopens,
    reopenMs: Math.round(reopenMs), elapsedMs: Math.round(performance.now() - started) });
  try {
    const root = await create(); await create(root); const draft = await create(undefined, true);
    await both('discardDraft', store => store.discardDraft(draft.id));
    await both('ownPersistedRoots', store => store.ownPersistedRoots());
    for (let index = 0; index < 2400; index++) {
      expect(performance.now() - started, `finished ${index} of 2400 operations: ${summary()}`).toBeLessThan(BUDGET_MS);
      now += random(100);
      const live = fast.snapshot().sessions.filter(row => row.deletedAt === undefined);
      if (!live.length) { await create(); continue; }
      const session = live[random(live.length)]!;
      switch (random(28)) {
        case 0: await create(random(2) ? session : undefined, random(3) === 0); break;
        case 1: await both('updateSession', store => store.updateSession(session.id, { title: `title-${index}`, policy: { ...session.policy, generation: session.policy.generation + 1 } })); break;
        case 2: await both('project', store => store.project(session.id, [{ type: 'message', id: `message-${index % 7}`, entryId: `entry-${index % 7}`, state: 'observed' }], true)); break;
        case 3: await both('reconcilePi', store => store.reconcilePi(session.id, { present: [{ id: 'pi-message', entryId: 'pi-entry' }], absentEntryIds: [`entry-${index % 7}`] })); break;
        case 4:
          await both('advanceTransientRevision', store => store.advanceTransientRevision(session.id));
          await both('advanceTransientRevision', store => store.advanceTransientRevision(session.id)); break;
        case 5: await both('discardDraft', store => store.discardDraft(session.id)); break;
        case 6: {
          const id = await admit(session.id, 'session.delete');
          await both('markSessionDeleted', store => store.markSessionDeleted(id)); await rejected(id); break;
        }
        case 7: {
          await both('updateSession', store => store.updateSession(session.id, { state: 'open', run: { state: 'idle' } }));
          const id = await admit(session.id, 'prompt', random(2) === 0);
          await both('markDispatched', store => store.markDispatched(id));
          await both('finishRequest', store => store.finishRequest(id, { v: 1, re: id, outcome: 'accepted', result: { runId: `run-${index}` } })); break;
        }
        case 8: { const id = await admit(session.id); await both('withdrawRequest', store => store.withdrawRequest(id)); break; }
        case 9: { const id = await admit(session.id); await rejected(id); break; }
        case 10: {
          const id = requestId(); const values = { extensionConfig: { test: { enabled: true } } };
          await both('admit', store => store.admit({ v: 1, id, session: session.id, op: 'config.set', params: { scope: 'session', values } }, 'owner'));
          await both('configureSession', store => store.configureSession(id, values, [])); await rejected(id); break;
        }
        case 11: {
          const id = await interaction(session); await both('deferInteraction', store => store.deferInteraction(id));
          await both('cancelInteraction', store => store.cancelInteraction(id, 'drain')); break;
        }
        case 12: {
          const id = await interaction(session); const continuation = await answer(session.id, id);
          await both('updateSession', store => store.updateSession(session.id, { state: 'open' }));
          await both('transitionContinuation', store => store.transitionContinuation(continuation, 'dispatch_intent'));
          await both('transitionContinuation', store => store.transitionContinuation(continuation, index % 2 ? 'completed' : 'indeterminate')); break;
        }
        case 13: {
          const id = next('resource'); const resource = { id, session: session.id, root: session.root, kind: 'detached' as const, state: 'running' as const, updatedAt: now };
          await both('putResource', store => store.putResource(resource));
          await both('putResource', store => store.putResource({ ...resource, state: 'exited' })); break;
        }
        case 14: {
          const run = `run-${index}`;
          await both('updateSession', store => store.updateSession(session.id, { state: 'open', residency: 'warm', run: { state: 'running', id: run } }));
          await both('interruptSessionRun', store => store.interruptSessionRun(session.id, run)); break;
        }
        case 15: {
          await both('updateSession', store => store.updateSession(session.id, { state: 'open', residency: 'warm', run: { state: 'waiting', id: `run-${index}` } }));
          await both('evictHeldSession', store => store.evictHeldSession(session.id)); break;
        }
        case 16: {
          const transition = (['cancelling', 'idle', 'closed', 'evicted'] as const)[random(4)]!;
          if (transition === 'cancelling') await both('updateSession', store => store.updateSession(session.id, { state: 'open', run: { state: 'running', id: `run-${index}` } }));
          await both('transitionSessionForSafety', store => store.transitionSessionForSafety(session.id, transition)); break;
        }
        case 17: await both('compact', store => store.compact()); break;
        case 18: now += LIMITS.requestRetentionMs + 1; await both('compact', store => store.compact()); break;
        case 19: await reopen(); break;
        case 20: {
          await both('updateSession', store => store.updateSession(session.id, { state: 'open', run: { state: 'running', id: `held-${index}` } }));
          await both('putHeldRuns', store => store.putHeldRuns([{ version: 1, session: session.id, root: session.root, run: { id: `held-${index}` }, leaf: 'leaf', queue: [] }]));
          await reopen(); await both('deleteHeldRuns', store => store.deleteHeldRuns([session.id])); break;
        }
        case 21:
          await both('putHeldRuns', store => store.putHeldRuns([{ version: 1, session: session.id, root: session.root, run: { id: 'run' }, leaf: 'leaf', queue: [] }]));
          await both('clearHeldRuns', store => store.clearHeldRuns()); break;
        case 22: {
          const before = fast.snapshot(); const row = fast.session(session.id);
          fastWrite.mockImplementationOnce(() => { throw new Error('injected write failure'); });
          fullWrite.mockImplementationOnce(() => { throw new Error('injected write failure'); });
          const result = await both('failedWrite', store => store.updateSession(session.id, { title: `failed-${index}` }));
          expect(result.error?.message).toBe('injected write failure'); expect(fast.snapshot()).toEqual(before); expect(fast.session(session.id)).toBe(row); break;
        }
        case 23: await both('invalidCommit', store => internal(store, state => { state.sessions[state.sessions.length - 1] = { ...state.sessions.at(-1)!, root: 'missing' }; })); break;
        case 24: await both('reorder', store => internal(store, state => { state.sessions.reverse(); state.resources.reverse(); })); break;
        case 25: await both('invalidCommit', store => internal(store, state => { if (state.requests[0]) state.requests[0] = { ...state.requests[0], retainUntil: 0 }; })); break;
        case 26: await both('project', store => store.project(session.id, [{ type: 'queue', ids: [], identity: { sha256: 'a'.repeat(64), bytes: 0 } }])); break;
        case 27: {
          const rows = fast.snapshot().resources; const resource = rows[random(rows.length)];
          if (resource) await both('putResource', store => store.putResource({ ...resource, command: `command-${index}` }));
          else await both('ownPersistedRoots', store => store.ownPersistedRoots()); break;
        }
      }
    }
    expect([...successful].sort()).toEqual(['createSession', 'updateSession', 'discardDraft', 'configureSession', 'interruptSessionRun',
      'evictHeldSession', 'transitionSessionForSafety', 'advanceTransientRevision', 'project', 'reconcilePi', 'admit', 'markDispatched',
      'markSessionDeleted', 'withdrawRequest', 'finishRequest', 'putInteraction', 'deferInteraction', 'cancelInteraction', 'answerInteraction',
      'transitionContinuation', 'putResource', 'putHeldRuns', 'deleteHeldRuns', 'clearHeldRuns', 'recover', 'compact', 'ownPersistedRoots', 'reorder', 'invalidCommit'].sort());
    expect(failures).toContain('ControlStoreError'); expect(failures).toContain('Error'); expect(commits).toBeGreaterThan(2000);
    expect(readControlDatabase(fast.directory)).toEqual(readControlDatabase(full.directory));
    console.log(summary());
  } finally { vi.restoreAllMocks(); fast.close(); full.close(); await owner.release(); await rm(directory, { recursive: true, force: true }); }
}, BUDGET_MS + 60_000);

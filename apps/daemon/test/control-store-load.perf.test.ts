import { randomUUID } from 'node:crypto';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it } from 'vitest';
import { requestRetainUntil } from '@felan-ai/session-protocol';
import { acquireDaemonOwnership } from '../src/daemon/ownership.js';
import { DaemonControlStore } from '../src/daemon/control-store.js';
import type { ControlState } from '../src/daemon/control-state.js';
import { writeControlDatabase, type PersistedControlState } from './fixtures/control-database.js';

it('measures opening and recovering a large persisted control store', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'control-load-'));
  const owner = await acquireDaemonOwnership({ kind: 'isolated', directory, namespaceId: randomUUID() });
  const now = 1_800_000_000_000; let store: DaemonControlStore | undefined;
  try {
    store = new DaemonControlStore(owner, { now: () => now });
    const state: ControlState = { version: 1, namespace: owner.target.namespaceId, agentDir: owner.target.agentDir, clock: now,
      sessions: [], requests: [], interactions: [], continuations: [], resources: [] };
    for (let index = 0; index < 3000; index++) {
      const id = `session-${index}`; const root = `session-${index < 400 ? index : index % 400}`;
      state.sessions.push({ id, root, ...(index < 400 ? {} : { parent: root }), cwd: owner.target.agentDir,
        piPath: join(owner.target.agentDir, `${id}.jsonl`), revision: 1, updatedAt: now, activityAt: now,
        state: 'open', residency: 'evicted', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, title: id,
        ...(index < 400 ? {} : { execution: { request: { prompt: 'x'.repeat(3072), description: 'Synthetic completed child' },
          createdAt: new Date(now - 2000).toISOString(), startedAt: new Date(now - 1000).toISOString(), completedAt: new Date(now).toISOString(),
          outcome: 'completed', deliveryId: `delivery-${index}`, completionPending: false } }),
        projections: Array.from({ length: index < 2000 ? 12 : 11 }, (_, projection) => ({ key: `message:${projection}`, updatedAt: now,
          value: { type: 'message', id: `message-${projection}`, entryId: `entry-${projection}`, state: 'observed' } })),
      });
    }
    for (let index = 0; index < 649; index++) state.resources.push({ id: `resource-${index}`, session: `session-${index % 400}`,
      root: `session-${index % 400}`, kind: 'detached', state: 'exited', updatedAt: now });
    for (let index = 0; index < 459; index++) {
      const id = `01a3185c-5000-7000-8000-${index.toString(16).padStart(12, '0')}`;
      state.requests.push({ id, session: `session-${index % 400}`, principal: 'owner', op: 'prompt', admittedAt: now,
        retainUntil: requestRetainUntil(id, now), identity: { sha256: 'a'.repeat(64), bytes: 42 }, phase: 'terminal',
        response: { v: 1, re: id, outcome: 'accepted', result: { runId: `run-${index}` } } });
    }
    store.close(); writeControlDatabase(store.directory, state as unknown as PersistedControlState);
    const start = performance.now(); store = new DaemonControlStore(owner, { now: () => now }); const opened = performance.now();
    const recovery = store.recover(); const recovered = performance.now();
    const snapshot = store.snapshot();
    expect(snapshot.sessions).toHaveLength(3000);
    expect(snapshot.sessions.reduce((count, session) => count + session.projections.length, 0)).toBe(35000);
    expect(recovery.value.changedSessions.size).toBe(0);
    const calls = 100;
    const listingStart = performance.now();
    for (let index = 0; index < calls; index++) store.sessionMetadatas();
    const listingMsPerCall = (performance.now() - listingStart) / calls;
    const lookupStart = performance.now();
    for (let index = 0; index < calls; index++) store.sessionMetadata('session-2999');
    const lookupMsPerCall = (performance.now() - lookupStart) / calls;
    const commitStart = performance.now();
    for (let index = 0; index < calls; index++) store.updateSession('session-0', { title: `title-${index}` });
    const commitMsPerCall = (performance.now() - commitStart) / calls;
    console.log(JSON.stringify({ benchmark: 'control-store-load', sessions: snapshot.sessions.length, projections: 35000,
      resources: snapshot.resources.length, requests: snapshot.requests.length, openMs: opened - start, recoverMs: recovered - opened,
      calls, listingMsPerCall, lookupMsPerCall, commitMsPerCall }));
  } finally { store?.close(); await owner.release(); await rm(directory, { recursive: true, force: true }); }
}, 60_000);

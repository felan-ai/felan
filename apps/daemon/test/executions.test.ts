import { afterEach, describe, expect, it, vi } from 'vitest';
import { readFile, rm, stat, utimes, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createRegistryInteractionBroker } from '../src/daemon/broker.js';
import { createRegistrySessionsService } from '../src/daemon/session-services.js';
import { recoverControlState } from '../src/daemon/control-recovery.js';
import { DaemonControlStore } from '../src/daemon/control-store.js';
import { fixture, fixtures, realFixture, deferred, requestId } from './fixtures/registry.js';
import type { ExecutionHost, ExecutionCompletionNotice } from '../src/daemon/executions.js';

const request = (description = 'task') => ({ prompt: description, description, label: 'general', model: { provider: 'offline', id: 'fixture' } });
afterEach(async () => { for (const cleanup of fixtures.splice(0)) await cleanup(); });
async function completed(host: ExecutionHost, id: string) {
  await vi.waitFor(() => expect(host.getExecution(id)?.status).toBe('completed'));
  await host.settle();
}

describe('questions from subagents', () => {
  const question = { kind: 'select' as const, title: 'Git Push: git push origin main', multiple: false,
    choices: [{ id: '0', title: 'Allow once' }, { id: '1', title: 'Deny' }] };
  async function runningChild() {
    const gate = deferred(); let calls = 0;
    const f = await realFixture(async () => { calls++; if (calls === 1) await gate.promise; }); f.releases.add(gate.resolve);
    const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession(request()); if (!child.ok) throw new Error(child.error.message);
    await vi.waitFor(() => expect(calls).toBe(1));
    const id = child.value.executionId;
    const broker = createRegistryInteractionBroker(f.registry);
    f.registry.subscribeInteractions(interaction => broker.observe(interaction));
    // A client that could answer is attached, so only the rule under test declines the question.
    broker.connected({ principal: 'owner', kind: 'tui', attachment: 'client', sessions: [id], interactionKinds: ['select'] });
    return { ...f, host, id, broker, gate, scope: { kind: 'session' as const, session: id, root: f.root.sessionId } };
  }

  it('declines a question at once and tells the subagent to report to its parent', async () => {
    const f = await runningChild();
    expect(f.broker.canPresent(question, f.scope)).toBe(false);
    await expect(f.broker.request(question, f.scope)).resolves.toEqual({ state: 'cancelled', reason: 'unsupported' });
    expect(f.store.interactions()).toEqual([]);
    f.gate.resolve(); await completed(f.host, f.id);
    const transcript = JSON.stringify(f.registry.binding(f.id)!.runtime.session.messages);
    expect(transcript).toContain(question.title);
    expect(transcript).toContain('tell the parent agent which step needs a person');
    await f.broker.drain();
  });

  it('still asks a person who prompted the subagent session and an editor under strict approvals, until the subagent is cancelled', async () => {
    const f = await runningChild();
    const { run, policy } = f.store.session(f.id);
    const asksPerson = async () => {
      expect(f.broker.canPresent(question, f.scope)).toBe(true);
      const asked = f.broker.request(question, f.scope);
      expect(f.broker.pending()).toHaveLength(1);
      f.broker.cancel(f.broker.pending()[0]!.id, 'abort');
      await expect(asked).resolves.toEqual({ state: 'cancelled', reason: 'abort' });
    };
    f.store.updateSession(f.id, { run: { ...run, origin: { kind: 'tui', attachment: 'client' } } });
    await asksPerson();
    f.store.updateSession(f.id, { run, policy: { effective: 'acp-strict', generation: policy.generation + 1 } });
    await asksPerson();

    const asked = f.broker.request(question, f.scope);
    const cancelled = f.host.cancel(f.id);
    await expect(asked).resolves.toEqual({ state: 'cancelled', reason: 'abort' });
    f.gate.resolve();
    await expect(cancelled).resolves.toMatchObject({ ok: true, value: { status: 'cancelled' } });
    await f.broker.drain();
  });
});

describe('registry-owned executions', () => {
  it('registers queued children before dispatch, caps concurrency and cancels a queue entry without running it', async () => {
    const gate = deferred(); let calls = 0;
    const f = await realFixture(async () => { calls++; if (calls === 1) await gate.promise; });
    f.releases.add(gate.resolve);
    const host = f.registry.executionHost(f.root.sessionId); host.configure({ concurrency: 1 });
    const first = await host.spawnSession(request('first'));
    if (!first.ok) throw new Error(first.error.message);
    await vi.waitFor(() => expect(calls).toBe(1));
    const second = await host.spawnSession(request('queued'));
    if (!second.ok) throw new Error(second.error.message);
    expect(second.value.status).toBe('queued');
    expect(f.store.session(second.value.executionId)).toMatchObject({ parent: f.root.sessionId, execution: { request: { description: 'queued' } } });
    expect(host.listExecutions()).toHaveLength(2);
    await expect(host.cancel(second.value.executionId)).resolves.toMatchObject({ ok: true, value: { status: 'cancelled' } });
    gate.resolve(); await completed(host, first.value.executionId);
    expect(calls).toBe(1);
    await expect(readFile(join(f.owner.target.agentDir, 'executions', f.root.sessionId, 'records.json'))).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('runs ten children at once by default and queues the eleventh', async () => {
    const gate = deferred(); let calls = 0;
    const f = await realFixture(async () => { calls++; await gate.promise; });
    f.releases.add(gate.resolve);
    const host = f.registry.executionHost(f.root.sessionId); host.configure({});
    const ids: string[] = [];
    for (let index = 0; index < 11; index++) {
      const spawned = await host.spawnSession(request(`child ${index}`));
      if (!spawned.ok) throw new Error(spawned.error.message);
      ids.push(spawned.value.executionId);
    }
    await vi.waitFor(() => expect(calls).toBe(10));
    expect(host.getExecution(ids[10]!)?.status).toBe('queued');
    gate.resolve();
    for (const id of ids) await completed(host, id);
    expect(calls).toBe(11);
  });

  it('titles an untitled child from its description without blocking later renames', async () => {
    const f = await realFixture();
    const host = f.registry.executionHost(f.root.sessionId);
    const spawned = await host.spawnSession(request('  Review the\n  scroll fix  '));
    if (!spawned.ok) throw new Error(spawned.error.message);
    const id = spawned.value.executionId;
    await completed(host, id);
    expect(f.store.session(id).title).toBe('Review the scroll fix');
    expect(f.registry.binding(id)!.runtime.session.sessionManager.getSessionName()).toBe('Review the scroll fix');
    expect(await readFile(f.store.session(id).piPath, 'utf8')).toContain('Review the scroll fix');
    f.registry.binding(id)!.runtime.session.setSessionName('Renamed'); f.registry.projection(id).refresh();
    expect(f.store.session(id).title).toBe('Renamed');
    expect(f.store.session(f.root.sessionId).title).not.toBe('Review the scroll fix');
  });

  it('applies session instructions to the root only, not to its child executions', async () => {
    const f = await realFixture();
    const root = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: f.root.runtime.session.model!, instructions: 'Output <no_response/> when silent.' });
    await root.runtime.session.prompt('hello');
    const host = f.registry.executionHost(root.sessionId);
    const child = await host.spawnSession(request()); if (!child.ok) throw new Error(child.error.message);
    await completed(host, child.value.executionId);
    const sections = (session: { messages: readonly unknown[] }) => session.messages.flatMap(message => message && typeof message === 'object'
      && Reflect.get(message, 'role') === 'system' ? [JSON.stringify(Reflect.get(message, 'sections'))] : []);
    expect(sections(root.runtime.session).join()).toContain('Output <no_response/> when silent.');
    const childSession = (await f.registry.restore(child.value.executionId)).runtime.session;
    expect(sections(childSession).length).toBeGreaterThan(0);
    expect(sections(childSession).join()).not.toContain('no_response');
    expect(f.store.session(child.value.executionId).profile?.instructions).toBeUndefined();
  });

  it('renders child instructions as a prompt section and restores them for continued executions', async () => {
    const f = await realFixture(); const host = f.registry.executionHost(f.root.sessionId);
    const instructions = 'Review only the assigned files.';
    const child = await host.spawnSession({ ...request(), appendSystemPrompt: instructions });
    if (!child.ok) throw new Error(child.error.message);
    await completed(host, child.value.executionId);
    const first = f.registry.binding(child.value.executionId)!.runtime.session;
    const childPrompt = `<child_instructions>\n${instructions}\n</child_instructions>`;
    expect(first.agent.state.systemPrompt).toContain(childPrompt);
    expect(first.messages).toContainEqual(expect.objectContaining({ role: 'system', sections: expect.objectContaining({ child_instructions: childPrompt }) }));
    expect(f.root.runtime.session.systemPrompt).not.toContain(instructions);
    expect(await f.registry.evictIdle()).toContain(child.value.executionId);
    expect(await host.steer(child.value.executionId, 'Continue the review.')).toMatchObject({ ok: true });
    await completed(host, child.value.executionId);
    const restored = f.registry.binding(child.value.executionId)!.runtime.session;
    expect(restored).not.toBe(first);
    expect(restored.agent.state.systemPrompt).toContain(childPrompt);
    expect(restored.messages).toContainEqual(expect.objectContaining({ role: 'system', sections: expect.objectContaining({ child_instructions: childPrompt }) }));
  });

  it('derives results and usage from the same child transcript and continues with one canonical identity', async () => {
    const f = await realFixture(); const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession(request()); if (!child.ok) throw new Error(child.error.message);
    await completed(host, child.value.executionId);
    const row = f.store.session(child.value.executionId);
    expect(row.execution).not.toHaveProperty('result'); expect(row.execution).not.toHaveProperty('usage');
    expect(host.getExecution(row.id)).toMatchObject({ result: 'done', usage: { input: 1, output: 1 } });
    expect(await host.steer(row.id, 'continue')).toMatchObject({ ok: true });
    await completed(host, row.id);
    expect(f.store.session(row.id).piPath).toBe(row.piPath);
    expect(host.getExecution(row.id)).toMatchObject({ result: 'done', usage: { input: 2, output: 2 } });
    expect(f.registry.list().filter(item => item.parent === f.root.sessionId)).toHaveLength(1);
  });

  it('scopes controls to direct children, limits depth and cancels descendants as one tree', async () => {
    const gate = deferred(); let calls = 0;
    const f = await realFixture(async () => { calls++; await gate.promise; }); f.releases.add(gate.resolve);
    const host = f.registry.executionHost(f.root.sessionId); host.configure({ concurrency: 2, maxDepth: 2 });
    const child = await host.spawnSession(request('child')); if (!child.ok) throw new Error(child.error.message);
    const nested = host.scopeToSession(child.value.executionId);
    const grandchild = await nested.spawnSession(request('grandchild')); if (!grandchild.ok) throw new Error(grandchild.error.message);
    await vi.waitFor(() => expect(calls).toBe(2));
    expect(await host.getResult(grandchild.value.executionId)).toMatchObject({ ok: false });
    expect(await nested.scopeToSession(grandchild.value.executionId).spawnSession(request('too deep'))).toMatchObject({ ok: false, error: { code: 'depth_exceeded' } });
    expect(host.listExecutions(true)).toHaveLength(2);
    const cancel = host.cancel(child.value.executionId); gate.resolve(); await cancel;
    expect(host.listExecutions(true).map(row => row.status)).toEqual(['cancelled', 'cancelled']);
    expect(await nested.spawnSession(request('after cancellation'))).toMatchObject({ ok: false, error: { code: 'parent_unavailable' } });
  });

  it('reloads only the root while a child runs and delivers the child completion to the reloaded root', async () => {
    const gate = deferred(); let calls = 0;
    const f = await realFixture(async () => { calls++; await gate.promise; }); f.releases.add(gate.resolve);
    const root = f.root.sessionId; const host = f.registry.executionHost(root);
    const stale: ExecutionCompletionNotice[] = []; const delivered: ExecutionCompletionNotice[] = [];
    const detach = host.attachParent({ deliverCompletion: async notice => { stale.push(notice); return 'unavailable'; } });
    const child = await host.spawnSession({ ...request(), notifyOnCompletion: true }); if (!child.ok) throw new Error(child.error.message);
    const id = child.value.executionId; const childBinding = f.registry.binding(id);
    await vi.waitFor(() => expect(calls).toBe(1));
    const open = f.profile.openSession.bind(f.profile);
    // The child finishes while the root has no runtime, as when the old runtime detached before the new one attaches.
    vi.spyOn(f.profile, 'openSession').mockImplementationOnce(async input => {
      detach(); gate.resolve();
      await vi.waitFor(() => expect(f.store.session(id).execution).toMatchObject({ outcome: 'completed', completionPending: true }));
      return open(input);
    });
    const reload = requestId(); f.store.admit({ v: 1, id: reload, op: 'session.reload', session: root, params: {} }, 'client');
    await f.registry.reloadAdmitted(reload, root);
    expect(f.registry.binding(id)).toBe(childBinding);
    f.registry.executionHost(root).attachParent({ deliverCompletion: async notice => { delivered.push(notice); return 'delivered'; } });
    await vi.waitFor(() => expect(f.store.session(id).execution?.completionPending).toBe(false));
    expect(stale).toEqual([]); expect(delivered).toEqual([expect.objectContaining({ executionId: id, status: 'completed', summary: 'done' })]);
  });

  it('keeps a finished child resident until its parent accepts the completion notice', async () => {
    const f = await realFixture(); const host = f.registry.executionHost(f.root.sessionId);
    let accept = false;
    host.attachParent({ deliverCompletion: async () => accept ? 'delivered' : 'queued' });
    const child = await host.spawnSession({ ...request(), notifyOnCompletion: true }); if (!child.ok) throw new Error(child.error.message);
    const id = child.value.executionId;
    await vi.waitFor(() => expect(f.store.session(id).execution).toMatchObject({ outcome: 'completed', completionPending: true }));
    expect(await f.registry.evictIdle()).not.toContain(id);
    accept = true;
    await vi.waitFor(() => expect(f.store.session(id).execution?.completionPending).toBe(false));
    expect(await f.registry.evictIdle()).toContain(id);
  });

  it('retains completion delivery in canonical state until acknowledged, with non-consuming reads', async () => {
    const f = await realFixture(); const host = f.registry.executionHost(f.root.sessionId);
    const notices: ExecutionCompletionNotice[] = [];
    let delivered = false; const acknowledged = deferred();
    const port = { deliverCompletion: async (notice: ExecutionCompletionNotice) => {
      notices.push(notice);
      if (delivered) { acknowledged.resolve(); return 'delivered' as const; }
      return 'queued' as const;
    } };
    host.attachParent(port);
    const child = await host.spawnSession({ ...request(), notifyOnCompletion: true }); if (!child.ok) throw new Error(child.error.message);
    await completed(host, child.value.executionId);
    expect(notices.length).toBeGreaterThanOrEqual(1);
    expect(f.store.session(child.value.executionId).execution?.completionPending).toBe(true);
    await host.getResult(child.value.executionId); await host.getResult(child.value.executionId);
    expect(host.hasPendingWork()).toBe(true);
    delivered = true;
    host.attachParent(port);
    await acknowledged.promise; await host.settle();
    expect(host.getExecution(child.value.executionId)?.completionPending).toBe(false);
    expect(host.hasPendingWork()).toBe(false);
    await host.steer(child.value.executionId, 'again'); await completed(host, child.value.executionId);
    expect(notices.at(-1)?.deliveryId).not.toBe(notices[0]?.deliveryId);
    expect(notices.at(-1)?.summary).toBe('done');
  });

  it('steers queued and running children without starting another execution', async () => {
    const gate = deferred(); let calls = 0;
    const f = await realFixture(async () => { calls++; if (calls === 1) await gate.promise; }); f.releases.add(gate.resolve);
    const host = f.registry.executionHost(f.root.sessionId); host.configure({ concurrency: 1 });
    const first = await host.spawnSession(request('first')); if (!first.ok) throw new Error(first.error.message);
    await vi.waitFor(() => expect(calls).toBe(1));
    const steer = vi.spyOn(f.registry.binding(first.value.executionId)!.runtime.session, 'steer');
    expect(await host.steer(first.value.executionId, 'running guidance')).toMatchObject({ ok: true });
    expect(steer).toHaveBeenCalledWith('running guidance');
    const second = await host.spawnSession(request('second')); if (!second.ok) throw new Error(second.error.message);
    expect(await host.steer(second.value.executionId, 'queued guidance')).toMatchObject({ ok: true });
    gate.resolve(); await completed(host, second.value.executionId);
    expect(JSON.stringify(f.registry.binding(second.value.executionId)!.runtime.session.messages)).toContain('queued guidance');
    expect(host.listExecutions()).toHaveLength(2);
  });

  it('continues a completed child whose idle eviction is in progress without wedging the execution queue', async () => {
    const f = await realFixture(); const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession(request()); if (!child.ok) throw new Error(child.error.message);
    const id = child.value.executionId;
    await completed(host, id);
    const first = f.registry.binding(id)!.runtime.session;
    const eviction = f.registry.evictIdle();
    expect(f.registry.eviction(id)).toBeDefined();
    expect(await host.steer(id, 'Continue after eviction.')).toMatchObject({ ok: true });
    expect(await eviction).toContain(id);
    await completed(host, id);
    const restored = f.registry.binding(id)!.runtime.session;
    expect(restored).not.toBe(first);
    expect(JSON.stringify(restored.messages)).toContain('Continue after eviction.');
    const later = await host.spawnSession(request('later')); if (!later.ok) throw new Error(later.error.message);
    await completed(host, later.value.executionId);
  });

  it('continues a completed child evicted while its steer waits behind another continuation', async () => {
    const f = await realFixture(); const host = f.registry.executionHost(f.root.sessionId);
    const a = await host.spawnSession(request('a')); if (!a.ok) throw new Error(a.error.message);
    const b = await host.spawnSession(request('b')); if (!b.ok) throw new Error(b.error.message);
    await completed(host, a.value.executionId); await completed(host, b.value.executionId);
    expect(await f.registry.evictIdle()).toEqual(expect.arrayContaining([a.value.executionId, b.value.executionId]));
    await f.registry.restore(b.value.executionId);
    const entered = deferred(); const gate = deferred(); f.releases.add(gate.resolve);
    const restore = f.registry.restore.bind(f.registry);
    vi.spyOn(f.registry, 'restore').mockImplementation(async (id, context) => {
      if (id === a.value.executionId) { entered.resolve(); await gate.promise; }
      return restore(id, context);
    });
    const first = host.steer(a.value.executionId, 'continue a');
    await entered.promise;
    const second = host.steer(b.value.executionId, 'continue b');
    const eviction = f.registry.evictIdle();
    expect(f.registry.eviction(b.value.executionId)).toBeDefined();
    gate.resolve();
    expect(await first).toMatchObject({ ok: true });
    expect(await second).toMatchObject({ ok: true });
    expect(await eviction).toContain(b.value.executionId);
    await completed(host, a.value.executionId); await completed(host, b.value.executionId);
    expect(JSON.stringify(f.registry.binding(b.value.executionId)!.runtime.session.messages)).toContain('continue b');
  });

  it('retains timeout diagnostics and joins cancellation before releasing the execution', async () => {
    const gate = deferred();
    const f = await realFixture(async () => gate.promise); f.releases.add(gate.resolve);
    const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession({ ...request(), timeoutMs: 10 }); if (!child.ok) throw new Error(child.error.message);
    await vi.waitFor(() => expect(host.getExecution(child.value.executionId)?.status).toBe('timed_out'));
    expect(host.hasActiveJobs()).toBe(true);
    gate.resolve(); await host.settle();
    expect(host.hasActiveJobs()).toBe(false);
    expect(await host.steer(child.value.executionId, 'retry')).toMatchObject({ ok: false, error: { code: 'not_steerable' } });
  });

  it('acknowledges a completion without consuming ordinary result reads', async () => {
    const f = await realFixture(); const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession({ ...request(), notifyOnCompletion: true }); if (!child.ok) throw new Error(child.error.message);
    await completed(host, child.value.executionId);
    await host.getResult(child.value.executionId);
    expect(host.getExecution(child.value.executionId)?.completionPending).toBe(true);
    await host.getResult(child.value.executionId, { acknowledge: true });
    expect(host.getExecution(child.value.executionId)?.completionPending).toBe(false);
  });

  it('rejects unavailable models and child admission disabled by the parent', async () => {
    const gate = deferred();
    const f = await realFixture(async () => gate.promise); f.releases.add(gate.resolve);
    const host = f.registry.executionHost(f.root.sessionId);
    expect(await host.spawnSession({ ...request(), model: { provider: 'missing', id: 'model' } })).toMatchObject({ ok: false, error: { code: 'unsupported_model' } });
    expect(host.listExecutions()).toEqual([]);
    const child = await host.spawnSession({ ...request(), allowChildren: false }); if (!child.ok) throw new Error(child.error.message);
    expect(await host.scopeToSession(child.value.executionId).spawnSession(request())).toMatchObject({ ok: false, error: { code: 'depth_exceeded' } });
    gate.resolve(); await completed(host, child.value.executionId);
  });

  it('does not requeue a retained child when its parent closes during continuation', async () => {
    const f = await realFixture(); const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession(request()); if (!child.ok) throw new Error(child.error.message);
    await completed(host, child.value.executionId);
    const entered = deferred(); const gate = deferred(); f.releases.add(gate.resolve);
    const restore = f.registry.restore.bind(f.registry);
    vi.spyOn(f.registry, 'restore').mockImplementation(async (id, context) => {
      const binding = await restore(id, context);
      if (id === child.value.executionId) { entered.resolve(); await gate.promise; }
      return binding;
    });
    const continuation = host.steer(child.value.executionId, 'continue');
    await entered.promise;
    const closing = f.registry.close(f.root.sessionId);
    gate.resolve();
    expect(await continuation).toMatchObject({ ok: false });
    await closing;
    expect(f.store.session(child.value.executionId).execution?.outcome).toBe('completed');
  });

  it('blocks idle eviction while a registered child is queued', async () => {
    const f = await fixture(); const root = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' } });
    await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, parentSessionId: root.sessionId, rootSessionId: root.sessionId,
      execution: { request: request(), createdAt: new Date().toISOString(), deliveryId: 'delivery', completionPending: false } });
    expect(await f.registry.evictIdle()).toEqual([]);
    await f.registry.close(root.sessionId);
    expect(f.store.snapshot().sessions.every(row => row.state === 'closed')).toBe(true);
  });

  it('reports interrupted queued and running work on recovery without replaying either', async () => {
    const f = await fixture(); const root = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' } });
    for (const startedAt of [undefined, new Date().toISOString()]) await f.registry.create({ cwd: f.cwd, target: { kind: 'new' },
      parentSessionId: root.sessionId, rootSessionId: root.sessionId,
      execution: { request: { ...request(), notifyOnCompletion: true }, createdAt: new Date().toISOString(), deliveryId: String(startedAt),
        completionPending: false, ...(startedAt ? { startedAt } : {}) } });
    const state = f.store.snapshot(); recoverControlState(state, Date.now());
    expect(state.sessions.filter(row => row.parent).map(row => row.execution)).toEqual([
      expect.objectContaining({ outcome: 'cancelled', completionPending: true, error: { code: 'host_shutdown', message: expect.stringContaining('restart') } }),
      expect.objectContaining({ outcome: 'cancelled', completionPending: true, error: { code: 'host_shutdown', message: expect.stringContaining('restart') } }),
    ]);
  });

  it('reads completed children after reopening the daemon control store without restoring their runtimes', async () => {
    const f = await fixture(); const root = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' } });
    const child = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, parentSessionId: root.sessionId, rootSessionId: root.sessionId,
      execution: { request: request(), createdAt: new Date().toISOString(), deliveryId: 'delivery', completionPending: false,
        completedAt: new Date(Date.now() + 10_000).toISOString(), outcome: 'completed' } });
    await child.runtime.session.prompt('work'); await f.registry.shutdown(); f.store.close();
    const store = new DaemonControlStore(f.owner); const registry = f.createRegistry(store); f.replaceRegistry(registry, store);
    const host = registry.executionHost(root.sessionId);
    expect(registry.binding(child.sessionId)).toBeUndefined();
    expect(host.getExecution(child.sessionId)).toMatchObject({ status: 'completed', result: 'done', usage: { input: 1, output: 1 } });
    expect(registry.binding(child.sessionId)).toBeUndefined();
    await rm(store.session(child.sessionId).piPath);
    expect(host.getExecution(child.sessionId)).not.toHaveProperty('usage');
  });

  it('checks the retained transcript before steering even when its summary is cached', async () => {
    const f = await realFixture(); const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession(request()); if (!child.ok) throw new Error(child.error.message);
    await completed(host, child.value.executionId);
    expect(await f.registry.evictIdle()).toContain(child.value.executionId);
    expect(host.getExecution(child.value.executionId)?.result).toBe('done'); await host.settle();
    const row = f.store.sessionMetadata(child.value.executionId);
    await writeFile(row.piPath, await readFile(row.piPath, 'utf8') + '{"type":"message",broken}\n');
    const restore = vi.spyOn(f.registry, 'restore');
    expect(await host.steer(row.id, 'continue')).toMatchObject({ ok: false, error: { code: 'not_steerable', message: 'The retained execution session is unavailable' } });
    expect(restore).not.toHaveBeenCalled();
  });

  it('parses an unloaded child transcript once per file version instead of on every listing', async () => {
    const f = await fixture(); const root = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' } });
    const child = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, parentSessionId: root.sessionId, rootSessionId: root.sessionId,
      execution: { request: request(), createdAt: new Date().toISOString(), deliveryId: 'delivery', completionPending: false,
        completedAt: new Date(Date.now() + 10_000).toISOString(), outcome: 'completed' } });
    await child.runtime.session.prompt('work'); await f.registry.shutdown(); f.store.close();
    const store = new DaemonControlStore(f.owner); const registry = f.createRegistry(store); f.replaceRegistry(registry, store);
    const host = registry.executionHost(root.sessionId); const path = store.session(child.sessionId).piPath;
    const version = new Date(1_700_000_000_000);
    await utimes(path, version, version);
    expect(host.getExecution(child.sessionId)).toMatchObject({ result: 'done', usage: { input: 1, output: 1 } });
    await writeFile(path, ' '.repeat((await stat(path)).size)); await utimes(path, version, version);
    expect(host.listExecutions(true)).toContainEqual(expect.objectContaining({ sessionId: child.sessionId, result: 'done', usage: expect.objectContaining({ input: 1, output: 1 }) }));
    const changed = new Date(1_700_000_001_000);
    await utimes(path, changed, changed);
    expect(host.getExecution(child.sessionId)).not.toHaveProperty('usage');
  });

  it('exposes canonical results through felan.sessions and publishes live usage invalidations', async () => {
    const f = await realFixture();
    const sessions = createRegistrySessionsService(f.registry, { id: f.root.sessionId, root: f.root.sessionId }, f.cwd);
    const events = vi.fn(); const stop = sessions.subscribe(events);
    const child = await sessions.create(request());
    await completed(f.registry.executionHost(f.root.sessionId), child.id);
    expect((await sessions.executions()).items).toContainEqual(expect.objectContaining({ id: child.id, session: { id: child.id, parent: f.root.sessionId, root: f.root.sessionId }, usage: { input: 1, output: 1, cacheRead: 0, cacheWrite: 0, cacheWrite1h: 0, cost: 0 }, result: { text: 'done', truncated: false } }));
    expect(events).toHaveBeenCalledWith({ kind: 'execution', id: child.id });
    stop();
  });
});

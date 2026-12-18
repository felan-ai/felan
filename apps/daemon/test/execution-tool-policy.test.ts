import { createAssistantMessageEventStream, getCurrentTools } from '@felan-ai/agent-core';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { DaemonControlStore } from '../src/daemon/control-store.js';
import type { ExecutionHost } from '../src/daemon/executions.js';
import { assistant, fixture, fixtures, realFixture } from './fixtures/registry.js';

const excludedTools = ['bash', 'edit', 'write', 'apply_patch'];
const request = { prompt: 'Review the files.', description: 'Review', label: 'reviewer', model: { provider: 'offline', id: 'fixture' } };
afterEach(async () => { for (const cleanup of fixtures.splice(0)) await cleanup(); });

async function completed(host: ExecutionHost, id: string) {
  await vi.waitFor(() => expect(host.getExecution(id)?.status).toBe('completed'));
  await host.settle();
}

function recordRequests(f: Awaited<ReturnType<typeof realFixture>>, toolTurn = false) {
  const requests: string[][] = [];
  const open = f.profile.openSession.bind(f.profile);
  vi.spyOn(f.profile, 'openSession').mockImplementation(async input => {
    const binding = await open(input);
    const agent = binding.runtime.session.agent;
    const stream = agent.streamFunction;
    agent.streamFunction = (model, context, options) => {
      requests.push(getCurrentTools(context.messages).map(tool => tool.name));
      if (toolTurn && requests.length === 1) {
        const result = createAssistantMessageEventStream();
        result.push({ type: 'done', reason: 'toolUse', message: { ...assistant(), stopReason: 'toolUse',
          content: [{ type: 'toolCall', id: 'list-files', name: 'ls', arguments: { path: f.cwd } }] } });
        return result;
      }
      return stream(model, context, options);
    };
    return binding;
  });
  return requests;
}

describe('child session tool exclusions', () => {
  it.each([
    { label: 'excluded tools', exclusions: excludedTools },
    { label: 'no exclusions', exclusions: undefined },
  ])('keeps the allowed tools when a finished child with $label is prompted or continued', async ({ exclusions }) => {
    const f = await realFixture(); const requests = recordRequests(f);
    const allTools = f.root.runtime.session.getActiveToolNames();
    expect(allTools).toEqual(expect.arrayContaining(['bash', 'edit', 'write', 'read']));
    const allowed = allTools.filter(name => !exclusions?.includes(name));
    const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession({ ...request, ...(exclusions ? { excludedTools: exclusions } : {}) });
    if (!child.ok) throw new Error(child.error.message);
    const id = child.value.executionId;
    await completed(host, id);
    expect(requests).toEqual([allowed]);

    const session = f.registry.binding(id)!.runtime.session;
    await session.prompt('Review once more.');
    expect(requests).toEqual([allowed, allowed]);
    expect(session.getActiveToolNames()).toEqual(allowed);
    expect(await host.steer(id, 'Continue the review.')).toMatchObject({ ok: true });
    await completed(host, id);
    expect(requests).toEqual([allowed, allowed, allowed]);
    expect(session.getActiveToolNames()).toEqual(allowed);
  });

  it('keeps exclusions when a completed child is restored after idle eviction', async () => {
    const f = await realFixture(); const requests = recordRequests(f);
    const allowed = f.root.runtime.session.getActiveToolNames().filter(name => !excludedTools.includes(name));
    const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession({ ...request, excludedTools });
    if (!child.ok) throw new Error(child.error.message);
    const id = child.value.executionId;
    await completed(host, id);
    const first = f.registry.binding(id)!.runtime.session;
    expect(await f.registry.evictIdle()).toContain(id);
    const session = (await f.registry.restore(id)).runtime.session;
    expect(session).not.toBe(first);
    expect(f.store.session(id).execution?.request.excludedTools).toEqual(excludedTools);

    await session.prompt('Review after restoration.');
    expect(requests).toEqual([allowed, allowed]);
    expect(session.getActiveToolNames()).toEqual(allowed);
    await f.registry.restore(f.root.sessionId);
    expect(await host.steer(id, 'Continue after restoration.')).toMatchObject({ ok: true });
    await completed(host, id);
    expect(requests).toEqual([allowed, allowed, allowed]);
    expect(session.getActiveToolNames()).toEqual(allowed);
  });

  it('reapplies persisted exclusions after the daemon control store and registry reopen', async () => {
    const f = await fixture(); const requests: string[][] = [];
    const allTools = ['read', 'bash', 'apply_patch'];
    const open = vi.mocked(f.profile.openSession).getMockImplementation()!;
    vi.spyOn(f.profile, 'openSession').mockImplementation(async input => {
      const binding = await open(input); const session = binding.runtime.session;
      let tools = [...allTools];
      const prompt = session.prompt.bind(session);
      session.getActiveToolNames = () => [...tools];
      session.setActiveToolsByName = names => { tools = [...names]; };
      session.prompt = async (...args) => { requests.push([...tools]); await prompt(...args); };
      return binding;
    });
    const root = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' } });
    const host = f.registry.executionHost(root.sessionId);
    const child = await host.spawnSession({ prompt: request.prompt, description: request.description, excludedTools });
    if (!child.ok) throw new Error(child.error.message);
    const id = child.value.executionId;
    await completed(host, id);
    await f.registry.shutdown(); f.store.close();
    const store = new DaemonControlStore(f.owner); const registry = f.createRegistry(store);
    f.replaceRegistry(registry, store);
    expect(store.session(id).execution?.request.excludedTools).toEqual(excludedTools);
    const session = (await registry.restore(id)).runtime.session;

    await session.prompt('Review after restart.');
    expect(requests).toEqual([['read'], ['read']]);
    expect(session.getActiveToolNames()).toEqual(['read']);
    await registry.restore(root.sessionId);
    const restoredHost = registry.executionHost(root.sessionId);
    expect(await restoredHost.steer(id, 'Continue after restart.')).toMatchObject({ ok: true });
    await completed(restoredHost, id);
    expect(requests).toEqual([['read'], ['read'], ['read']]);
    expect(session.getActiveToolNames()).toEqual(['read']);
  });

  it.each([1, 2])('restores only allowed tools after synthesis with a %i-turn limit', async maxTurns => {
    const f = await realFixture(); const requests = recordRequests(f, maxTurns === 2);
    const allowed = f.root.runtime.session.getActiveToolNames().filter(name => !excludedTools.includes(name));
    const host = f.registry.executionHost(f.root.sessionId);
    const child = await host.spawnSession({ ...request, excludedTools, maxTurns });
    if (!child.ok) throw new Error(child.error.message);
    const id = child.value.executionId;
    await completed(host, id);
    const session = f.registry.binding(id)!.runtime.session;
    expect(requests).toEqual(maxTurns === 1 ? [[]] : [allowed, []]);
    expect(JSON.stringify(session.messages)).toContain('Stop using tools. Summarize the work completed');

    await session.prompt('Review after synthesis.');
    expect(requests.at(-1)).toEqual(allowed);
    expect(session.getActiveToolNames()).toEqual(allowed);
  });
});

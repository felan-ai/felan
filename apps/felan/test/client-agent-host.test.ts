import { afterEach, expect, it, vi } from 'vitest';
import type { Execution, Message } from '@felan-ai/session-protocol';
import { ClientAgentHost } from '../src/client/agent-host.js';
import { snapshot } from './client-fixtures.js';

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

const user = (id: string): Message => ({ id, entryId: id, role: 'user', timestamp: 1, content: [{ type: 'text', text: id }] });

async function fixture(paged = false) {
  const parent = { ...snapshot(), executionsGeneration: '1' };
  const child = { ...snapshot(1), session: 'child-session', root: 'session' };
  child.history = { ...child.history, entries: [user('newer')], ...(paged ? { cursor: 'older-page' } : {}) };
  const row: Execution = { id: 'child', parent: 'session', label: 'general', description: 'child', state: 'running', createdAt: new Date(0).toISOString(),
    session: { id: 'child-session', parent: 'session', root: 'session' } };
  const listeners = new Set<() => void>();
  const changed = () => { for (const listener of listeners) listener(); };
  let historyRequests = 0;
  let releaseHistory!: () => void;
  const historyReady = new Promise<void>(resolve => { releaseHistory = resolve; });
  const request = vi.fn(async (op: string) => {
    if (op === 'executions.list') return { outcome: 'accepted', result: { items: [row] } };
    if (op === 'executions.read' || op === 'executions.steer') return { outcome: 'accepted', result: row };
    if (op === 'session.history') {
      historyRequests++;
      if (historyRequests < 8) changed();
      await historyReady;
      return { outcome: 'accepted', result: { revision: child.revision, branch: child.branch, entries: [user('older')] } };
    }
    throw new Error(`Unexpected ${op}`);
  });
  const client = {
    status: 'ready', capabilities: { operations: ['executions.list', 'executions.read', 'executions.steer', 'session.history'] }, request,
    readAttachment: (id: string) => ({ id, state: { status: 'live', snapshot: id === 'session' ? parent : child } }),
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    attach: vi.fn(), detach: vi.fn(),
  } as unknown as ConstructorParameters<typeof ClientAgentHost>[0];
  const host = new ClientAgentHost(client, 'session', () => ({ hideThinking: false, showImages: false, imageWidthCells: 60, outputPad: 1, toolMode: 'grouped' }));
  cleanups.push(async () => { releaseHistory(); await host.dispose(); });
  await host.refresh();
  host.selectAgent('child');
  await Promise.resolve();
  return { host, request, changed, releaseHistory };
}

it('sends one older child history request despite synchronous client notifications', async () => {
  const f = await fixture(true);
  const requests = () => f.request.mock.calls.filter(([op]) => op === 'session.history');
  expect(requests()).toHaveLength(1);
  expect(f.host.getLocalSubagent('child')?.transcriptStatus).toBe('Loading transcript history…');
  f.changed(); f.changed();
  expect(requests()).toHaveLength(1);
  f.releaseHistory();
  await vi.waitFor(() => expect(f.host.getLocalSubagent('child')?.projection?.messages).toHaveLength(2));
  expect(requests()).toHaveLength(1);
});

it('keeps the running child activity and transcript immediately after an accepted steer', async () => {
  const f = await fixture();
  const before = f.host.getLocalSubagent('child')!;
  expect(before.activity).toBe('thinking…');
  expect(before.projection?.messages).toHaveLength(1);
  const observed: unknown[] = [];
  f.host.subscribe(() => { observed.push(f.host.getLocalSubagent('child')); });
  expect(await f.host.steer('child', 'Focus on tests')).toMatchObject({ ok: true });
  expect(f.request).toHaveBeenCalledWith('executions.steer', { executionId: 'child', message: 'Focus on tests' }, { session: 'session' });
  expect(f.host.getLocalSubagent('child')?.activity).toBe(before.activity);
  expect(f.host.getLocalSubagent('child')?.projection).toBe(before.projection);
  expect(observed).not.toHaveLength(0);
  for (const record of observed) expect(record).toMatchObject({ activity: before.activity, projection: before.projection });
});

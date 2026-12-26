import { describe, expect, it, vi } from 'vitest';
import type { ExecutionHost, ExecutionRecord } from '../src/daemon/executions.js';
import { createSessionExecutions } from '../src/daemon/session-executions.js';

function fixture() {
  const record: ExecutionRecord = { executionId: 'execution', parentSessionId: 'root', rootSessionId: 'root',
    label: 'session', description: 'task', status: 'queued', createdAt: '2026-08-24T00:00:00Z' };
  const host = { spawnSession: vi.fn(async () => ({ ok: true as const, value: record })),
    listExecutions: vi.fn(() => [record]), getExecution: vi.fn((id: string) => id === record.executionId ? record : undefined),
    getResult: vi.fn(async () => ({ ok: true as const, value: record })),
    steer: vi.fn(async () => ({ ok: true as const, value: record })), cancel: vi.fn(async () => ({ ok: true as const, value: record })),
    subscribe: vi.fn(() => () => {}) };
  return { record, host, service: createSessionExecutions(host as unknown as ExecutionHost, { id: 'root', root: 'root' }) };
}

describe('Sessions execution adapter', () => {
  it('delegates creation to the existing admitted scheduler without resolving a named agent definition', async () => {
    const f = fixture();
    const input = { prompt: 'work', description: 'task', appendSystemPrompt: 'instructions', model: { provider: 'provider', id: 'model' }, maxTurns: 3 };
    expect(await f.service.create(input)).toMatchObject({ id: 'execution', state: 'queued' });
    expect(f.host.spawnSession).toHaveBeenCalledWith(input, undefined);
    Object.assign(f.record, { sessionId: 'registered-session', status: 'running' });
    expect(await f.service.execution('execution')).toMatchObject({ id: 'execution', session: { id: 'registered-session', root: 'root', parent: 'root' }, state: 'running' });
  });

  it('keeps reads non-consuming and cancellation idempotent for terminal records', async () => {
    const f = fixture();
    expect(await f.service.execution('execution')).toEqual(await f.service.execution('execution'));
    expect(f.host.getResult).toHaveBeenNthCalledWith(1, 'execution', undefined);
    expect(f.host.getResult).toHaveBeenNthCalledWith(2, 'execution', undefined);
    Object.assign(f.record, { status: 'completed', result: 'done', sessionId: 'execution' });
    await f.service.cancel('execution');
    expect(f.host.cancel).not.toHaveBeenCalled();
    expect(await f.service.execution('execution')).toMatchObject({ state: 'completed', result: { text: 'done', truncated: false } });
    await expect(f.service.steer('foreign', 'next')).rejects.toMatchObject({ code: 'inaccessible' });
  });

  it('continues listing pages while running executions change and new ones start, and goes stale only when its last row disappears', async () => {
    const f = fixture();
    const row = (id: string, minute: number): ExecutionRecord => ({ ...f.record, executionId: id, status: 'running', createdAt: `2026-08-24T00:0${minute}:00Z` });
    let rows = [row('a', 1), row('b', 2), row('c', 3), row('d', 4)];
    f.host.listExecutions.mockImplementation(() => rows);
    const first = await f.service.executions({ limit: 2, includeDescendants: true });
    expect(first.items.map(item => item.id)).toEqual(['a', 'b']);
    rows = [{ ...rows[0]!, usage: { input: 9, output: 9, cacheRead: 0, cacheWrite: 0, cacheWrite1h: 0, cost: 1 } }, { ...rows[1]!, status: 'completed' }, rows[2]!, rows[3]!, row('e', 5)];
    const second = await f.service.executions({ limit: 2, includeDescendants: true, cursor: first.nextCursor! });
    expect(second.items.map(item => item.id)).toEqual(['c', 'd']);
    expect((await f.service.executions({ limit: 2, includeDescendants: true, cursor: second.nextCursor! })).items.map(item => item.id)).toEqual(['e']);
    await expect(f.service.executions({ limit: 2, cursor: first.nextCursor! })).rejects.toMatchObject({ code: 'invalid' });
    rows = rows.filter(item => item.executionId !== 'b');
    await expect(f.service.executions({ limit: 2, includeDescendants: true, cursor: first.nextCursor! })).rejects.toMatchObject({ code: 'stale' });
  });

  it.each(['steer', 'cancel'] as const)('stops waiting for a %s that cannot finish once the caller is aborted', async operation => {
    const f = fixture();
    f.host[operation].mockReturnValue(new Promise(() => {}));
    const caller = new AbortController();
    const waiting = operation === 'steer' ? f.service.steer(f.record.executionId, 'focus', { signal: caller.signal })
      : f.service.cancel(f.record.executionId, 'stop', { signal: caller.signal });
    caller.abort();
    await expect(waiting).rejects.toMatchObject({ name: 'AbortError' });
    expect(f.host[operation]).toHaveBeenCalledOnce();
  });

  it('rejects cancelled work before scheduler admission', async () => {
    const f = fixture();
    await expect(f.service.create({ prompt: 'work', description: 'task' }, { signal: AbortSignal.abort() })).rejects.toMatchObject({ name: 'AbortError' });
    expect(f.host.spawnSession).not.toHaveBeenCalled();
  });
});

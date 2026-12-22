import type { SessionUpdate } from '@agentclientprotocol/sdk/unstable';
import { describe, expect, it } from 'vitest';
import { AcpTaskPlan } from '../src/acp/task-plan.js';

const first = { id: 'T-FIRST1', title: 'First task', priority: 1, status: 'pending', createdAt: '2025-01-01T09:00:00.000Z' };
const second = { id: 'T-SECOND', title: 'Second task', priority: 4, status: 'blocked', createdAt: '2025-01-01T10:00:00.000Z' };

describe('ACP task plans', () => {
  it('orders entries by creation time and applies the newest revision per task', () => {
    const updates: SessionUpdate[] = [];
    const plan = new AcpTaskPlan(false, update => updates.push(update));
    plan.collect('TaskList', { revision: 6, tasks: [second, { ...first, status: 'completed' }] });
    plan.collect('TaskCreate', { revision: 1, task: first });
    plan.publish();
    const third = { id: 'T-THIRD1', title: 'Third task', priority: 2, status: 'in_progress', createdAt: '2025-01-01T11:00:00.000Z' };
    plan.collect('TaskGet', { revision: 5, task: third });
    plan.publish();
    plan.collect('TaskUpdate', { revision: 7, task: { ...second, status: 'cancelled' } });
    plan.collect('TaskGet', { revision: 6, task: second });
    plan.publish();
    plan.collect('TaskGet', { revision: 8, task: third });
    plan.publish();
    const a = { content: first.title, priority: 'high', status: 'completed' };
    const b = { content: second.title, priority: 'low', status: 'pending' };
    const c = { content: third.title, priority: 'medium', status: 'in_progress' };
    expect(updates).toEqual([
      { sessionUpdate: 'plan', entries: [a, b] },
      { sessionUpdate: 'plan', entries: [a, b, c] },
      { sessionUpdate: 'plan', entries: [a, c] },
    ]);
  });

  it('ignores malformed results and results that lack a matching task tool call', () => {
    const updates: SessionUpdate[] = [];
    const plan = new AcpTaskPlan(true, update => updates.push(update));
    plan.collect('TaskCreate', { revision: 1, task: first });
    plan.publish();
    for (const [name, details] of [
      [undefined, { revision: 2, task: second }],
      ['OtherTool', { revision: 2, task: second }],
      ['TaskCreate', null],
      ['TaskUpdate', { revision: -1, task: { ...first, status: 'cancelled' } }],
      ['TaskGet', { revision: '2', task: second }],
      ['TaskList', { revision: 2, tasks: second }],
      ['TaskList', { revision: 2, tasks: [second, { ...first, status: 'inactive' }] }],
      ['TaskCreate', { revision: 2, task: { ...second, createdAt: 'pending' } }],
      ['TaskCreate', { revision: 2, task: { ...second, priority: 9 } }],
    ] as const) expect(plan.collect(name, details)).toBe(false);
    plan.publish();
    expect(updates).toEqual([{ sessionUpdate: 'plan_update', plan: { type: 'items', planId: 'tasks', entries: [
      { content: first.title, priority: 'high', status: 'pending' },
    ] } }]);
    plan.collect('TaskUpdate', { revision: 2, task: { ...first, status: 'cancelled' } });
    plan.publish();
    expect(updates.at(-1)).toEqual({ sessionUpdate: 'plan_update', plan: { type: 'items', planId: 'tasks', entries: [] } });
  });
});

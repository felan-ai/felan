import type { PlanEntry, SessionUpdate } from '@agentclientprotocol/sdk/unstable';
import { TASK_STATUS_VALUES } from '@felan-ai/ext-tasks/data';

interface PlanTask {
  id: string;
  createdAt: number;
  entry: PlanEntry | undefined;
}

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function readTask(value: unknown): PlanTask | undefined {
  if (!record(value)) return;
  const { id, title, priority, createdAt } = value;
  const status = TASK_STATUS_VALUES.find(candidate => candidate === value.status);
  if (typeof id !== 'string' || !/^T-[A-Z0-9]{6}$/u.test(id) || typeof title !== 'string' || !title.trim()
    || typeof priority !== 'number' || !Number.isInteger(priority) || priority < 0 || priority > 4
    || typeof createdAt !== 'string' || !status) return;
  const created = Date.parse(createdAt);
  if (!Number.isFinite(created)) return;
  return { id, createdAt: created, entry: status === 'cancelled' ? undefined : {
    content: title,
    priority: priority < 2 ? 'high' : priority === 2 ? 'medium' : 'low',
    status: status === 'blocked' ? 'pending' : status,
  } };
}

export class AcpTaskPlan {
  readonly #tasks = new Map<string, PlanTask & { revision: number }>();
  #published = '[]';

  constructor(private readonly supportsPlan: boolean, private readonly send: (update: SessionUpdate) => void) {}

  collect(name: string | undefined, details: unknown): boolean {
    if (name !== 'TaskCreate' && name !== 'TaskUpdate' && name !== 'TaskGet' && name !== 'TaskList') return false;
    if (!record(details) || typeof details.revision !== 'number' || !Number.isSafeInteger(details.revision) || details.revision < 0) return false;
    const { revision } = details;
    const values = name === 'TaskList' ? details.tasks : [details.task];
    if (!Array.isArray(values)) return false;
    const tasks = values.map(readTask);
    if (!tasks.every(task => task !== undefined)) return false;
    let changed = false;
    for (const task of tasks) {
      const previous = this.#tasks.get(task.id);
      if (previous && previous.revision >= revision) continue;
      this.#tasks.set(task.id, { ...task, revision });
      changed = true;
    }
    return changed;
  }

  publish(): void {
    const entries = [...this.#tasks.values()].sort((a, b) => a.createdAt - b.createdAt).flatMap(task => task.entry ? [task.entry] : []);
    const fingerprint = JSON.stringify(entries);
    if (fingerprint === this.#published) return;
    this.#published = fingerprint;
    this.send(this.supportsPlan ? { sessionUpdate: 'plan_update', plan: { type: 'items', planId: 'tasks', entries } }
      : { sessionUpdate: 'plan', entries });
  }
}

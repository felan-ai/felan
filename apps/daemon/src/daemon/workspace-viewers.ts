import { defineServiceContract } from '@felan-ai/agent-core';

type Listener = (session: string, count: number) => void;

export interface WorkspaceViewers {
  count(session: string): number;
  subscribe(listener: Listener): () => void;
}

export const WORKSPACE_VIEWERS_SERVICE = defineServiceContract<WorkspaceViewers>('felan.workspace-viewers', 1);

export class WorkspaceViewerCounts {
  private counts?: Map<string, number>;
  private listeners?: Set<Listener>;

  readonly service: WorkspaceViewers = Object.freeze({
    count: (session: string) => this.counts?.get(session) ?? 0,
    subscribe: (listener: Listener) => {
      const notify: Listener = (session, count) => listener(session, count);
      const listeners = this.listeners ??= new Set();
      listeners.add(notify);
      return () => { listeners.delete(notify); };
    },
  });

  retain(session: string): () => void {
    this.update(session, this.service.count(session) + 1);
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this.update(session, this.service.count(session) - 1);
    };
  }

  private update(session: string, count: number): void {
    if (count) (this.counts ??= new Map()).set(session, count);
    else this.counts?.delete(session);
    for (const listener of [...this.listeners ?? []]) {
      try { void Promise.resolve(listener(session, count)).catch(() => {}); } catch {}
    }
  }
}

import type { AgentRuntime } from '@felan-ai/agent-core';
import { folderFingerprint, openFolder, type WorkspaceTarget } from './paths.js';
import { WorkspaceProcessScope } from './process-scope.js';

const pollIntervalMs = 2_000;
type Binding = { ready: Promise<void>; processes: WorkspaceProcessScope; pending?: Promise<void>;
  closeNative?: () => void | Promise<void>; timer?: ReturnType<typeof setTimeout> };
interface Watch { owners: Set<object>; binding?: Binding }

export class WorkspaceWatcher {
  private readonly watches = new Map<string, Watch>();
  private readonly retired = new Map<string, Promise<void>>();

  constructor(private readonly lookup: (session: string) => Promise<WorkspaceTarget | undefined>,
    private readonly notify: (session: string) => void, private readonly onActivity?: (session: string, runtime: AgentRuntime) => void) {}

  async start(session: string, owner: object): Promise<void> {
    const watch = this.watches.get(session) ?? { owners: new Set<object>() };
    this.watches.set(session, watch);
    watch.owners.add(owner);
    const binding = watch.binding ?? this.bind(session, watch, () => this.lookup(session));
    try { await binding.ready; }
    catch (error) {
      if (watch.binding === binding) await this.stopSession(session);
      throw error;
    }
  }

  stop(session: string, owner: object): Promise<void> | undefined {
    const watch = this.watches.get(session);
    if (watch?.owners.delete(owner) && !watch.owners.size) return this.stopSession(session);
    return this.retired.get(session);
  }

  stopSession(session: string): Promise<void> | undefined {
    const settled = this.suspend(session);
    this.watches.delete(session);
    return settled;
  }

  suspend(session: string): Promise<void> | undefined {
    const watch = this.watches.get(session);
    const binding = watch?.binding;
    const previous = this.retired.get(session);
    if (!watch || !binding) return previous;
    delete watch.binding;
    clearTimeout(binding.timer);
    const stopped = binding.processes.stop();
    const settled = Promise.allSettled([previous, stopped, binding.pending, binding.closeNative?.()]).then(() => {
      if (this.retired.get(session) === settled) this.retired.delete(session);
    });
    this.retired.set(session, settled);
    return settled;
  }

  refresh(session: string): void {
    if (this.watches.get(session)?.binding) this.notify(session);
  }

  rebind(session: string, target: WorkspaceTarget): void {
    const watch = this.watches.get(session);
    if (!watch || watch.binding) return;
    const binding = this.bind(session, watch, async () => target);
    void binding.ready.then(() => {
      if (watch.binding === binding) this.refresh(session);
    }, () => {
      if (watch.binding === binding) void this.stopSession(session);
    });
  }

  async close(): Promise<void> {
    for (const session of this.watches.keys()) this.stopSession(session);
    await Promise.all(this.retired.values());
  }

  private bind(session: string, watch: Watch, lookup: () => Promise<WorkspaceTarget | undefined>): Binding {
    const processes = new WorkspaceProcessScope();
    const active = () => watch.binding === binding;
    const activity = (target: WorkspaceTarget | undefined) => {
      if (target && active()) this.onActivity?.(session, target.runtime);
    };
    const changed = (target: WorkspaceTarget | undefined) => {
      if (!active()) return;
      this.notify(session);
      activity(target);
    };
    let last: string | null | undefined;
    const poll = async (target: WorkspaceTarget | undefined) => {
      const next = target ? await folderFingerprint({ ...target, processes }) : null;
      if (last !== undefined && last !== next) changed(target);
      last = next;
    };
    const run = async (target: WorkspaceTarget | undefined, operation: () => Promise<void>) => {
      if (!active()) return;
      const runtime = target?.runtime;
      binding.pending = Promise.resolve().then(() => {
        if (active()) return runtime?.passive ? runtime.passive(operation) : operation();
      });
      try { await binding.pending; } finally { delete binding.pending; }
    };
    const schedule = (target: WorkspaceTarget | undefined) => {
      if (!active()) return;
      binding.timer = setTimeout(async () => {
        if (!active()) return;
        try {
          const current = target ?? await this.lookup(session);
          await run(current, () => poll(current));
        } catch { /* Metadata may be unavailable until the folder returns. */ }
        schedule(target);
      }, pollIntervalMs);
      binding.timer.unref();
    };
    const ready = Promise.resolve().then(() => active() ? lookup() : undefined).then(target => run(target, async () => {
      const runtime = target?.runtime;
      if (target && runtime?.watch) {
        const folder = await openFolder({ ...target, processes });
        if (!active()) return;
        if (folder) {
          let close: Binding['closeNative'];
          try { close = await runtime.watch(folder.root, () => changed(target)); }
          catch { /* Startup failure falls back to polling. */ }
          if (close) {
            if (active()) {
              binding.closeNative = close;
              activity(target);
            }
            else await close();
            return;
          }
        }
      }
      if (!active()) return;
      try { await poll(target); }
      catch { /* Metadata can fail while a session is moving or its runtime is being replaced. */ }
      activity(target);
      schedule(target);
    }));
    const binding: Binding = { ready, processes };
    watch.binding = binding;
    return binding;
  }
}

import { folderFingerprint, openFolder, type WorkspaceTarget } from './paths.js';

const pollIntervalMs = 2_000;
type Binding = { ready: Promise<void>; closeNative?: () => void; timer?: ReturnType<typeof setTimeout> };
interface Watch { owners: Set<object>; binding?: Binding }

export class WorkspaceWatcher {
  private readonly watches = new Map<string, Watch>();

  constructor(private readonly lookup: (session: string) => Promise<WorkspaceTarget | undefined>, private readonly notify: (session: string) => void) {}

  async start(session: string, owner: object): Promise<void> {
    const watch = this.watches.get(session) ?? { owners: new Set<object>() };
    this.watches.set(session, watch);
    watch.owners.add(owner);
    const binding = watch.binding ?? this.bind(session, watch);
    try { await binding.ready; }
    catch (error) {
      if (watch.binding === binding) this.stopSession(session);
      throw error;
    }
  }

  stop(session: string, owner: object): void {
    const watch = this.watches.get(session);
    if (watch?.owners.delete(owner) && !watch.owners.size) this.stopSession(session);
  }

  stopSession(session: string): void {
    const watch = this.watches.get(session);
    this.watches.delete(session);
    if (watch) this.unbind(watch);
  }

  refresh(session: string): void {
    if (this.watches.has(session)) this.notify(session);
  }

  rebind(session: string): void {
    const watch = this.watches.get(session);
    if (!watch?.binding?.closeNative) return;
    this.unbind(watch);
    const binding = this.bind(session, watch);
    void binding.ready.then(() => {
      if (watch.binding === binding) this.refresh(session);
    }, () => {
      if (watch.binding === binding) this.stopSession(session);
    });
  }

  close(): void {
    for (const session of this.watches.keys()) this.stopSession(session);
  }

  private unbind(watch: Watch): void {
    const binding = watch.binding;
    delete watch.binding;
    clearTimeout(binding?.timer);
    binding?.closeNative?.();
  }

  private bind(session: string, watch: Watch): Binding {
    const active = () => watch.binding === binding;
    const changed = () => { if (active()) this.notify(session); };
    let last: string | null | undefined;
    const poll = async (target: WorkspaceTarget | undefined) => {
      if (!target) {
        if (last !== undefined && last !== null) changed();
        last = null;
        return;
      }
      try {
        const next = await folderFingerprint(target);
        if (last !== undefined && last !== next) changed();
        last = next;
      } catch {
        // Metadata can fail while a session is moving or its runtime is being replaced.
      }
    };
    const schedule = () => {
      if (!active()) return;
      binding.timer = setTimeout(async () => {
        if (!active()) return;
        try {
          const target = await this.lookup(session);
          if (target?.runtime.passive) await target.runtime.passive(() => poll(target));
          else await poll(target);
        }
        catch { /* The next poll can use a restored runtime. */ }
        schedule();
      }, pollIntervalMs);
      binding.timer.unref();
    };
    const ready = Promise.resolve().then(() => this.lookup(session)).then(async target => {
      if (!active()) return;
      const runtime = target?.runtime;
      const start = async () => {
        if (target && runtime?.watch) {
          const folder = await openFolder(target);
          if (!active()) return;
          if (folder) {
            try {
              const close = await runtime.watch(folder.root, changed);
              if (active()) binding.closeNative = close;
              else close();
              return;
            } catch { /* Startup failure falls back to polling. */ }
          }
        }
        await poll(target);
        schedule();
      };
      await (runtime?.passive ? runtime.passive(start) : start());
    });
    const binding: Binding = { ready };
    watch.binding = binding;
    return binding;
  }
}

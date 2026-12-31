import type { AgentRuntime } from '@felan-ai/agent-core';
import type { PublishedGit } from '@felan-ai/session-protocol';
import { readPublishedGit } from '../workspace/git.js';
import { openFolder } from '../workspace/paths.js';
import { WorkspaceWatcher } from '../workspace/watcher.js';
import { schedule, systemClock, type RemoteClock, type TimerHandle } from './backoff.js';

const refreshIntervalMs = 5_000;
const refreshClock = { ...systemClock, now: () => performance.now() };

interface SessionGitEntry {
  runtime?: AgentRuntime;
  snapshot?: { folder: string; git: PublishedGit };
  watch?: { folders: string[]; watcher: WorkspaceWatcher };
  lastCheck?: number;
  timer?: TimerHandle;
  pending?: Promise<void>;
  dirty?: boolean;
}

type SessionGitListener = (session: string, git: PublishedGit, previous: PublishedGit | undefined) => void;

export class SessionGit {
  private readonly entries = new Map<string, SessionGitEntry>();
  private readonly listeners = new Set<SessionGitListener>();
  private closed = false;

  constructor(private readonly clock: RemoteClock = refreshClock) {}

  get(session: string, folder: string): PublishedGit | undefined {
    const snapshot = this.entries.get(session)?.snapshot;
    if (snapshot?.folder === folder) return { ...snapshot.git };
  }

  observe(listener: SessionGitListener): () => void {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  }

  bind(session: string, runtime: AgentRuntime): Promise<void> | undefined {
    if (this.closed) return;
    const entry = this.entries.get(session) ?? {};
    if (entry.runtime === runtime) return entry.pending;
    this.unbind(session);
    this.entries.set(session, entry);
    entry.runtime = runtime;
    return this.refresh(session);
  }

  unbind(session: string): void {
    const entry = this.entries.get(session);
    if (!entry) return;
    if (entry.timer) this.clock.clearTimeout(entry.timer);
    entry.watch?.watcher.close();
    delete entry.runtime;
    delete entry.timer;
    delete entry.watch;
    delete entry.dirty;
  }

  remove(session: string): void {
    this.unbind(session);
    this.entries.delete(session);
  }

  close(): void {
    this.closed = true;
    for (const session of this.entries.keys()) this.remove(session);
    this.listeners.clear();
  }

  refresh(session: string): Promise<void> | undefined {
    const entry = this.entries.get(session);
    if (!entry?.runtime) return;
    if (entry.pending) { entry.dirty = true; return; }
    if (entry.timer) return;
    const now = this.clock.now();
    const remaining = entry.lastCheck === undefined ? 0 : entry.lastCheck + refreshIntervalMs - now;
    if (remaining > 0) {
      entry.timer = schedule(this.clock, () => { delete entry.timer; this.refresh(session); }, remaining);
    } else {
      entry.lastCheck = now;
      entry.pending = this.read(session, entry, entry.runtime).catch(() => {
        // A missing Git installation or an unavailable runtime must not block session admission or publication.
      }).finally(() => {
        delete entry.pending;
        if (entry.dirty) { delete entry.dirty; this.refresh(session); }
      });
      return entry.pending;
    }
  }

  private async read(session: string, entry: SessionGitEntry, runtime: AgentRuntime): Promise<void> {
    const target = { runtime, folder: runtime.cwd };
    const inspect = async () => {
      const folder = await openFolder(target);
      return folder ? readPublishedGit(folder) : { git: { repository: false }, watchFolders: [target.folder] };
    };
    const { git, watchFolders } = await (runtime.passive ? runtime.passive(inspect) : inspect());
    if (entry.runtime !== runtime) return;
    const watch = this.watch(session, entry, runtime, watchFolders);
    const previous = entry.snapshot;
    if (previous?.folder !== target.folder || JSON.stringify(previous.git) !== JSON.stringify(git)) {
      entry.snapshot = { folder: target.folder, git };
      for (const listener of this.listeners) listener(session, git, previous?.git);
    }
    await watch;
  }

  private watch(session: string, entry: SessionGitEntry, runtime: AgentRuntime, folders: string[]): Promise<unknown> | undefined {
    const previous = entry.watch;
    if (previous && folders.length === previous.folders.length && folders.every((folder, i) => folder === previous.folders[i])) return;
    previous?.watcher.close();
    const watcher = new WorkspaceWatcher(async folder => ({ runtime, folder }), () => this.refresh(session));
    entry.watch = { folders, watcher };
    return Promise.allSettled(folders.map(folder => watcher.start(folder, entry)));
  }
}

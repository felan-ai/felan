import type { AgentRuntime } from '@felan-ai/agent-core';
import type { PublishedGit } from '@felan-ai/session-protocol';
import { readPublishedGit } from '../workspace/git.js';
import { openFolder } from '../workspace/paths.js';
import { schedule, systemClock, type RemoteClock, type TimerHandle } from './backoff.js';

const pollIntervalMs = 5_000;
const minRefreshIntervalMs = 1_000;
const refreshClock = { ...systemClock, now: () => performance.now() };

interface SessionGitEntry {
  binding?: GitBinding;
  snapshot?: { folder: string; git: PublishedGit };
}

interface GitBinding {
  runtime: AgentRuntime;
  lastCheck: number;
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
    if (entry.binding?.runtime === runtime) return entry.binding.pending;
    this.unbind(session);
    this.entries.set(session, entry);
    entry.binding = { runtime, lastCheck: -Infinity };
    return this.refresh(session);
  }

  unbind(session: string): void {
    const entry = this.entries.get(session);
    if (!entry?.binding) return;
    if (entry.binding.timer) this.clock.clearTimeout(entry.binding.timer);
    delete entry.binding;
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
    const binding = entry?.binding;
    if (!entry || !binding) return;
    if (binding.pending) { binding.dirty = true; return binding.pending; }
    const now = this.clock.now();
    const remaining = binding.lastCheck + minRefreshIntervalMs - now;
    if (remaining > 0) {
      this.schedule(session, binding, remaining);
      return;
    }
    if (binding.timer) this.clock.clearTimeout(binding.timer);
    delete binding.timer;
    binding.lastCheck = now;
    binding.pending = this.read(session, entry, binding).catch(() => {
      // A missing Git installation or an unavailable runtime must not block session admission or publication.
    }).finally(() => {
      delete binding.pending;
      if (entry.binding !== binding) return;
      if (binding.dirty) {
        delete binding.dirty;
        this.refresh(session);
      } else {
        this.schedule(session, binding, pollIntervalMs);
      }
    });
    return binding.pending;
  }

  private schedule(session: string, binding: GitBinding, delay: number): void {
    if (binding.timer) this.clock.clearTimeout(binding.timer);
    binding.timer = schedule(this.clock, () => { delete binding.timer; this.refresh(session); }, delay);
  }

  private async read(session: string, entry: SessionGitEntry, binding: GitBinding): Promise<void> {
    const { runtime } = binding;
    const target = { runtime, folder: runtime.cwd };
    const inspect = async () => {
      const folder = await openFolder(target);
      return folder ? readPublishedGit(folder) : { repository: false };
    };
    const git = await (runtime.passive ? runtime.passive(inspect) : inspect());
    if (entry.binding !== binding) return;
    const previous = entry.snapshot;
    if (previous?.folder !== target.folder || JSON.stringify(previous.git) !== JSON.stringify(git)) {
      entry.snapshot = { folder: target.folder, git };
      for (const listener of this.listeners) listener(session, git, previous?.git);
    }
  }
}

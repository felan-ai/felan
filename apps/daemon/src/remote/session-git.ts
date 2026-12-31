import type { AgentRuntime } from '@felan-ai/agent-core';
import type { PublishedGit } from '@felan-ai/session-protocol';
import { readPublishedGit } from '../workspace/git.js';
import { openFolder } from '../workspace/paths.js';
import { WorkspaceProcessScope } from '../workspace/process-scope.js';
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
  processes: WorkspaceProcessScope;
  lastCheck: number;
  timer?: TimerHandle;
  pending?: Promise<void>;
  dirty?: boolean;
}

type SessionGitListener = (session: string, git: PublishedGit, previous: PublishedGit | undefined) => void;

export class SessionGit {
  private readonly entries = new Map<string, SessionGitEntry>();
  private readonly listeners = new Set<SessionGitListener>();
  private readonly retired = new Map<string, Promise<void>>();
  private closing: Promise<void> | undefined;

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
    if (this.closing) return;
    const entry = this.entries.get(session) ?? {};
    if (entry.binding?.runtime === runtime) return entry.binding.pending;
    this.unbind(session);
    this.entries.set(session, entry);
    entry.binding = { runtime, processes: new WorkspaceProcessScope(), lastCheck: -Infinity };
    return this.refresh(session);
  }

  unbind(session: string): Promise<void> | undefined {
    const entry = this.entries.get(session);
    const binding = entry?.binding;
    const previous = this.retired.get(session);
    if (!entry || !binding) return previous;
    if (binding.timer) this.clock.clearTimeout(binding.timer);
    delete entry.binding;
    const stopped = binding.processes.stop();
    const settled = Promise.all([previous, stopped, binding.pending]).then(() => {
      if (this.retired.get(session) === settled) this.retired.delete(session);
    });
    this.retired.set(session, settled);
    return settled;
  }

  remove(session: string): Promise<void> | undefined {
    const settled = this.unbind(session);
    this.entries.delete(session);
    return settled;
  }

  close(): Promise<void> {
    if (this.closing) return this.closing;
    this.listeners.clear();
    for (const session of this.entries.keys()) this.remove(session);
    return this.closing = Promise.all(this.retired.values()).then(() => {});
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
    const target = { runtime, folder: runtime.cwd, processes: binding.processes };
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

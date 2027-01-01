import { isDeepStrictEqual } from 'node:util';
import type { AgentRuntime } from '@felan-ai/agent-core';
import type { PublishedGit } from '@felan-ai/session-protocol';
import type { WorkspaceProcessScope } from '../workspace/process-scope.js';

const staleAfterMs = 5_000;

interface SessionGitEntry {
  binding?: GitBinding;
  snapshot?: { sessionCwd: string; git: PublishedGit };
}

interface GitBinding {
  sessionCwd: string;
  runtime: AgentRuntime;
  processes?: WorkspaceProcessScope;
  lastCheck: number;
  pending?: Promise<void>;
  dirty?: boolean;
}

type SessionGitListener = (session: string) => void;

export class SessionGit {
  private readonly entries = new Map<string, SessionGitEntry>();
  private readonly listeners = new Set<SessionGitListener>();
  private readonly retired = new Map<string, Promise<void>>();
  private closing: Promise<void> | undefined;

  get(session: string, sessionCwd: string): PublishedGit | undefined {
    const snapshot = this.entries.get(session)?.snapshot;
    if (snapshot?.sessionCwd === sessionCwd) return { ...snapshot.git };
  }

  getAndRefresh(session: string, sessionCwd: string): PublishedGit | undefined {
    const binding = this.entries.get(session)?.binding;
    if (binding?.sessionCwd === sessionCwd && !binding.pending && performance.now() - binding.lastCheck >= staleAfterMs) {
      void this.refresh(session);
    }
    return this.get(session, sessionCwd);
  }

  observe(listener: SessionGitListener): () => void {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  }

  bind(session: string, sessionCwd: string, runtime: AgentRuntime): Promise<void> | undefined {
    if (this.closing) return;
    const entry = this.entries.get(session) ?? {};
    if (entry.binding?.runtime === runtime && entry.binding.sessionCwd === sessionCwd) return entry.binding.pending;
    this.unbind(session);
    this.entries.set(session, entry);
    entry.binding = { sessionCwd, runtime, lastCheck: -Infinity };
    return this.refresh(session);
  }

  unbind(session: string): Promise<void> | undefined {
    const entry = this.entries.get(session);
    const binding = entry?.binding;
    const previous = this.retired.get(session);
    if (!entry || !binding) return previous;
    delete entry.binding;
    const stopped = binding.processes?.stop();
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
    binding.pending = (async () => {
      try {
        do {
          binding.dirty = false;
          try { await this.read(session, entry, binding); }
          catch { /* Missing Git or an unavailable runtime must not block session admission or publication. */ }
          binding.lastCheck = performance.now();
        } while (entry.binding === binding && binding.dirty);
      } finally { delete binding.pending; }
    })();
    return binding.pending;
  }

  private async read(session: string, entry: SessionGitEntry, binding: GitBinding): Promise<void> {
    const { runtime, sessionCwd } = binding;
    const inspect = async () => {
      if (entry.binding !== binding) return;
      const [{ openFolder }, { readPublishedGit }, { WorkspaceProcessScope }] = await Promise.all([
        import('../workspace/paths.js'), import('../workspace/git-metadata.js'), import('../workspace/process-scope.js'),
      ]);
      if (entry.binding !== binding) return;
      const processes = binding.processes ??= new WorkspaceProcessScope();
      const folder = await openFolder({ runtime, folder: runtime.cwd, processes });
      return folder ? readPublishedGit(folder) : { repository: false };
    };
    const git = await (runtime.passive ? runtime.passive(inspect) : inspect());
    if (!git || entry.binding !== binding) return;
    const previous = entry.snapshot;
    if (!git.repository && !previous) return;
    entry.snapshot = { sessionCwd, git };
    if (!isDeepStrictEqual(previous?.git, git) || git.repository && previous?.sessionCwd !== sessionCwd) {
      for (const listener of this.listeners) listener(session);
    }
  }
}

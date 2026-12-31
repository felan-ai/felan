import type { AgentRuntime, AgentRuntimeExecOptions } from '@felan-ai/agent-core';

export class WorkspaceProcessScope {
  private readonly abort = new AbortController();
  private readonly pending = new Set<Promise<unknown>>();
  readonly signal = this.abort.signal;

  async exec(runtime: AgentRuntime, command: string, args: readonly string[], options: AgentRuntimeExecOptions) {
    this.signal.throwIfAborted();
    const work = runtime.exec(command, args, { ...options, signal: this.signal });
    this.pending.add(work);
    try { return await work; }
    finally { this.pending.delete(work); }
  }

  async stop(): Promise<void> {
    this.abort.abort();
    await Promise.allSettled(this.pending);
  }
}

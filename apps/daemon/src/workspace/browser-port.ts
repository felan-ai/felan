import type { AgentRuntime } from '@felan-ai/agent-core';

export type PortListener = (port: number | undefined) => void;
interface BrowserPort {
  port: number | undefined;
  listeners: Set<PortListener>;
}
export const reports = new WeakMap<AgentRuntime, Map<string, BrowserPort>>();

export function portState(runtime: AgentRuntime, session: string): BrowserPort {
  const sessions = reports.get(runtime) ?? new Map<string, BrowserPort>();
  reports.set(runtime, sessions);
  const state = sessions.get(session) ?? { port: undefined, listeners: new Set<PortListener>() };
  sessions.set(session, state);
  return state;
}

export function prunePort(runtime: AgentRuntime, session: string, state: BrowserPort): void {
  const sessions = reports.get(runtime);
  if (state.port === undefined && !state.listeners.size && sessions?.get(session) === state) sessions.delete(session);
}

export function reportWorkspaceBrowserPort(runtime: AgentRuntime, session: string, port?: number): void {
  if (port !== undefined && (!Number.isInteger(port) || port < 1 || port > 65_535)) {
    throw new Error('Invalid browser live view port.');
  }
  const state = portState(runtime, session);
  if (state.port !== port) {
    state.port = port;
    for (const listener of [...state.listeners]) listener(port);
  }
  prunePort(runtime, session, state);
}

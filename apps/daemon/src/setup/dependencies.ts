import type { AgentRuntime } from '@felan-ai/agent-core';

export interface SetupDependency {
  id: string;
  extension: string;
  label: string;
  purpose: string;
  description: string;
  timing?: 'start' | 'first-use';
  providesModels?: boolean;
  check(runtime: AgentRuntime): Promise<{ available: boolean; version?: string; reason?: string; source?: 'managed' | 'path' }>;
  install?(runtime: AgentRuntime, progress: (message: string) => void): Promise<unknown>;
}

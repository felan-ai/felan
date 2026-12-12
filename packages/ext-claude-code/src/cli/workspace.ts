import { join } from 'node:path';
import type { AgentRuntime } from '@felan-ai/agent-core';

/** Claude Code runs on the host even when the session workspace lives elsewhere.
 * One local directory suffices because Claude Code keys transcripts by directory and session ID. */
export async function ensureClaudeCodeLocalWorkspace(runtime: AgentRuntime): Promise<string> {
  const storage = runtime.storage('agent');
  const directory = 'claude-code/workspace';
  await storage.mkdir(directory, { recursive: true });
  return join(storage.root, directory);
}

import { createHash } from 'node:crypto';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import type { DaemonTarget } from '@felan-ai/daemon/client';

export function getClientAgentDir(): string { return resolve(process.env.FELAN_AGENT_DIR ?? join(homedir(), '.felan')); }

export function clientDaemonTarget(options: { daemonRuntime?: string; agentDir?: string }): DaemonTarget {
  if (options.daemonRuntime) {
    const directory = resolve(options.daemonRuntime);
    return { kind: 'isolated', directory, namespaceId: `cli-${createHash('sha256').update(directory).digest('hex').slice(0, 32)}`, storeRoots: [directory] };
  }
  return { kind: 'production', agentDir: resolve(options.agentDir ?? getClientAgentDir()), storeRoots: [] };
}

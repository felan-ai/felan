import type { Api, Model } from '@felan-ai/agent-core';
import type { CodexConfig } from './config.js';
import { supportsCodexResponsesRequest } from './model-policy.js';

export type CodexServiceTier = 'default' | 'priority' | 'ultrafast';

function supportsUltrafast(id: string): boolean {
  const match = /^gpt-([1-9]\d*)(?:\.(0|[1-9]\d*))?-(astra|sol)$/u.exec(id);
  if (!match) return false;
  const [, major, minor = '0', family] = match;
  const minimumMinor = family === 'astra' ? 0 : 1;
  return Number(major) > 6 || (Number(major) === 6 && Number(minor) >= minimumMinor);
}

export function resolveCodexServiceTier(
  model: Model<Api> | undefined,
  config: CodexConfig,
): CodexServiceTier | undefined {
  if (!supportsCodexResponsesRequest(model)) return undefined;
  const priority = config.priority ?? (config.fast ? 'fast' : undefined);
  if (priority === 'normal') return 'default';
  if (priority === 'ultrafast' && supportsUltrafast(model!.id)) return 'ultrafast';
  return priority === undefined ? undefined : 'priority';
}

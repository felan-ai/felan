import { isAbsolute } from 'node:path';
import { configField, defineExtensionConfig, resolveExtensionConfigs } from '@felan-ai/agent-core';
import { PROVIDER_ID } from './contracts.js';

export const ANTIGRAVITY_CONFIG = defineExtensionConfig({
  id: PROVIDER_ID,
  title: 'Antigravity',
  fields: {
    enabled: configField.boolean({
      default: true,
      description: 'Offer Antigravity models when the agy CLI is installed. They run under your agy sign-in',
    }),
    pathToAgyExecutable: {
      type: 'string',
      optional: true,
      default: undefined as string | undefined,
      description: 'Absolute path to the agy executable instead of looking it up on PATH',
      validate: (value: unknown) => typeof value === 'string' && isAbsolute(value) && !value.includes('\0')
        ? undefined
        : 'must be an absolute path without NUL bytes',
    },
    contextWindow: {
      type: 'number',
      optional: true,
      default: undefined as number | undefined,
      description: 'Override the estimated context window in tokens for every Antigravity model',
      validate: (value: unknown) => typeof value === 'number' && Number.isInteger(value) && value > 0
        ? undefined
        : 'must be a positive integer',
    },
  },
});

export interface AntigravitySettings {
  readonly enabled: boolean;
  readonly pathToAgyExecutable?: string;
  readonly contextWindow?: number;
}

export function antigravitySettingsFromConfig(values: Readonly<Record<string, unknown>>): AntigravitySettings {
  const resolved = resolveExtensionConfigs([ANTIGRAVITY_CONFIG], [{
    extensionId: ANTIGRAVITY_CONFIG.id,
    source: 'Antigravity settings',
    values,
  }]).get(ANTIGRAVITY_CONFIG.id)!;
  return {
    enabled: resolved.enabled as boolean,
    ...(resolved.pathToAgyExecutable === undefined
      ? {}
      : { pathToAgyExecutable: resolved.pathToAgyExecutable as string }),
    ...(resolved.contextWindow === undefined ? {} : { contextWindow: resolved.contextWindow as number }),
  };
}

import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { configureExtension } from '@felan-ai/agent-core';
import { describe, expect, it } from 'vitest';
import { ANTIGRAVITY_CONFIG, antigravitySettingsFromConfig } from '../src/config.js';

describe('Antigravity settings', () => {
  it('defaults to enabled and omits optional settings', () => {
    expect(ANTIGRAVITY_CONFIG.id).toBe('antigravity');
    expect(antigravitySettingsFromConfig({})).toStrictEqual({ enabled: true });
  });

  it('accepts turning the provider off, an absolute executable path, and a positive integer context window', () => {
    const values = { enabled: false, pathToAgyExecutable: join(tmpdir(), 'agy'), contextWindow: 256_000 };
    const override = configureExtension(ANTIGRAVITY_CONFIG, values);
    expect(antigravitySettingsFromConfig(override.values)).toStrictEqual(values);
  });

  it('rejects invalid values and unknown settings through agent-core validation', () => {
    expect(() => antigravitySettingsFromConfig({ enabled: 'true' })).toThrow('enabled must be a boolean');
    for (const path of ['agy', join(tmpdir(), 'ag\0y')]) {
      expect(() => antigravitySettingsFromConfig({ pathToAgyExecutable: path }))
        .toThrow('pathToAgyExecutable must be an absolute path without NUL bytes');
    }
    for (const contextWindow of [0, -1, 1.5]) {
      expect(() => antigravitySettingsFromConfig({ contextWindow })).toThrow('contextWindow must be a positive integer');
    }
    for (const contextWindow of ['1', Infinity]) {
      expect(() => antigravitySettingsFromConfig({ contextWindow })).toThrow('contextWindow must be a number');
    }
    expect(() => antigravitySettingsFromConfig({ arbitrary: true })).toThrow('unknown field: antigravity.arbitrary');
  });
});

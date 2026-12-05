import { describe, expect, expectTypeOf, it } from 'vitest';
import type { ExtensionAPI } from '@felan-ai/agent-core';
import type { AntigravityModelEntry } from '../src/contracts.js';
import { agyModelId, groupModels, toProviderModels } from '../src/models.js';
import type { AntigravityProviderModel } from '../src/models.js';

describe('groupModels', () => {
  it('groups families at their first tier and preserves singleton and untiered models in first-seen order', () => {
    expect(groupModels([
      { id: 'gemini-4-hydrogen-high', name: 'Gemini 4 (Preview) (High)' },
      { id: 'other', name: 'Other' },
      { id: 'singleton-low', name: 'Singleton (Low)' },
      { id: 'model-medium', name: 'Model (Medium)' },
      { id: 'gemini-4-hydrogen-low', name: 'Gemini 4 (Low)' },
      { id: 'model-xhigh', name: 'Model (XHigh)' },
      { id: 'something-high-preview', name: 'Not a tier suffix' },
    ])).toEqual([
      {
        id: 'gemini-4-hydrogen',
        name: 'Gemini 4 (Preview)',
        tiers: { high: 'gemini-4-hydrogen-high', low: 'gemini-4-hydrogen-low' },
      },
      { id: 'other', name: 'Other', tiers: {} },
      { id: 'singleton-low', name: 'Singleton (Low)', tiers: {} },
      { id: 'model', name: 'Model', tiers: { medium: 'model-medium', xhigh: 'model-xhigh' } },
      { id: 'something-high-preview', name: 'Not a tier suffix', tiers: {} },
    ]);
  });
});

describe('agyModelId', () => {
  const entry: AntigravityModelEntry = {
    id: 'model',
    name: 'Model',
    tiers: { xhigh: 'exact-xhigh-id', medium: 'exact-medium-id', max: 'exact-max-id' },
  };

  it('prefers the requested tier then the nearest lower offered tier', () => {
    expect(agyModelId(entry, 'xhigh')).toBe('exact-xhigh-id');
    expect(agyModelId(entry, 'max')).toBe('exact-max-id');
    expect(agyModelId(entry, 'high')).toBe('exact-medium-id');
    expect(agyModelId({ ...entry, tiers: { low: 'low-id', high: 'high-id' } }, 'max')).toBe('high-id');
  });

  it('uses the lowest offered tier if nothing lower is available or the level is unspecified', () => {
    for (const level of ['off', 'minimal', 'low', undefined, 'unknown']) {
      expect(agyModelId(entry, level)).toBe('exact-medium-id');
    }
  });

  it('returns an untiered model id unchanged', () => {
    expect(agyModelId({ ...entry, id: 'singleton-low', tiers: {} }, 'max')).toBe('singleton-low');
  });
});

describe('toProviderModels', () => {
  const entries = groupModels([
    { id: 'gemini-model-low', name: 'Gemini Model (Low)' },
    { id: 'gemini-model-high', name: 'Gemini Model (High)' },
    { id: 'model', name: 'Model' },
  ]);

  it('returns chat models accepted by the provider registration API', () => {
    type ProviderConfig = Parameters<ExtensionAPI['registerProvider']>[1];
    expectTypeOf<AntigravityProviderModel[]>().toExtend<NonNullable<ProviderConfig['models']>>();
    expect(toProviderModels(entries)).toEqual([
      {
        id: 'gemini-model',
        name: 'Gemini Model',
        reasoning: true,
        thinkingLevelMap: { low: 'low', high: 'high', xhigh: null, max: null },
        input: ['text'],
        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
        maxTokens: 65_536,
        contextWindow: 1_000_000,
      },
      {
        id: 'model',
        name: 'Model',
        reasoning: false,
        input: ['text'],
        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
        maxTokens: 65_536,
        contextWindow: 200_000,
      },
    ]);
  });

  it('allows upper tiers the CLI offers and applies the context override to every model', () => {
    const upperTierModel = { id: 'upper', name: 'Upper', tiers: { xhigh: 'upper-xhigh', max: 'upper-max' } };
    expect(toProviderModels([upperTierModel])[0]?.thinkingLevelMap).toEqual({ xhigh: 'xhigh', max: 'max' });
    expect(toProviderModels(entries, { contextWindow: 640_000 }).map((model) => model.contextWindow))
      .toEqual([640_000, 640_000]);
  });
});

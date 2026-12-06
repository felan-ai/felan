import type { Api, Model } from '@felan-ai/agent-core';
import { AGY_EFFORTS } from './contracts.js';
import type { AgyEffort, AgyModelRow, AntigravityModelEntry } from './contracts.js';

export type AntigravityProviderModel = Pick<Model<Api>,
  'id' | 'name' | 'reasoning' | 'thinkingLevelMap' | 'input' | 'cost' | 'maxTokens' | 'contextWindow'>;

const DISPLAY_TIER_SUFFIX = new RegExp(`\\s*\\((?:${AGY_EFFORTS.join('|')})\\)\\s*$`, 'i');

export function groupModels(rows: readonly AgyModelRow[]): AntigravityModelEntry[] {
  const families = new Map<string, Partial<Record<AgyEffort, string>>>();
  const candidates = rows.map((row) => {
    const tier = AGY_EFFORTS.find((effort) => row.id.endsWith(`-${effort}`));
    if (tier === undefined) return { row, family: row.id };
    const family = row.id.slice(0, -tier.length - 1);
    const tiers = families.get(family) ?? {};
    tiers[tier] = row.id;
    families.set(family, tiers);
    return { row, family, tiers };
  });

  const entries: AntigravityModelEntry[] = [];
  const emittedFamilies = new Set<string>();
  for (const { row, family, tiers } of candidates) {
    if (!tiers || Object.keys(tiers).length < 2) {
      entries.push({ ...row, tiers: {} });
    } else if (!emittedFamilies.has(family)) {
      emittedFamilies.add(family);
      entries.push({ id: family, name: row.name.replace(DISPLAY_TIER_SUFFIX, ''), tiers });
    }
  }
  return entries;
}

export function agyModelId(entry: AntigravityModelEntry, thinkingLevel: string | undefined): string {
  const requestedIndex = AGY_EFFORTS.findIndex((tier) => tier === thinkingLevel);
  let selected: string | undefined;
  for (const [index, tier] of AGY_EFFORTS.entries()) {
    const id = entry.tiers[tier];
    if (id !== undefined && (selected === undefined || index <= requestedIndex)) selected = id;
  }
  return selected ?? entry.id;
}

export function toProviderModels(
  entries: readonly AntigravityModelEntry[],
  options?: { readonly contextWindow?: number },
): AntigravityProviderModel[] {
  return entries.map(({ id, name, tiers }) => {
    const highest = AGY_EFFORTS.reduce((last, tier, index) => tiers[tier] === undefined ? last : index, -1);
    const thinkingLevelMap: NonNullable<AntigravityProviderModel['thinkingLevelMap']> = {};
    for (const [index, tier] of AGY_EFFORTS.entries()) {
      if (tiers[tier] !== undefined) thinkingLevelMap[tier] = tier;
      else if (index > highest) thinkingLevelMap[tier] = null;
    }
    return {
      id,
      name,
      reasoning: highest >= 0,
      ...(highest < 0 ? {} : { thinkingLevelMap }),
      input: ['text'],
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
      maxTokens: 65_536,
      contextWindow: options?.contextWindow ?? (id.startsWith('gemini-') ? 1_000_000 : 200_000),
    };
  });
}

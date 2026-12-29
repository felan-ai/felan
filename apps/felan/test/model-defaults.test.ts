import { builtinProviders } from '@felan-ai/agent-core';
import { DISCRETESTACK_MODELS } from '@felan-ai/ext-discretestack/provider';
import { describe, expect, it } from 'vitest';
import { findPackageJSON } from 'node:module';
import { pathToFileURL } from 'node:url';
import {
  acquireFelanModelDefaults,
  FELAN_DEFAULT_MODEL_PER_PROVIDER,
} from '../src/providers/model-defaults.js';

describe('Felan model defaults', () => {
  it('overrides and restores both composition and UI peer-context copies', async () => {
    const targets = await Promise.all([import.meta.url, import.meta.resolve('@felan-ai/agent-core')].map(async base => {
      const manifest = findPackageJSON('@earendil-works/pi-coding-agent', base);
      expect(manifest).toBeDefined();
      const resolver = await import(new URL('./dist/core/model-resolver.js', pathToFileURL(manifest!)).href);
      return resolver.defaultModelPerProvider as Record<string, string>;
    }));
    const originals = targets.map(target => ({ ...target }));
    const release = await acquireFelanModelDefaults();
    try {
      for (const target of targets) expect(target).toEqual(FELAN_DEFAULT_MODEL_PER_PROVIDER);
    } finally { release(); }
    targets.forEach((target, index) => expect(target).toEqual(originals[index]));
  });

  it('covers every built-in provider, Claude Code and DiscreteStack', () => {
    const builtinModelProviders = builtinProviders().filter((provider) => provider.getModels().length > 0).map(({ id }) => id);
    expect(Object.keys(FELAN_DEFAULT_MODEL_PER_PROVIDER).sort()).toEqual([...builtinModelProviders, 'claude-code', 'discretestack'].sort());
  });

  it('defaults DiscreteStack to its registered Max model', () => {
    expect(FELAN_DEFAULT_MODEL_PER_PROVIDER.discretestack).toBe('discretestack-max');
    expect(DISCRETESTACK_MODELS).toContainEqual(expect.objectContaining({ id: FELAN_DEFAULT_MODEL_PER_PROVIDER.discretestack }));
  });

  it('uses Felan current defaults for the primary frontier providers', () => {
    expect(FELAN_DEFAULT_MODEL_PER_PROVIDER).toMatchObject({
      anthropic: 'claude-opus-5-6',
      azure: 'gpt-6.2-sol',
      'claude-code': 'claude-opus-5-6',
      google: 'gemini-helium',
      'google-vertex': 'gemini-4-hydrogen',
      openai: 'gpt-6.2-sol',
      'openai-codex': 'gpt-6.2-sol',
      'vercel-ai-gateway': 'zai/glm-5.4',
    });
  });

  it('uses available replacements for retired provider defaults', () => {
    expect(FELAN_DEFAULT_MODEL_PER_PROVIDER).toMatchObject({
      'ant-ling': 'Ling-3.1-flash',
      mistral: 'mistral-large-latest',
      radius: 'deepseek-v4.1-flash',
      'cloudflare-workers-ai': '@cf/zai-org/glm-5.3',
      'cloudflare-ai-gateway': 'workers-ai/@cf/zai-org/glm-5.3',
    });
  });

  it('references models in each non-empty built-in catalog', () => {
    for (const provider of builtinProviders()) {
      const models = provider.getModels();
      if (models.length === 0) continue;
      expect(
        models.some(({ id }) => id === FELAN_DEFAULT_MODEL_PER_PROVIDER[provider.id]),
        `${provider.id}/${FELAN_DEFAULT_MODEL_PER_PROVIDER[provider.id]} is not in the built-in catalog`,
      ).toBe(true);
    }
  });

  it('overrides the Pi defaults used by startup and login', async () => {
    const piEntry = import.meta.resolve('@earendil-works/pi-coding-agent');
    const resolverUrl = new URL('./core/model-resolver.js', piEntry);
    const resolver = await import(resolverUrl.href) as {
      readonly defaultModelPerProvider: Record<string, string>;
    };
    const original = { ...resolver.defaultModelPerProvider };
    const releaseFirst = await acquireFelanModelDefaults();
    const releaseSecond = await acquireFelanModelDefaults();
    try {
      expect(resolver.defaultModelPerProvider).toEqual(FELAN_DEFAULT_MODEL_PER_PROVIDER);
      expect(resolver.defaultModelPerProvider.openai).toBe('gpt-6.2-sol');
      expect(resolver.defaultModelPerProvider['openai-codex']).toBe('gpt-6.2-sol');
      releaseFirst();
      expect(resolver.defaultModelPerProvider).toEqual(FELAN_DEFAULT_MODEL_PER_PROVIDER);
    } finally {
      releaseFirst();
      releaseSecond();
    }
    expect(resolver.defaultModelPerProvider).toEqual(original);
  });
});

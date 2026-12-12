import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { HostAgentRuntime, ModelRuntime, type HostRuntimeService } from '@felan-ai/agent-core';
import { isAntigravityReady } from '@felan-ai/ext-antigravity';
import { afterEach, expect, it, vi } from 'vitest';
import * as dependencies from '../../src/providers/dependencies.js';
import { createLocalModelRuntime } from '../../src/providers/local-model-runtime.js';
import { createLocalSessionRuntime } from '../../src/providers/session-runtime.js';

vi.mock('@felan-ai/ext-antigravity', async importOriginal => ({
  ...await importOriginal<typeof import('@felan-ai/ext-antigravity')>(), isAntigravityReady: vi.fn(),
}));

afterEach(() => vi.restoreAllMocks());

it('initializes process settings before a model runtime can discover models or authenticate', async () => {
  const order: string[] = [];
  const models = {} as ModelRuntime;
  vi.spyOn(ModelRuntime, 'create').mockImplementation(async () => { order.push('models'); return models; });
  const initialize = vi.fn(async () => {
    order.push('process');
    return { diagnostics: [], assertConfiguration: () => [] };
  });
  expect(await createLocalModelRuntime('/fixture', undefined, initialize)).toBe(models);
  expect(order).toEqual(['process', 'models']);
  expect(initialize).toHaveBeenCalledExactlyOnceWith('/fixture');
});

it('initializes the configured session provider once before startup model discovery', async () => {
  const initialize = vi.fn(async () => ({ diagnostics: [], assertConfiguration: () => [] }));
  const create = vi.spyOn(ModelRuntime, 'create').mockImplementation(async () => {
    expect(initialize).toHaveBeenCalledOnce();
    return {} as ModelRuntime;
  });
  const runtime = createLocalSessionRuntime({ initializeProcess: initialize, runtimeService: {} as HostRuntimeService });
  await runtime.createModelRuntime('/fixture');
  await runtime.createModelRuntime('/fixture');
  expect(initialize).toHaveBeenCalledExactlyOnceWith(resolve('/fixture'));
  expect(create).toHaveBeenCalledTimes(2);
  await expect(runtime.createModelRuntime('/other')).rejects.toThrow('restart');
  expect(create).toHaveBeenCalledTimes(2);
});

async function createDiscreteStackHost(agentDir: string, settingsJson?: string) {
  if (settingsJson !== undefined) await writeFile(join(agentDir, 'settings.json'), settingsJson);
  const { setupDependencies } = dependencies;
  vi.spyOn(dependencies, 'setupDependencies').mockImplementation(readSettings =>
    setupDependencies(readSettings).map(dependency => ({ ...dependency, check: async () => ({ available: false }) })));
  const runtimeService = { create: (...args: Parameters<HostRuntimeService['create']>) => new HostAgentRuntime(...args) };
  const local = createLocalSessionRuntime({ runtimeService, initializeProcess: async () => ({ diagnostics: [], assertConfiguration: () => [] }) });
  const models = await local.createModelRuntime(agentDir);
  const host = await local.createHostServices({ agentDir, homeDir: agentDir, models, dependencyInstalls: 'ask',
    runtime: runtimeService.create(agentDir, { agentStorageRoot: agentDir, sessionStorageRoot: agentDir }),
    definitions: [], interactions: { request: vi.fn() }, refreshModelAvailability: vi.fn(), assertCurrent() {},
  });
  return { local, models, host };
}

it.each([true, false])('gates the DiscreteStack host provider and login catalog when enabled is %s', async enabled => {
  const agentDir = await mkdtemp(join(tmpdir(), 'felan-model-bootstrap-'));
  try {
    const { local, models, host } = await createDiscreteStackHost(agentDir,
      enabled ? undefined : JSON.stringify({ builtinExtensions: { discretestack: false } }));
    const provider = (await host.setup.catalog()).providers.find(({ id }) => id === 'discretestack');
    const login = { kind: 'login', provider: 'discretestack', method: 'api_key' } as const;
    expect(models.getProviders().some(({ id }) => id === 'discretestack')).toBe(enabled);
    if (enabled) {
      expect(provider).toMatchObject({ id: 'discretestack', label: 'DiscreteStack', methods: ['api_key'], apiKeyLogin: true });
      expect(() => host.setup.validateStart(login)).not.toThrow();
    } else {
      expect(provider).toBeUndefined();
      expect(() => host.setup.validateStart(login)).toThrow();
    }
    const sessionModels = await local.createModelRuntime(agentDir);
    expect(sessionModels.getProviders().some(({ id }) => id === 'discretestack')).toBe(false);
  } finally { await rm(agentDir, { recursive: true, force: true }); }
});

it.each([
  ['it has no settings', {}, true],
  ['its settings keep it on', { extensionConfig: { antigravity: { enabled: true, contextWindow: -1 } } }, true],
  ['its settings turn it off', { extensionConfig: { antigravity: { enabled: false } } }, false],
  ['the built-in extension is disabled', { builtinExtensions: { antigravity: false } }, false],
] as const)('asks Antigravity whether it is a model provider, with no checklist row, when %s', async (_case, settings, ready) => {
  vi.mocked(isAntigravityReady).mockReset().mockImplementation(async config => config.enabled === true);
  const agentDir = await mkdtemp(join(tmpdir(), 'felan-model-bootstrap-'));
  try {
    const { host } = await createDiscreteStackHost(agentDir, JSON.stringify(settings));
    expect(await host.setup.modelProviderReady?.()).toBe(ready);
    expect((await host.setup.catalog()).dependencies.some(({ id }) => id === 'antigravity')).toBe(false);
    if ('builtinExtensions' in settings) expect(isAntigravityReady).not.toHaveBeenCalled();
    else {
      // The session drops an invalid field and keeps the rest, so the readiness check must see the same values.
      const [config, logger] = vi.mocked(isAntigravityReady).mock.lastCall!;
      expect(config).toMatchObject({ enabled: ready });
      expect(config.contextWindow).toBeUndefined();
      // The host setup runtime has a silent logger, so the check must get one that reaches the agent log.
      logger.warn({}, 'Antigravity provider not registered: fixture.');
      await vi.waitFor(async () => expect(await readFile(join(agentDir, 'storage', 'agent', 'logs', 'felan.jsonl'), 'utf8'))
        .toContain('Antigravity provider not registered: fixture.'), { timeout: 10_000 });
    }
  } finally { await rm(agentDir, { recursive: true, force: true }); }
});

it('starts host services with DiscreteStack registered when settings.json is malformed', async () => {
  const agentDir = await mkdtemp(join(tmpdir(), 'felan-model-bootstrap-'));
  try {
    const { models } = await createDiscreteStackHost(agentDir, '{');
    expect(models.getProviders().some(({ id }) => id === 'discretestack')).toBe(true);
  } finally { await rm(agentDir, { recursive: true, force: true }); }
});

it('propagates lost ownership while reading DiscreteStack host settings', async () => {
  const agentDir = await mkdtemp(join(tmpdir(), 'felan-model-bootstrap-'));
  try {
    const runtimeService = { create: (...args: Parameters<HostRuntimeService['create']>) => new HostAgentRuntime(...args) };
    const local = createLocalSessionRuntime({ runtimeService, initializeProcess: async () => ({ diagnostics: [], assertConfiguration: () => [] }) });
    const models = await local.createModelRuntime(agentDir);
    await expect(local.createHostServices({ agentDir, homeDir: agentDir, models, dependencyInstalls: 'ask',
      runtime: runtimeService.create(agentDir, { agentStorageRoot: agentDir, sessionStorageRoot: agentDir }),
      definitions: [], interactions: { request: vi.fn() }, refreshModelAvailability: vi.fn(),
      assertCurrent() { throw new Error('ownership lost'); },
    })).rejects.toThrow('ownership lost');
  } finally { await rm(agentDir, { recursive: true, force: true }); }
});

it('serves host subscription usage with Claude Code usage restored from host agent storage', async () => {
  const agentDir = await mkdtemp(join(tmpdir(), 'felan-model-bootstrap-'));
  try {
    await writeFile(join(agentDir, 'claude-code-usage.json'), JSON.stringify({ version: 1, providers: { anthropic: { rateLimitedCount: 0,
      snapshot: { windows: [{ label: 'Extra [on]', usedPercent: 3 }], lastSuccessAt: 5 } } } }));
    const { host } = await createDiscreteStackHost(agentDir);
    expect(await host.subscriptions!.read()).toEqual({ subscriptions: [{ provider: 'anthropic', modelProvider: 'claude-code', label: 'Claude Plan',
      windows: [{ label: 'Extra [on]', usedPercent: 3 }], updatedAt: 5 }] });
  } finally { await rm(agentDir, { recursive: true, force: true }); }
});

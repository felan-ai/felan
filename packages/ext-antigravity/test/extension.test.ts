import type { ExtensionAPI, FelanExtensionAPI } from '@felan-ai/agent-core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AntigravityExtensionDeps, AntigravityProvider } from '../src/index.js';

const executable = '/fake/agy';
const rows = [
  { id: 'gemini-example-high', name: 'Example (High)' },
  { id: 'gemini-example-low', name: 'Example (Low)' },
  { id: 'other', name: 'Other' },
];

function mockDeps() {
  const provider: AntigravityProvider = {
    streamSimple: vi.fn(),
    registerSessionHooks: vi.fn(pi => {
      pi.on('session_start', () => {});
      pi.on('session_shutdown', () => {});
      pi.on('session_compact', () => {});
      pi.on('session_tree', () => {});
      pi.on('model_select', () => {});
    }),
    dispose: vi.fn(),
  };
  return {
    findAgy: vi.fn<NonNullable<AntigravityExtensionDeps['findAgy']>>().mockResolvedValue(executable),
    agyVersion: vi.fn<NonNullable<AntigravityExtensionDeps['agyVersion']>>().mockResolvedValue('1.5.25'),
    listAgyModels: vi.fn<NonNullable<AntigravityExtensionDeps['listAgyModels']>>().mockResolvedValue(rows),
    createAntigravityProvider: vi.fn<NonNullable<AntigravityExtensionDeps['createAntigravityProvider']>>().mockReturnValue(provider),
    provider,
  };
}

function mockLogger() {
  return { warn: vi.fn(), debug: vi.fn() };
}

function mockPi(config: FelanExtensionAPI['config'] = {}) {
  const mock = {
    config, agentDir: '/fake/agent', runtime: { logger: mockLogger() },
    on: vi.fn<ExtensionAPI['on']>(), registerProvider: vi.fn<ExtensionAPI['registerProvider']>(),
  };
  return { mock, pi: mock as unknown as FelanExtensionAPI };
}

const hooks = ['session_start', 'session_shutdown', 'session_compact', 'session_tree', 'model_select'];

beforeEach(() => {
  vi.resetModules();
  // The isolated test environment sets PI_OFFLINE, which keeps the provider from looking for agy.
  vi.stubEnv('PI_OFFLINE', '');
});
afterEach(() => {
  vi.unstubAllEnvs();
  vi.useRealTimers();
});

it('stays off when its setting disables it and associates the config definition with the default export', async () => {
  const { getExtensionConfigDefinition } = await import('@felan-ai/agent-core');
  const { createAntigravityExtension, default: extension, ANTIGRAVITY_CONFIG } = await import('../src/index.js');
  const deps = mockDeps();
  const { mock, pi } = mockPi({ enabled: false });
  await createAntigravityExtension(deps)(pi);
  expect(deps.findAgy).not.toHaveBeenCalled();
  expect(deps.agyVersion).not.toHaveBeenCalled();
  expect(deps.listAgyModels).not.toHaveBeenCalled();
  expect(deps.createAntigravityProvider).not.toHaveBeenCalled();
  expect(mock.registerProvider).not.toHaveBeenCalled();
  expect(mock.on).not.toHaveBeenCalled();
  expect(mock.runtime.logger.warn).not.toHaveBeenCalled();
  expect(mock.runtime.logger.debug).not.toHaveBeenCalled();
  expect(getExtensionConfigDefinition(extension)).toBe(ANTIGRAVITY_CONFIG);
  expect(ANTIGRAVITY_CONFIG.id).toBe('antigravity');
});

it('does not probe or register on Windows', async () => {
  const { createAntigravityExtension } = await import('../src/index.js');
  const deps = mockDeps();
  const { mock, pi } = mockPi();
  const platform = Object.getOwnPropertyDescriptor(process, 'platform')!;
  try {
    Object.defineProperty(process, 'platform', { value: 'win32' });
    await createAntigravityExtension(deps)(pi);
  } finally {
    Object.defineProperty(process, 'platform', platform);
  }
  expect(deps.findAgy).not.toHaveBeenCalled();
  expect(mock.registerProvider).not.toHaveBeenCalled();
  expect(mock.on).not.toHaveBeenCalled();
  expect(mock.runtime.logger.debug).toHaveBeenCalledExactlyOnceWith({}, expect.stringContaining('macOS or Linux'));
  expect(mock.runtime.logger.warn).not.toHaveBeenCalled();
});

it('does not look for agy while PI_OFFLINE is set', async () => {
  const { createAntigravityExtension, isAntigravityReady } = await import('../src/index.js');
  vi.stubEnv('PI_OFFLINE', '1');
  const deps = mockDeps();
  const { mock, pi } = mockPi();
  const logger = mockLogger();
  // The platform check runs first, so a Windows runner reaches this one only as a supported platform.
  const platform = Object.getOwnPropertyDescriptor(process, 'platform')!;
  try {
    Object.defineProperty(process, 'platform', { value: 'linux' });
    await createAntigravityExtension(deps)(pi);
    expect(await isAntigravityReady({}, logger, deps)).toBe(false);
  } finally {
    Object.defineProperty(process, 'platform', platform);
  }
  expect(deps.findAgy).not.toHaveBeenCalled();
  expect(mock.registerProvider).not.toHaveBeenCalled();
  for (const { debug, warn } of [mock.runtime.logger, logger]) {
    expect(debug).toHaveBeenCalledExactlyOnceWith({}, 'Antigravity provider not registered: PI_OFFLINE is set.');
    expect(warn).not.toHaveBeenCalled();
  }
});

describe.skipIf(process.platform === 'win32')('Antigravity activation', () => {
  it('registers grouped models, applies the context override and shares the provider across activations and workers', async () => {
    const { createAntigravityExtension, antigravityWorkerExtension } = await import('../src/index.js');
    const deps = mockDeps();
    const worker = mockPi();
    const workerApi = worker.mock as unknown as ExtensionAPI;
    if (typeof antigravityWorkerExtension === 'function') throw new Error('Expected a named worker extension');
    expect(antigravityWorkerExtension.hidden).toBe(true);
    await antigravityWorkerExtension.factory(workerApi);
    expect(worker.mock.on).not.toHaveBeenCalled();

    const first = mockPi({ enabled: true, pathToAgyExecutable: executable, contextWindow: 123_456 });
    const second = mockPi();
    await Promise.all([createAntigravityExtension(deps)(first.pi), createAntigravityExtension(deps)(second.pi)]);
    expect(deps.findAgy).toHaveBeenCalledWith(executable);
    expect(deps.agyVersion).toHaveBeenCalledWith(executable);
    expect(deps.listAgyModels).toHaveBeenCalledExactlyOnceWith(executable);
    expect(deps.createAntigravityProvider).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      executable, agentDir: first.pi.agentDir, models: [
        { id: 'gemini-example', name: 'Example', tiers: { low: 'gemini-example-low', high: 'gemini-example-high' } },
        { id: 'other', name: 'Other', tiers: {} },
      ],
    }));
    expect(first.mock.registerProvider).toHaveBeenCalledExactlyOnceWith('antigravity', {
      baseUrl: 'antigravity', api: 'antigravity', apiKey: 'not-used', streamSimple: deps.provider.streamSimple,
      models: [
        expect.objectContaining({ id: 'gemini-example', reasoning: true, contextWindow: 123_456 }),
        expect.objectContaining({ id: 'other', reasoning: false, contextWindow: 123_456 }),
      ],
    });
    expect(second.mock.registerProvider).toHaveBeenCalledExactlyOnceWith('antigravity', expect.objectContaining({
      streamSimple: deps.provider.streamSimple,
      models: [expect.objectContaining({ contextWindow: 1_000_000 }), expect.objectContaining({ contextWindow: 200_000 })],
    }));
    await antigravityWorkerExtension.factory(workerApi);
    for (const { on, runtime } of [first.mock, second.mock, worker.mock]) {
      expect(on.mock.calls.map(([event]) => event)).toEqual(hooks);
      expect(runtime.logger.warn).not.toHaveBeenCalled();
    }
    expect(worker.mock.registerProvider).not.toHaveBeenCalled();
  });

  it.each(['missing', 'missing at the configured path', 'old', 'list failure', 'empty list'] as const)('logs once and registers nothing for %s', async mode => {
    const { createAntigravityExtension } = await import('../src/index.js');
    const deps = mockDeps();
    const { pi, mock } = mockPi(mode === 'missing at the configured path' ? { pathToAgyExecutable: '/gone/agy' } : {});
    if (mode.startsWith('missing')) deps.findAgy.mockResolvedValue(undefined);
    if (mode === 'old') deps.agyVersion.mockResolvedValue('1.4.99');
    if (mode === 'list failure') deps.listAgyModels.mockRejectedValue(new Error('agy models failed: fixture detail.'));
    if (mode === 'empty list') deps.listAgyModels.mockResolvedValue([]);
    await createAntigravityExtension(deps)(pi);
    const reason = {
      missing: 'could not find agy on PATH.',
      'missing at the configured path': 'pathToAgyExecutable is not an executable file.',
      old: 'agy 1.5.0 or newer is required.',
      'list failure': 'could not list agy models: agy models failed: fixture detail.',
      'empty list': 'could not list agy models: agy listed none.',
    }[mode];
    // A machine without agy is the usual case now that the provider is on by default, so it must not warn.
    const [used, unused] = mode === 'missing' ? ['debug', 'warn'] as const : ['warn', 'debug'] as const;
    expect(mock.runtime.logger[used]).toHaveBeenCalledExactlyOnceWith({}, `Antigravity provider not registered: ${reason}`);
    expect(mock.runtime.logger[unused]).not.toHaveBeenCalled();
    expect(mock.on).not.toHaveBeenCalled();
    expect(mock.registerProvider).not.toHaveBeenCalled();
    expect(deps.createAntigravityProvider).not.toHaveBeenCalled();
  });

  it('checks the version once per executable and gives a changed executable its own provider', async () => {
    const { createAntigravityExtension, antigravityWorkerExtension } = await import('../src/index.js');
    if (typeof antigravityWorkerExtension === 'function') throw new Error('Expected a named worker extension');
    const deps = mockDeps();
    const other = { ...deps.provider, registerSessionHooks: vi.fn() };
    deps.createAntigravityProvider.mockReturnValueOnce(deps.provider).mockReturnValueOnce(other);
    const activate = createAntigravityExtension(deps);
    await activate(mockPi().pi);
    await activate(mockPi().pi);
    expect(deps.agyVersion).toHaveBeenCalledExactlyOnceWith(executable);
    expect(deps.createAntigravityProvider).toHaveBeenCalledOnce();

    deps.findAgy.mockResolvedValue('/other/agy');
    const changed = mockPi({ enabled: true, pathToAgyExecutable: '/other/agy' });
    await activate(changed.pi);
    expect(changed.mock.runtime.logger.warn).not.toHaveBeenCalled();
    expect(changed.mock.registerProvider).toHaveBeenCalledExactlyOnceWith('antigravity', expect.objectContaining({ streamSimple: other.streamSimple }));
    expect(deps.createAntigravityProvider).toHaveBeenLastCalledWith(expect.objectContaining({ executable: '/other/agy' }));

    const worker = mockPi();
    await antigravityWorkerExtension.factory(worker.mock as unknown as ExtensionAPI);
    expect(deps.provider.registerSessionHooks).toHaveBeenLastCalledWith(worker.mock);
    expect(other.registerSessionHooks).toHaveBeenLastCalledWith(worker.mock);
  });

  it('reports readiness from the local checks alone and shares the version check with activation', async () => {
    const { createAntigravityExtension, isAntigravityReady } = await import('../src/index.js');
    const deps = mockDeps();
    const logger = mockLogger();
    expect(await isAntigravityReady({ enabled: false }, logger, deps)).toBe(false);
    expect(deps.findAgy).not.toHaveBeenCalled();

    expect(await isAntigravityReady({}, logger, deps)).toBe(true);
    expect(await isAntigravityReady({ enabled: true }, logger, deps)).toBe(true);
    expect(deps.agyVersion).toHaveBeenCalledExactlyOnceWith(executable);
    expect(deps.listAgyModels).not.toHaveBeenCalled();
    expect(logger.warn).not.toHaveBeenCalled();
    expect(logger.debug).not.toHaveBeenCalled();

    const { mock, pi } = mockPi();
    await createAntigravityExtension(deps)(pi);
    expect(mock.registerProvider).toHaveBeenCalledOnce();
    expect(deps.agyVersion).toHaveBeenCalledOnce();
  });

  it.each([
    ['no agy on PATH', 'debug', 'could not find agy on PATH.'],
    ['a configured path that is not executable', 'warn', 'pathToAgyExecutable is not an executable file.'],
    ['an old version', 'warn', 'agy 1.5.0 or newer is required.'],
    ['invalid settings', 'warn', 'invalid extension settings.'],
  ] as const)('is not ready for %s and logs once until the reason changes', async (mode, level, reason) => {
    const { isAntigravityReady } = await import('../src/index.js');
    const deps = mockDeps();
    const logger = mockLogger();
    if (mode === 'no agy on PATH' || mode === 'a configured path that is not executable') deps.findAgy.mockResolvedValue(undefined);
    if (mode === 'an old version') deps.agyVersion.mockResolvedValue('1.4.99');
    const config = {
      'no agy on PATH': {},
      'a configured path that is not executable': { pathToAgyExecutable: '/gone/agy' },
      'an old version': {},
      'invalid settings': { pathToAgyExecutable: 'relative/agy' },
    }[mode];
    expect(await isAntigravityReady(config, logger, deps)).toBe(false);
    expect(await isAntigravityReady(config, logger, deps)).toBe(false);
    expect(logger[level]).toHaveBeenCalledExactlyOnceWith({}, `Antigravity provider not registered: ${reason}`);
    expect(logger[level === 'warn' ? 'debug' : 'warn']).not.toHaveBeenCalled();

    expect(await isAntigravityReady({ enabled: false }, logger, deps)).toBe(false);
    expect(await isAntigravityReady(config, logger, deps)).toBe(false);
    expect(logger[level]).toHaveBeenCalledTimes(2);
  });

  it('keeps a failed model listing for a minute, then lists again', async () => {
    const { createAntigravityExtension } = await import('../src/index.js');
    vi.useFakeTimers({ toFake: ['Date'] });
    const deps = mockDeps();
    deps.listAgyModels.mockRejectedValueOnce(new Error('Probe failed'));
    const activate = createAntigravityExtension(deps);
    const failed = [mockPi(), mockPi()];
    for (const { pi } of failed) await activate(pi);
    vi.advanceTimersByTime(59_000);
    failed.push(mockPi());
    await activate(failed[2]!.pi);
    expect(deps.listAgyModels).toHaveBeenCalledOnce();
    for (const { mock } of failed) {
      expect(mock.registerProvider).not.toHaveBeenCalled();
      expect(mock.runtime.logger.warn).toHaveBeenCalledExactlyOnceWith({}, 'Antigravity provider not registered: could not list agy models: Probe failed.');
    }

    vi.advanceTimersByTime(1_000);
    const retried = mockPi();
    await activate(retried.pi);
    expect(deps.listAgyModels).toHaveBeenCalledTimes(2);
    expect(retried.mock.registerProvider).toHaveBeenCalledOnce();
  });
});

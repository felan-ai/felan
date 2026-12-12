import { randomUUID } from 'node:crypto';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { afterEach, expect, it, vi } from 'vitest';
import { HostAgentRuntime, createFelanServiceRegistry, loadFelanExtensions } from '@felan-ai/agent-core';
import { builtinExtensionPackages, importLocalExtension, loadLocalExtensionConfigDefinitions, resolveConfiguredExtensionPackages } from '../../src/providers/extensions.js';
import { createLocalSessionRuntime } from '../../src/providers/session-runtime.js';
import { createLocalSettingsManager, getFelanSettings, resolveExtensionConfigSettings } from '../../src/providers/settings.js';

const installed: string[] = [];
afterEach(async () => {
  vi.unstubAllEnvs();
  await Promise.all(installed.splice(0).map(path => rm(path, { recursive: true, force: true })));
});

async function installFixture(source: string) {
  const name = `felan-extension-fixture-${randomUUID()}`;
  const root = await mkdtemp(join(tmpdir(), 'felan-extension-package-')); installed.push(root);
  const directory = join(root, 'node_modules', name);
  await mkdir(directory, { recursive: true });
  await writeFile(`${directory}/package.json`, JSON.stringify({ name, type: 'module', exports: './index.js' }));
  await writeFile(`${directory}/index.js`, source);
  const resolve = createRequire(join(root, 'host.cjs')).resolve;
  return { name, importExtension: (specifier: string) => import(pathToFileURL(resolve(specifier)).href) };
}

async function runtime() {
  const directory = await mkdtemp(join(tmpdir(), 'felan-extension-loader-')); installed.push(directory);
  return new HostAgentRuntime(directory, { sessionStorageRoot: directory, agentStorageRoot: directory });
}

it('preserves the supplied host extension order', () => {
  const packages = ['third-party-second', 'third-party-first', builtinExtensionPackages.tasks];
  expect(resolveConfiguredExtensionPackages(packages, undefined)).toEqual(packages);
});

it('loads settings with retired Codebase Memory entries without activating the extension', async () => {
  const { cwd: directory } = await runtime();
  await writeFile(join(directory, 'settings.json'), JSON.stringify({
    builtinExtensions: { codebaseMemory: true, tasks: false },
    extensionConfig: { codebaseMemory: { mode: 'direct', maxCacheBytes: 0 }, prewalk: { targetThinking: 'high' } },
  }));

  const settings = getFelanSettings(createLocalSettingsManager(directory, directory));
  const packages = Object.values(builtinExtensionPackages);
  expect(resolveConfiguredExtensionPackages(packages, settings.builtinExtensions))
    .toEqual(packages.filter(name => name !== builtinExtensionPackages.tasks));
  expect(packages).not.toContain('@felan-ai/ext-codebase-memory');
  const definitions = await loadLocalExtensionConfigDefinitions([builtinExtensionPackages.prewalk]);
  const { configs, warnings } = resolveExtensionConfigSettings(settings, definitions);
  expect([...configs.keys()]).toEqual(['prewalk']);
  expect(configs.get('prewalk')?.targetThinking).toBe('high');
  expect(warnings).toEqual([]);
});

it('lists Claude Code, Antigravity and DiscreteStack in the packaged host and can disable each by its built-in key', async () => {
  const host = JSON.parse(await readFile(new URL('../../src/host.json', import.meta.url), 'utf8')) as {
    extensions: Array<{ package: string }>;
  };
  const packages = host.extensions.map(extension => extension.package);
  expect(packages).toContain(builtinExtensionPackages.claudeCode);
  expect(packages).toContain('@felan-ai/ext-antigravity');
  expect(packages).toContain('@felan-ai/ext-discretestack');
  expect(new Set(packages)).toEqual(new Set(Object.values(builtinExtensionPackages)));
  expect(resolveConfiguredExtensionPackages(packages, { claudeCode: false }))
    .toEqual(packages.filter(name => name !== '@felan-ai/ext-claude-code'));
  expect(resolveConfiguredExtensionPackages(packages, { antigravity: false }))
    .toEqual(packages.filter(name => name !== '@felan-ai/ext-antigravity'));
  expect(resolveConfiguredExtensionPackages(packages, { discretestack: false }))
    .toEqual(packages.filter(name => name !== '@felan-ai/ext-discretestack'));
});

it('registers the Claude Code command without installing or registering a provider when the CLI is absent', async () => {
  const hostRuntime = await runtime();
  vi.stubEnv('PATH', hostRuntime.cwd);
  const exec = vi.spyOn(hostRuntime, 'exec');
  const loaded = await loadFelanExtensions([builtinExtensionPackages.claudeCode], importLocalExtension, hostRuntime);
  expect(loaded).toHaveLength(1);
  const commands: string[] = [];
  const registerProvider = vi.fn();
  await loaded[0]!.factory({
    registerCommand: name => { commands.push(name); },
    registerProvider,
  } as Parameters<typeof loaded[0]['factory']>[0]);
  expect(commands).toEqual(['claude-code']);
  expect(registerProvider).not.toHaveBeenCalled();
  expect(exec).not.toHaveBeenCalled();
});

it('loads Antigravity without registering a provider or commands by default', async () => {
  const hostRuntime = await runtime();
  const registerCommand = vi.fn();
  const registerProvider = vi.fn();
  const warn = vi.spyOn(hostRuntime.logger, 'warn');
  vi.stubEnv('PATH', hostRuntime.cwd);
  try {
    const loaded = await loadFelanExtensions([builtinExtensionPackages.antigravity], importLocalExtension, hostRuntime);
    expect(loaded).toHaveLength(1);
    await loaded[0]!.factory({ registerCommand, registerProvider } as Parameters<typeof loaded[0]['factory']>[0]);
    expect(registerCommand).not.toHaveBeenCalled();
    expect(registerProvider).not.toHaveBeenCalled();
    expect(warn).not.toHaveBeenCalled();
  } finally {
    vi.unstubAllEnvs();
  }
});

it('includes the hidden Claude Code and Antigravity session hooks in worker sessions', () => {
  const composition = createLocalSessionRuntime({ runtimeService: { create: (cwd, options) => new HostAgentRuntime(cwd, options) } });
  expect(composition.workerExtensions?.({ id: 'worker', root: 'root', parent: 'root' })).toMatchObject([
    { name: '@felan-ai/ext-claude-code/worker-session', hidden: true },
    { name: '@felan-ai/ext-antigravity/worker-session', hidden: true },
  ]);
});

it('loads an installed extension named only in host configuration', async () => {
  const { name, importExtension } = await installFixture('export default () => {};');
  const packages = resolveConfiguredExtensionPackages([name, builtinExtensionPackages.askUser], { askUser: false });
  expect(packages).toEqual([name]);
  const loaded = await loadFelanExtensions(packages, importExtension, await runtime());
  expect(loaded).toHaveLength(1);
  expect(loaded[0]).toMatchObject({ name });
});

it('skips and reports an installed extension missing its required contract', async () => {
  const { name, importExtension } = await installFixture(`export default Object.assign(() => {}, {
    serviceRequirements: { required: [{ id: 'fixture.required', major: 3, key: 'fixture.required@3' }] }
  });`);
  const skipped: Array<[string, string]> = [];
  const loaded = await loadFelanExtensions([name], importExtension, await runtime(), undefined,
    [], undefined, createFelanServiceRegistry(), (packageName, contract) => skipped.push([packageName, contract]));
  expect(loaded).toEqual([]);
  expect(skipped).toEqual([[name, 'fixture.required@3']]);
});

it('preserves the host list and only applies user disable toggles', () => {
  expect(resolveConfiguredExtensionPackages(['third-party-extension', builtinExtensionPackages.tasks], { tasks: true }))
    .toEqual(['third-party-extension', builtinExtensionPackages.tasks]);
  expect(resolveConfiguredExtensionPackages(['third-party-extension', builtinExtensionPackages.tasks], { tasks: false }))
    .toEqual(['third-party-extension']);
  expect(() => resolveConfiguredExtensionPackages(['a', 'a'], {})).toThrow('duplicate extensions');
  expect(() => resolveConfiguredExtensionPackages([], { unknown: true })).toThrow('Unknown built-in extension');
  expect(() => resolveConfiguredExtensionPackages([], { tasks: 'yes' })).toThrow('must be a boolean');
});

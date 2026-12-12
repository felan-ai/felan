import { mkdtemp, readFile, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { MINIMUM_CLAUDE_CODE_VERSION } from '@felan-ai/ext-claude-code';
import type { AgentRuntime, RuntimeDependenciesService } from '@felan-ai/agent-core';
import { afterEach, expect, it, vi } from 'vitest';
import { setupDependencies } from '../../src/providers/dependencies.js';
import runtimeDependencies from '../../src/providers/runtime-dependencies.js';

const readSettings = async () => ({});
const fakeClaude = fileURLToPath(new URL('../../../../packages/ext-claude-code/test/fixtures/fake-claude.mjs', import.meta.url));
const temporaryDirectories: string[] = [];

afterEach(async () => {
  vi.unstubAllEnvs();
  await Promise.all(temporaryDirectories.splice(0).map(path => rm(path, { recursive: true, force: true })));
});

it('exposes binary-backed setup dependencies without an OS utility installer', () => {
  const dependencies = setupDependencies(readSettings);
  expect(dependencies.map(({ id, purpose, timing }) => [id, purpose, timing])).toEqual([
    ['background-bash', 'Background processes', undefined], ['agent-browser', 'Browser control', 'first-use'],
    ['claude-code', 'Claude models', undefined], ['markitdown', 'Read PDF and Office files', 'first-use'], ['rtk', 'Shorter command output', 'start'],
  ]);
  expect(dependencies.find(({ id }) => id === 'background-bash')).toMatchObject({
    extension: 'backgroundBash',
  });
  expect(dependencies.find(({ id }) => id === 'background-bash')?.install).toBeUndefined();
  expect(dependencies.every(dependency => !('skipDisables' in dependency))).toBe(true);
});

it('lists Claude Code as a detect-only model provider', () => {
  const dependency = setupDependencies(readSettings).find(({ id }) => id === 'claude-code');
  expect(dependency).toMatchObject({
    extension: 'claudeCode', label: 'Claude Code', providesModels: true, purpose: 'Claude models',
    description: 'Felan uses the Claude Code CLI already installed on this machine and installs nothing.',
  });
  expect(dependency).not.toHaveProperty('install');
  expect(dependency).not.toHaveProperty('timing');
});

it.skipIf(process.platform === 'win32')('detects Claude Code on PATH or through the current extension settings and rejects old versions', async () => {
  const bin = await mkdtemp(join(tmpdir(), 'felan-claude-dependency-'));
  temporaryDirectories.push(bin);
  await symlink(process.execPath, join(bin, 'node'));
  vi.stubEnv('PATH', bin);
  vi.stubEnv('FAKE_CLAUDE_VERSION', MINIMUM_CLAUDE_CODE_VERSION);
  let settings = {};
  const dependency = setupDependencies(async () => settings).find(({ id }) => id === 'claude-code')!;
  const runtime = { kind: 'host' } as AgentRuntime;
  await expect(dependency.check(runtime)).resolves.toEqual({ available: false, reason: 'Claude Code was not found on PATH.' });

  const available = { available: true, version: MINIMUM_CLAUDE_CODE_VERSION, source: 'path' };
  await symlink(fakeClaude, join(bin, 'claude'));
  await expect(dependency.check(runtime)).resolves.toEqual(available);
  await rm(join(bin, 'claude'));

  settings = { extensionConfig: { 'claude-code': { pathToClaudeCodeExecutable: fakeClaude } } };
  await expect(dependency.check(runtime)).resolves.toEqual(available);

  vi.stubEnv('FAKE_CLAUDE_VERSION', '2.1.321');
  await expect(dependency.check(runtime)).resolves.toEqual({ available: false,
    reason: `Claude Code 2.1.321 is older than ${MINIMUM_CLAUDE_CODE_VERSION}, the oldest version Felan supports. Update Claude Code.` });
});

it('rejects Claude Code installation requests without consulting the host dependency policy', async () => {
  const install = vi.fn(async () => ({ status: 'installed' as const }));
  const installing = vi.fn(async () => true);
  const context = {
    runtime: { kind: 'host' },
    signal: new AbortController().signal,
    runtimeDependencies: { install, installing },
  } as unknown as Parameters<typeof runtimeDependencies.create>[0];
  const instance = await runtimeDependencies.create(context);
  const service = instance.implementations[0]!.value as RuntimeDependenciesService;
  const request = { id: 'claude-code' };
  try {
    await expect(service.install(request)).resolves.toMatchObject({ status: 'unavailable' });
    await expect(service.installing!(request)).resolves.toBe(false);
    expect(install).not.toHaveBeenCalled();
    expect(installing).not.toHaveBeenCalled();
  } finally { await instance.dispose(); }
});

it.each(['host', 'docker', 'daytona'] as const)('reports and installs browser readiness only on the host (%s)', async kind => {
  const install = vi.fn(async () => ({ status: 'installed' as const }));
  const installing = vi.fn(async () => true);
  const instance = await runtimeDependencies.create({ runtime: { kind }, signal: new AbortController().signal,
    runtimeDependencies: { install, installing } } as unknown as Parameters<typeof runtimeDependencies.create>[0]);
  const service = instance.implementations[0]!.value as RuntimeDependenciesService;
  const request = { id: 'agent-browser' };
  await expect(service.installing!(request)).resolves.toBe(kind === 'host');
  if (kind === 'host') {
    expect(installing).toHaveBeenCalledExactlyOnceWith(request);
    await expect(service.install(request)).resolves.toEqual({ status: 'installed' });
    expect(install).toHaveBeenCalledExactlyOnceWith(request, { signal: expect.any(AbortSignal) });
  } else {
    await expect(service.install(request)).resolves.toEqual({ status: 'unavailable',
      message: 'Dependencies are installed only on the Felan host. Add this one to the runtime image.' });
    expect(install).not.toHaveBeenCalled(); expect(installing).not.toHaveBeenCalled();
  }
  await instance.dispose();
  if (kind === 'host') {
    await expect(service.install(request)).resolves.toMatchObject({ status: 'unavailable' });
    expect(install).toHaveBeenCalledTimes(1);
  }
});

it('ships the default host policy allowing automated installs', async () => {
  const config = JSON.parse(await readFile(new URL('../../src/host.json', import.meta.url), 'utf8'));
  expect(config.policy.dependencyInstalls).toBe('allow');
});

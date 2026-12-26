import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import type { Api, Model } from '@felan-ai/agent-core';
import { ConfigValuesSchema } from '@felan-ai/session-protocol';
import { DaemonConfiguration } from '../../src/providers/configuration.js';
import { builtinExtensionPackages, resolveConfiguredExtensionPackages } from '../../src/providers/extensions.js';
import { loadLocalExtensionConfigDefinitions } from '../../src/providers/extensions.js';
import { createLocalSettingsManager, getClassifierModelSetting, getFelanSettings } from '../../src/providers/settings.js';
import { readLegacyVoiceSettings } from '../../src/providers/legacy-voice-settings.js';

const paths: string[] = [];
afterEach(async () => { await Promise.all(paths.splice(0).map(path => rm(path, { recursive: true, force: true }))); });
async function fixture() {
  const root = await mkdtemp(join(tmpdir(), 'provider-config-')); paths.push(root);
  const agentDir = join(root, 'agent'); await mkdir(agentDir); await writeFile(join(agentDir, 'settings.json'), '{}', { mode: 0o600 });
  return realpath(agentDir);
}

async function configuredDefinitions() {
  const host = JSON.parse(await readFile(new URL('../../src/host.json', import.meta.url), 'utf8')) as { extensions: Array<{ package: string }> };
  return loadLocalExtensionConfigDefinitions(host.extensions.map(extension => extension.package));
}

it('lets host.json narrow builtinExtensions settings but never lets settings widen the allowlist', () => {
  expect(resolveConfiguredExtensionPackages([builtinExtensionPackages.subagents], { subagents: true, tasks: true })).toEqual([builtinExtensionPackages.subagents]);
  expect(resolveConfiguredExtensionPackages([], { subagents: true })).toEqual([]);
  expect(resolveConfiguredExtensionPackages([builtinExtensionPackages.subagents], { subagents: false })).toEqual([]);
});

it('exposes built-in fields only as generic noncredential extension values', async () => {
  const agentDir = await fixture(); const definitions = await configuredDefinitions();
  const globalFields = ['scopedModels', 'defaultModel', 'defaultThinking', 'classifierModel', 'builtinExtensions', 'extensionConfig', 'codemode',
    'imageAutoResize', 'blockImages', 'autoCompact', 'skillCommands', 'steeringMode', 'followUpMode', 'transport', 'httpIdleTimeoutMs', 'cacheWarming', 'modelThinkingLevels'];
  const result = await new DaemonConfiguration({ agentDir, definitions, assertCurrent() {} }).get('global');
  expect(Object.keys(ConfigValuesSchema.properties).sort()).toEqual(globalFields.sort());
  expect(result.writable).toBe(true);
  expect(Object.keys(result.values).every(key => globalFields.includes(key))).toBe(true);
  expect(result.values.builtinExtensions).toEqual(Object.fromEntries(Object.keys(builtinExtensionPackages).map(name => [name, true])));
  expect(result.extensions?.map(extension => ({ id: extension.id, fields: extension.fields.map(field => field.id) }))).toEqual(
    definitions.map(definition => ({ id: definition.id, fields: Object.entries(definition.fields).filter(([, field]) => !field.deprecated).map(([id]) => id) }))
      .filter(extension => extension.fields.length),
  );
  for (const definition of definitions) for (const [id, field] of Object.entries(definition.fields)) {
    expect(result.values.extensionConfig?.[definition.id]?.[id]).toEqual(field.sensitive || field.deprecated ? undefined : field.default);
  }
});

it('returns the cached model and user skill catalog through global config without a session', async () => {
  const agentDir = await fixture(); const homeDir = join(agentDir, 'home');
  const model: Model<Api> = {
    id: 'fixture', provider: 'offline', name: 'Offline model', api: 'openai-completions', baseUrl: 'https://example.invalid',
    reasoning: true, input: ['text'], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 8192, maxTokens: 1024,
    thinkingLevelMap: { minimal: null, xhigh: 'xhigh' },
  };
  const models = { getAvailableSnapshot: vi.fn(() => [model]), getAvailable: vi.fn() };
  const config = new DaemonConfiguration({ agentDir, homeDir, models, definitions: [], assertCurrent() {} });
  const available = [{ provider: 'offline', id: 'fixture', label: 'Offline model', thinking: ['off', 'low', 'medium', 'high', 'xhigh'] }];
  expect((await config.get('global')).catalog).toEqual({ models: available, tools: [], commands: [] });
  const skillDir = join(homeDir, '.agents', 'skills', 'sample'); const skill = join(skillDir, 'SKILL.md');
  await mkdir(skillDir, { recursive: true });
  await writeFile(skill, '---\nname: sample\ndescription: A user skill\n---\nSkill body');
  expect((await config.get('global')).catalog).toEqual({ models: available, tools: [], commands: [
    { name: 'skill:sample', description: 'A user skill', kind: 'skill', scope: 'user', source: skill },
  ] });
  expect((await config.get('project')).catalog).toBeUndefined();
  expect((await config.sessionValues([])).catalog).toBeUndefined();
  await config.set('global', { skillCommands: false });
  expect((await config.get('global')).catalog).toEqual({ models: available, tools: [], commands: [] });
  expect(models.getAvailableSnapshot).toHaveBeenCalledTimes(3);
  expect(models.getAvailable).not.toHaveBeenCalled();
});

it('applies execution defaults to fresh provider settings without mutating existing settings or widening host.json', async () => {
  const agentDir = await fixture(); const existing = createLocalSettingsManager(agentDir, agentDir);
  const config = new DaemonConfiguration({ agentDir, definitions: [], assertCurrent() {} });
  await config.set('global', { classifierModel: 'offline/classifier', builtinExtensions: { memory: false, tasks: true } });
  const resolved = await config.get('global');
  expect(resolved.values.builtinExtensions).toEqual({
    ...Object.fromEntries(Object.keys(builtinExtensionPackages).map(name => [name, true])), memory: false,
  });
  const next = createLocalSettingsManager(agentDir, agentDir);
  expect(getClassifierModelSetting(existing)).toBe('auto');
  expect(getClassifierModelSetting(next)).toBe('offline/classifier');
  expect(resolveConfiguredExtensionPackages([builtinExtensionPackages.memory], getFelanSettings(next).builtinExtensions)).toEqual([]);
  await config.set('global', { builtinExtensions: { memory: true } });
  const reloaded = createLocalSettingsManager(agentDir, agentDir);
  expect(resolveConfiguredExtensionPackages([builtinExtensionPackages.memory], getFelanSettings(reloaded).builtinExtensions)).toEqual([builtinExtensionPackages.memory]);
});

it('rejects unknown built-in names before persisting any configuration fields', async () => {
  const agentDir = await fixture(); const path = join(agentDir, 'settings.json');
  const config = new DaemonConfiguration({ agentDir, definitions: [], assertCurrent() {} });
  const values = { classifierModel: 'auto', builtinExtensions: { unknownBuiltin: false } };
  expect(() => config.prepare('global', values)).toThrow('Unknown built-in extension: unknownBuiltin');
  await expect(config.set('global', values)).rejects.toThrow('Unknown built-in extension: unknownBuiltin');
  expect(await readFile(path, 'utf8')).toBe('{}');
});

it('uses the same normalized classifier reference for writes and reads', async () => {
  const agentDir = await fixture(); const config = new DaemonConfiguration({ agentDir, definitions: [], assertCurrent() {} });
  await config.set('global', { classifierModel: ' openrouter/ typesafe/jev-1.13 ' });
  expect((await config.get('global')).values.classifierModel).toBe('openrouter/typesafe/jev-1.13');
  expect(getClassifierModelSetting(createLocalSettingsManager(agentDir, agentDir))).toBe('openrouter/typesafe/jev-1.13');
});

it.each([
  { model: 'openai-codex/gpt-live-1.1-codex', voice: 'cove', key: 'f8', language: 'bg', updates: 'after-you-speak' },
  { future: ['raw', null, 1] },
])('ignores stored voice settings, applies known keys and preserves raw legacy data on unrelated writes: %j', async voice => {
  const agentDir = await fixture(); const path = join(agentDir, 'settings.json');
  const options = { agentDir, definitions: [], assertCurrent() {} };
  const config = new DaemonConfiguration(options);
  const stored = { voice, enableSkillCommands: true, transport: 'websocket', defaultProvider: 'offline', defaultModel: 'test',
    felanClassifier: { model: 'offline/classifier' }, unknown: { retained: true } };
  await writeFile(path, JSON.stringify(stored), { mode: 0o600 });
  const loaded = await config.get('global');
  expect(loaded.values).toMatchObject({ skillCommands: true, transport: 'websocket', defaultModel: 'offline/test', classifierModel: 'offline/classifier' });
  expect(loaded.values).not.toHaveProperty('voice');
  await config.set('global', { skillCommands: false });
  expect(JSON.parse(await readFile(path, 'utf8'))).toEqual({ ...stored, enableSkillCommands: false });
  expect((await new DaemonConfiguration(options).get('global')).values).toMatchObject({ skillCommands: false, transport: 'websocket' });
  expect(await readLegacyVoiceSettings(agentDir)).toEqual(voice);
});

it('rejects legacy voice writes without changing the settings file', async () => {
  const agentDir = await fixture(); const config = new DaemonConfiguration({ agentDir, definitions: [], assertCurrent() {} });
  const values = { voice: { key: 'f8' } };
  expect(() => config.prepare('global', values)).toThrow('Schema validation failed');
  await expect(config.set('global', values)).rejects.toThrow('Schema validation failed');
  for (const scope of ['session', 'project'] as const) {
    expect(() => config.prepare(scope, values)).toThrow('This configuration scope is read-only');
    await expect(config.set(scope, values)).rejects.toThrow('This configuration scope is read-only');
  }
  expect(() => config.sessionOverrides(values)).toThrow('Schema validation failed');
  expect(await readFile(join(agentDir, 'settings.json'), 'utf8')).toBe('{}');
});

import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, it } from 'vitest';
import { isBuiltinExtensionEnabled, mergeDaemonGlobalSettings, readDaemonGlobalSettings } from '../src/providers/global-settings.js';

const directories: string[] = [];
afterEach(async () => { await Promise.all(directories.splice(0).map(path => rm(path, { recursive: true, force: true }))); });

async function fixture(settings: Record<string, unknown> = {}) {
  const directory = await mkdtemp(join(tmpdir(), 'daemon-settings-')); directories.push(directory);
  await writeFile(join(directory, 'settings.json'), JSON.stringify(settings));
  return directory;
}

it('reads legacy onboarding data and preserves it when updating extension toggles', async () => {
  const felanTui = { toolDisplay: 'full', onboarding: { schemaVersion: 1, extensions: { browser: 2 }, runtimeVersions: { browser: '1.0.0' } } };
  const directory = await fixture({ defaultModel: 'model', felanTui });
  const initial = await readDaemonGlobalSettings(directory, () => {});
  expect(initial.felanTui).toEqual(felanTui);
  expect(isBuiltinExtensionEnabled(initial, 'browser')).toBe(true);
  await Promise.all([
    mergeDaemonGlobalSettings(directory, { extensions: [], builtinExtensions: { browser: true } }, () => {}),
    mergeDaemonGlobalSettings(directory, { extensions: [], builtinExtensions: { markitdown: false } }, () => {}),
  ]);
  const updated = await readDaemonGlobalSettings(directory, () => {});
  expect(updated).toEqual({ defaultModel: 'model', builtinExtensions: { browser: true, markitdown: false }, felanTui });
  expect(isBuiltinExtensionEnabled(updated, 'markitdown')).toBe(false);
});

it('does not create onboarding records when changing extension settings', async () => {
  const directory = await fixture();
  await mergeDaemonGlobalSettings(directory, { extensions: [], builtinExtensions: { browser: false } }, () => {});
  expect(await readDaemonGlobalSettings(directory, () => {})).toEqual({ builtinExtensions: { browser: false } });
});

it('rejects invalid extension switches without touching the settings file', async () => {
  const directory = await fixture({ defaultModel: 'unchanged' });
  const before = await readFile(join(directory, 'settings.json'), 'utf8');
  await expect(mergeDaemonGlobalSettings(directory, { extensions: [], builtinExtensions: { browser: 'false' as never } }, () => {}))
    .rejects.toThrow('Built-in extension browser must be a boolean');
  expect(await readFile(join(directory, 'settings.json'), 'utf8')).toBe(before);
});

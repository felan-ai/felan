import { chmod, lstat, mkdir, mkdtemp, readFile, readdir, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { openVoiceSettingsStore } from '../src/runtime/settings-store.js';

const directories: string[] = [];
afterEach(async () => { for (const directory of directories.splice(0)) await rm(directory, { recursive: true, force: true }); });
async function fixture() {
  const agentDir = await mkdtemp(join(tmpdir(), 'vs-'));
  directories.push(agentDir);
  const directory = join(agentDir, 'voice');
  await mkdir(directory, { mode: 0o700 });
  return { agentDir, directory, path: join(directory, 'settings.json'), log: vi.fn() };
}
const saved = { model: 'openai-codex/gpt-live', voice: 'cove', key: 'ctrl+f8', updates: 'after-you-speak' as const, language: 'bg' as const };

it('round trips every field through an owner-only atomic file', async () => {
  const f = await fixture();
  const store = await openVoiceSettingsStore(f);
  await store.save(saved);
  expect(JSON.parse(await readFile(f.path, 'utf8'))).toEqual(saved);
  expect((await openVoiceSettingsStore(f)).read()).toEqual(saved);
  if (process.platform !== 'win32') {
    expect((await lstat(f.path)).mode & 0o777).toBe(0o600);
    expect((await lstat(f.directory)).mode & 0o777).toBe(0o700);
  }
  expect(await readdir(f.directory)).toEqual(['settings.json']);
  const copy = store.read();
  expect(copy).not.toBe(store.read());
});

it('validates each stored field and drops invalid values without dropping valid ones', async () => {
  const stored = async (value: unknown) => (await openVoiceSettingsStore({ ...await fixture(), readLegacySettings: async () => value })).read();
  expect(await stored({ ...saved, model: 'no-provider', voice: '', key: 'é'.repeat(17), language: 'xx', other: true })).toEqual({ updates: 'after-you-speak' });
  expect(await stored({ model: 'p/model/variant', voice: 'cove', key: '', updates: 'later', language: 'en' })).toEqual({ model: 'p/model/variant', voice: 'cove', key: '', language: 'en' });
  for (const value of [null, [], false, 'voice']) expect(await stored(value)).toEqual({});
  for (const model of ['p/with space', '/model', 'p/', `p/${'x'.repeat(256)}`, 'p/\u0000']) expect(await stored({ model })).toEqual({});
  expect(await stored({ voice: 'é'.repeat(65), key: '\ud800' })).toEqual({});
});

it.each(['{invalid', '[]', '{"key":9,"voice":false}'])('keeps an invalid file intact until a setting changes: %s', async contents => {
  const f = await fixture();
  await writeFile(f.path, contents);
  const readLegacySettings = vi.fn(async () => saved);
  const store = await openVoiceSettingsStore({ ...f, readLegacySettings });
  expect(store.read()).toEqual({});
  expect(f.log).toHaveBeenCalledOnce();
  expect(readLegacySettings).not.toHaveBeenCalled();
  await store.save({});
  expect(await readFile(f.path, 'utf8')).toBe(contents);
  await store.save({ key: 'f9' });
  expect(JSON.parse(await readFile(f.path, 'utf8'))).toEqual({ key: 'f9' });
});

it('copies valid legacy fields once when the file is missing and leaves the legacy value untouched', async () => {
  const f = await fixture();
  const legacy = { ...saved, unrelated: true };
  const readLegacySettings = vi.fn(async () => legacy);
  expect((await openVoiceSettingsStore({ ...f, readLegacySettings })).read()).toEqual(saved);
  expect(JSON.parse(await readFile(f.path, 'utf8'))).toEqual(saved);
  expect(legacy).toEqual({ ...saved, unrelated: true });
  await openVoiceSettingsStore({ ...f, readLegacySettings });
  expect(readLegacySettings).toHaveBeenCalledOnce();
});

it.each([undefined, {}, { key: 9, language: 'xx' }])('writes nothing when the missing file has no valid legacy fields: %j', async legacy => {
  const f = await fixture();
  expect((await openVoiceSettingsStore({ ...f, readLegacySettings: async () => legacy })).read()).toEqual({});
  await expect(lstat(f.path)).rejects.toMatchObject({ code: 'ENOENT' });
});

it('never replaces an existing valid file with the legacy value', async () => {
  const f = await fixture();
  await writeFile(f.path, '{"key":"f9"}\n');
  const readLegacySettings = vi.fn(async () => saved);
  expect((await openVoiceSettingsStore({ ...f, readLegacySettings })).read()).toEqual({ key: 'f9' });
  expect(readLegacySettings).not.toHaveBeenCalled();
  expect(await readFile(f.path, 'utf8')).toBe('{"key":"f9"}\n');
});

it('preserves and loads a file created while the legacy reader is pending', async () => {
  const f = await fixture();
  const legacy = Promise.withResolvers<unknown>();
  const readLegacySettings = vi.fn(() => legacy.promise);
  const opening = openVoiceSettingsStore({ ...f, readLegacySettings });
  await vi.waitFor(() => expect(readLegacySettings).toHaveBeenCalledOnce());
  await writeFile(f.path, '{"key":"f12"}\n', { flag: 'wx', mode: 0o600 });
  legacy.resolve(saved);
  expect((await opening).read()).toEqual({ key: 'f12' });
  expect(await readFile(f.path, 'utf8')).toBe('{"key":"f12"}\n');
  expect(await readdir(f.directory)).toEqual(['settings.json']);
});

it('refuses a settings symlink on read and write without changing its target', async () => {
  const f = await fixture();
  const target = join(f.agentDir, 'target.json');
  await writeFile(target, JSON.stringify(saved));
  await symlink(target, f.path, 'file');
  const readLegacySettings = vi.fn(async () => saved);
  const store = await openVoiceSettingsStore({ ...f, readLegacySettings });
  expect(store.read()).toEqual({});
  expect(f.log).toHaveBeenCalledOnce();
  expect(readLegacySettings).not.toHaveBeenCalled();
  await expect(store.save({ key: 'f9' })).rejects.toThrow('owned regular file');
  expect(JSON.parse(await readFile(target, 'utf8'))).toEqual(saved);
});

it('refuses a symlinked settings directory', async () => {
  const f = await fixture();
  await rm(f.directory, { recursive: true });
  const target = join(f.agentDir, 'target');
  await mkdir(target, { mode: 0o700 });
  await symlink(target, f.directory, process.platform === 'win32' ? 'junction' : 'dir');
  const store = await openVoiceSettingsStore(f);
  expect(f.log).toHaveBeenCalledOnce();
  await expect(store.save(saved)).rejects.toThrow(/symlink/u);
  expect(await readdir(target)).toEqual([]);
});

it('refuses a directory other users can access', async () => {
  if (process.platform === 'win32') return;
  const f = await fixture();
  await chmod(f.directory, 0o755);
  const store = await openVoiceSettingsStore(f);
  expect(f.log).toHaveBeenCalledOnce();
  await expect(store.save(saved)).rejects.toThrow('owner-only');
});

import { randomUUID } from 'node:crypto';
import { constants } from 'node:fs';
import { link, lstat, mkdir, open, rename, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { parseCommandFrame, VOICE_FEATURES } from '@felan-ai/voice-protocol';
import { checkVoiceDirectory, hasErrorCode } from './endpoint.js';
import type { StoredVoiceSettings } from './settings.js';

const fields = ['model', 'voice', 'key', 'updates', 'language'] as const;

function storedVoiceSettings(value: unknown): StoredVoiceSettings {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
  const settings: Record<string, unknown> = {};
  for (const field of fields) {
    const candidate: unknown = Reflect.get(value, field);
    if (candidate === undefined || candidate === null) continue;
    if (typeof candidate !== 'string' || !(candidate as string & { isWellFormed(): boolean }).isWellFormed()) continue;
    if (field === 'model' && (Buffer.byteLength(candidate) > 257 || !/^[^/\s\u0000-\u001f\u007f-\u009f]+\/[^/\s\u0000-\u001f\u007f-\u009f]+(?:\/[^/\s\u0000-\u001f\u007f-\u009f]+)*$/u.test(candidate))) continue;
    if (field === 'voice' && (!candidate || Buffer.byteLength(candidate) > 128)) continue;
    if (parseCommandFrame({ type: 'command', command: { type: 'settings', settings: { [field]: candidate } } }, VOICE_FEATURES)) settings[field] = candidate;
  }
  return settings;
}

export async function openVoiceSettingsStore(options: {
  agentDir: string;
  log(line: string): void;
  readLegacySettings?: () => Promise<unknown>;
}) {
  const directory = join(options.agentDir, 'voice');
  const path = join(directory, 'settings.json');
  let settings: StoredVoiceSettings = {};
  let logged = false;
  const report = () => {
    if (logged) return;
    logged = true;
    options.log('Could not read valid voice settings. Using defaults until a setting changes.');
  };

  async function checkDirectory(): Promise<void> {
    if (process.platform !== 'win32') { checkVoiceDirectory(directory, true); return; }
    await mkdir(directory, { recursive: true, mode: 0o700 });
    if (!(await lstat(directory)).isDirectory()) throw new Error('Voice settings directory must not be a symlink.');
  }

  function checkFile(stat: Awaited<ReturnType<typeof lstat>>): void {
    const uid = process.geteuid?.();
    if (!stat.isFile() || uid !== undefined && stat.uid !== uid || stat.nlink !== 1) {
      throw new Error('Voice settings must be an owned regular file with one link.');
    }
  }

  async function currentFile(): Promise<boolean> {
    try { checkFile(await lstat(path)); return true; }
    catch (error) { if (hasErrorCode(error, 'ENOENT')) return false; throw error; }
  }

  async function save(next: StoredVoiceSettings, createOnly = false): Promise<void> {
    const valid = storedVoiceSettings(next);
    if (JSON.stringify(valid) === JSON.stringify(settings)) return;
    await checkDirectory();
    await currentFile();
    const temporary = join(directory, `.settings-${randomUUID()}.tmp`);
    try {
      const file = await open(temporary, 'wx', 0o600);
      try { await file.writeFile(`${JSON.stringify(valid, null, 2)}\n`, 'utf8'); }
      finally { await file.close(); }
      await checkDirectory();
      await currentFile();
      if (createOnly) {
        // A legacy read may finish after another writer creates the settings file.
        try { await link(temporary, path); }
        catch (error) {
          if (!hasErrorCode(error, 'EEXIST')) throw error;
          await load();
          return;
        }
      } else await rename(temporary, path);
      settings = valid;
    } finally { await rm(temporary, { force: true }); }
  }

  async function load(): Promise<boolean> {
    await checkDirectory();
    const exists = await currentFile();
    if (exists) {
      const file = await open(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0) | constants.O_NONBLOCK);
      try {
        const stat = await file.stat();
        checkFile(stat);
        if (stat.size > 65_536) throw new Error('Voice settings file is too large.');
        const raw: unknown = JSON.parse(await file.readFile('utf8'));
        settings = storedVoiceSettings(raw);
        if (!raw || typeof raw !== 'object' || Array.isArray(raw)
          || Object.keys(raw).some(key => !fields.includes(key as typeof fields[number]) || Reflect.get(raw, key) !== Reflect.get(settings, key))) report();
      } finally { await file.close(); }
    }
    return exists;
  }
  let missing = false;
  try { missing = !await load(); }
  catch { report(); }
  if (missing && options.readLegacySettings) {
    try { await save(storedVoiceSettings(await options.readLegacySettings()), true); }
    catch { report(); }
  }
  return { read: (): StoredVoiceSettings => ({ ...settings }), save };
}

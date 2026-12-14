import { createHash } from 'node:crypto';
import { lstatSync, mkdirSync, realpathSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

export type VoiceEndpoint = { path: string; directory?: string };

export function voiceEndpoint(agentDir: string): VoiceEndpoint {
  const absolute = resolve(agentDir);
  if (absolute.includes('\0')) throw new Error('Voice agent directory must not contain NUL.');
  const hash = createHash('sha256').update(absolute).digest('hex').slice(0, 16);
  if (process.platform === 'win32') return { path: `\\\\.\\pipe\\felan-voice-${hash}` };

  const limit = process.platform === 'darwin' ? 103 : 107;
  let directory = join(absolute, 'voice');
  let path = join(directory, 'control.sock');
  if (Buffer.byteLength(path) > limit) {
    directory = resolve(tmpdir(), `fv-${hash}`);
    path = join(directory, 'c.sock');
    if (Buffer.byteLength(path) > limit) throw new Error(`Voice control socket path is too long; use a shorter TMPDIR than ${tmpdir()}.`);
  }
  return { path, directory };
}

export function hasErrorCode(error: unknown, ...codes: string[]): boolean {
  return error instanceof Error && codes.includes((error as NodeJS.ErrnoException).code ?? '');
}

export function pathStat(path: string) {
  try { return lstatSync(path); }
  catch (error) { if (!hasErrorCode(error, 'ENOENT')) throw error; }
}

export function isMissingListener(error: unknown): boolean {
  return hasErrorCode(error, 'ENOENT', 'ECONNREFUSED');
}

export function checkVoiceDirectory(directory: string, create: boolean): boolean {
  if (create) mkdirSync(directory, { recursive: true, mode: 0o700 });
  const stat = pathStat(directory);
  if (!stat) return false;
  const uid = process.geteuid?.();
  if (!stat.isDirectory() || stat.uid !== uid || (stat.mode & 0o077) !== 0) {
    throw new Error(`Voice control directory must be owner-only and not a symlink: ${directory}`);
  }
  for (let parent = realpathSync(dirname(directory));; parent = dirname(parent)) {
    const ancestor = lstatSync(parent);
    if (!ancestor.isDirectory() || (ancestor.uid !== uid && ancestor.uid !== 0)
      || ((ancestor.mode & 0o022) !== 0 && (ancestor.mode & 0o1000) === 0)) {
      throw new Error(`Untrusted voice control directory ancestor: ${parent}`);
    }
    if (parent === dirname(parent)) return true;
  }
}

export function voiceSocketStat(path: string) {
  const stat = pathStat(path);
  if (stat && (!stat.isSocket() || stat.uid !== process.geteuid?.())) {
    throw new Error(`Voice control endpoint must be an owned Unix socket: ${path}`);
  }
  return stat;
}

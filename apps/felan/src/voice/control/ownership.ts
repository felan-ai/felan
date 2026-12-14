import { mkdtempSync, readdirSync, renameSync, rmdirSync, unlinkSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { hasErrorCode, pathStat } from './endpoint.js';

export class VoiceAlreadyRunningError extends Error {
  constructor() {
    super('A voice engine is already running for this agent directory.');
    this.name = 'VoiceAlreadyRunningError';
  }
}

function isProcessAlive(pid: number): boolean {
  try { process.kill(pid, 0); return true; }
  catch (error) {
    if (hasErrorCode(error, 'ESRCH')) return false;
    if (hasErrorCode(error, 'EPERM')) return true;
    throw error;
  }
}

function removeClaim(directory: string, token: string): void {
  try { unlinkSync(join(directory, token)); }
  catch (error) { if (!hasErrorCode(error, 'ENOENT')) throw error; }
  try { rmdirSync(directory); }
  catch (error) { if (!hasErrorCode(error, 'ENOENT', 'ENOTEMPTY', 'EEXIST')) throw error; }
}

export function claimUnixListener(directory: string): () => void {
  const lock = join(directory, 'control.lock');
  const prepared = mkdtempSync(join(directory, '.launch-'));
  const token = `${process.pid}-${basename(prepared)}`;
  let acquired = false;
  try {
    writeFileSync(join(prepared, token), '', { flag: 'wx', mode: 0o600 });
    for (let attempt = 0; attempt < 8; attempt++) {
      // Publishing a nonempty directory is atomic; reclaimers can remove only their observed token and an empty directory.
      try { renameSync(prepared, lock); acquired = true; return () => removeClaim(lock, token); }
      catch (error) { if (!hasErrorCode(error, 'ENOTEMPTY', 'EEXIST')) throw error; }
      const stat = pathStat(lock);
      if (!stat) continue;
      if (!stat.isDirectory() || stat.uid !== process.geteuid?.() || (stat.mode & 0o077) !== 0) {
        throw new Error(`Unsafe voice control lock: ${lock}`);
      }
      let tokens: string[];
      try { tokens = readdirSync(lock); }
      catch (error) { if (hasErrorCode(error, 'ENOENT')) continue; throw error; }
      if (!tokens.length) continue;
      const current = tokens[0]!;
      const match = /^(\d{1,10})-\.launch-[a-zA-Z0-9]+$/.exec(current);
      const pid = Number(match?.[1]);
      if (tokens.length !== 1 || !Number.isInteger(pid) || pid < 1 || pid > 0x7fffffff) {
        throw new Error(`Invalid voice control lock: ${lock}`);
      }
      if (isProcessAlive(pid)) throw new VoiceAlreadyRunningError();
      removeClaim(lock, current);
    }
    throw new Error(`Voice control lock changed repeatedly: ${lock}`);
  } finally {
    if (!acquired) removeClaim(prepared, token);
  }
}

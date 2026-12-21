import { readdirSync } from 'node:fs';
import { join } from 'node:path';
import { checkVoiceDirectory, hasErrorCode, pathStat, voiceEndpoint } from '../runtime/endpoint.js';

export function terminateVoiceApp(agentDir: string): number | undefined {
  if (process.platform === 'win32') throw new Error('Voice lock PID fallback is available only on POSIX.');
  const { directory } = voiceEndpoint(agentDir);
  if (!directory || !checkVoiceDirectory(directory, false)) return undefined;
  const lock = join(directory, 'control.lock');
  const stat = pathStat(lock);
  if (!stat) return undefined;
  if (!stat.isDirectory() || stat.uid !== process.geteuid?.() || (stat.mode & 0o077) !== 0) {
    throw new Error(`Unsafe voice control lock: ${lock}`);
  }
  let tokens: string[];
  try { tokens = readdirSync(lock); }
  catch (error) { if (hasErrorCode(error, 'ENOENT')) return undefined; throw error; }
  const match = /^(\d{1,10})-\.launch-[a-zA-Z0-9]+$/u.exec(tokens[0] ?? '');
  const pid = Number(match?.[1]);
  if (tokens.length !== 1 || !Number.isInteger(pid) || pid < 1 || pid > 0x7fffffff || pid === process.pid) {
    throw new Error(`Invalid voice control lock: ${lock}`);
  }
  try { process.kill(pid, 'SIGTERM'); return pid; }
  catch (error) { if (hasErrorCode(error, 'ESRCH')) return undefined; throw error; }
}

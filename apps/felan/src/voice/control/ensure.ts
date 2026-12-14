import { spawn } from 'node:child_process';
import { closeSync, constants, fstatSync, mkdirSync, openSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { connectVoiceControl, type RemoteVoiceEngine } from './client.js';
import { pathStat } from './endpoint.js';

interface EnsureVoiceEngineOptions {
  agentDir: string;
  /** Extra `felan voice` arguments that select the same daemon as the caller, such as `--daemon-runtime`. */
  args?: readonly string[];
  spawn?: (command: string, args: string[], logPath: string) => void;
  timeoutMs?: number;
}

async function spawnBackground(command: string, args: string[], logPath: string, agentDir: string): Promise<void> {
  const directory = dirname(logPath);
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const dir = pathStat(directory);
  const uid = process.geteuid?.();
  if (!dir?.isDirectory() || (uid !== undefined && (dir.uid !== uid || (dir.mode & 0o022) !== 0))) {
    throw new Error('Voice log directory must be owned and not writable by other users.');
  }
  const stat = pathStat(logPath);
  if (stat && (!stat.isFile() || stat.nlink !== 1 || (uid !== undefined && stat.uid !== uid))) {
    throw new Error('Voice log must be an owned regular file with one link.');
  }
  const flags = constants.O_WRONLY | constants.O_CREAT | constants.O_APPEND;
  const file = openSync(logPath, process.platform === 'win32' ? flags : flags | constants.O_NOFOLLOW | constants.O_NONBLOCK, 0o600);
  try {
    const opened = fstatSync(file);
    if (!opened.isFile() || opened.nlink !== 1 || (uid !== undefined && opened.uid !== uid)) {
      throw new Error('Voice log must be an owned regular file with one link.');
    }
    await new Promise<void>((resolve, reject) => {
      const child = spawn(command, args, {
        detached: true,
        windowsHide: true,
        stdio: ['ignore', file, file],
        env: { ...process.env, FELAN_AGENT_DIR: agentDir },
      });
      child.once('error', reject);
      child.once('spawn', () => { child.unref(); resolve(); });
    });
  } finally { closeSync(file); }
}

export async function ensureVoiceEngine(options: EnsureVoiceEngineOptions): Promise<RemoteVoiceEngine> {
  const agentDir = resolve(options.agentDir);
  const logPath = join(agentDir, 'logs', 'voice.log');
  const timeoutMs = options.timeoutMs ?? 10_000;
  const deadline = performance.now() + timeoutMs;
  const connect = () => connectVoiceControl({ agentDir, timeoutMs: Math.max(1, Math.ceil(deadline - performance.now())) });

  try {
    const existing = await connect();
    if (existing) return existing;

    const entry = process.env.FELAN_CLI || fileURLToPath(new URL('../../cli.js', import.meta.url));
    const args = [entry, 'voice', '--background', ...options.args ?? []];
    if (options.spawn) options.spawn(process.execPath, args, logPath);
    else await spawnBackground(process.execPath, args, logPath, agentDir);

    while (performance.now() < deadline) {
      const engine = await connect();
      if (engine) return engine;
      await delay(Math.min(50, Math.max(0, deadline - performance.now())));
    }
  } catch (cause) {
    throw new Error(`Could not start or connect to the voice engine. See ${logPath}.`, { cause });
  }
  throw new Error(`Voice engine did not become ready within ${timeoutMs} ms. See ${logPath}.`);
}

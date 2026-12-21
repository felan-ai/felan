import { spawn } from 'node:child_process';
import { closeSync, constants, fstatSync, mkdirSync, openSync } from 'node:fs';
import type { Socket } from 'node:net';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { connectVoiceApp, type RemoteVoiceEngine } from './index.js';
import { pathStat } from '../runtime/endpoint.js';

export interface EnsureVoiceAppOptions {
  readonly agentDir: string;
  readonly entrypoint: string;
  readonly args?: readonly string[];
  readonly timeoutMs?: number;
}

export function voiceLogPath(agentDir: string): string {
  return join(resolve(agentDir), 'logs', 'voice.log');
}

async function spawnBackground(options: EnsureVoiceAppOptions, logPath: string, timeoutMs: number): Promise<'ready' | 'raced'> {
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
    const child = spawn(process.execPath, [options.entrypoint, ...options.args ?? []], {
      detached: true,
      windowsHide: true,
      stdio: ['ignore', file, file, 'pipe'],
      env: { ...process.env, FELAN_AGENT_DIR: resolve(options.agentDir) },
    });
    const channel = child.stdio[3] as Socket;
    try {
      return await new Promise<'ready' | 'raced'>((resolve, reject) => {
        const timer = setTimeout(() => settle(new Error(`Felan Voice did not become ready within ${options.timeoutMs ?? 10_000} ms. See ${logPath}.`)), timeoutMs);
        const onError = () => settle(new Error(`Felan Voice could not start. See ${logPath}.`));
        const onExit = (code: number | null) => code === 2 ? settle(undefined, 'raced') : onError();
        const onData = (bytes: Buffer) => bytes.length === 1 && bytes[0] === 1 ? settle(undefined, 'ready') : onError();
        function settle(error?: Error, outcome?: 'ready' | 'raced'): void {
          clearTimeout(timer);
          child.off('error', onError);
          child.off('exit', onExit);
          channel.off('data', onData);
          if (error) reject(error); else resolve(outcome!);
        }
        child.once('error', onError);
        child.once('exit', onExit);
        channel.once('data', onData);
        channel.on('error', () => {});
      });
    } finally { channel.destroy(); child.unref(); }
  } finally { closeSync(file); }
}

export async function ensureVoiceApp(options: EnsureVoiceAppOptions): Promise<RemoteVoiceEngine> {
  const agentDir = resolve(options.agentDir);
  const logPath = voiceLogPath(agentDir);
  const timeoutMs = options.timeoutMs ?? 10_000;
  if (!Number.isFinite(timeoutMs) || timeoutMs <= 0) throw new Error('Voice startup timeout must be a positive finite number.');
  const deadline = performance.now() + timeoutMs;
  const connect = () => connectVoiceApp({ agentDir, timeoutMs: Math.max(1, Math.ceil(deadline - performance.now())) });
  const existing = await connect();
  if (existing) return existing;

  let outcome: 'ready' | 'raced';
  try { outcome = await spawnBackground(options, logPath, Math.max(1, deadline - performance.now())); }
  catch (error) {
    const winner = await connect();
    if (winner) return winner;
    throw error;
  }
  let retryMs = 25;
  do {
    const engine = await connect();
    if (engine) return engine;
    if (outcome !== 'raced') break;
    await delay(Math.min(retryMs, Math.max(0, deadline - performance.now())));
    retryMs = Math.min(retryMs * 2, 500);
  } while (performance.now() < deadline);
  throw new Error(`Felan Voice could not start. See ${logPath}.`);
}

import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { readLines } from './lines.js';
import { MAX_LINE_BYTES } from './protocol.js';

export const READY_TIMEOUT_MS = 5_000;
const SHUTDOWN_TIMEOUT_MS = 2_000;
const KILL_TIMEOUT_MS = 1_000;
const MAX_LOG_LINE_BYTES = 8 * 1024;

export class VoiceHelperUnavailableError extends Error {
  override name = 'VoiceHelperUnavailableError';
}

function bundledBinary(platform: string, arch: string): string | undefined {
  if (!/^[a-z0-9]+$/u.test(platform) || !/^[a-z0-9]+$/u.test(arch)) return undefined;
  const filename = platform === 'win32' ? 'felan-voice-helper.exe' : 'felan-voice-helper';
  const path = join(import.meta.dirname, '..', 'bin', `${platform}-${arch}`, filename);
  return existsSync(path) ? path : undefined;
}

export function resolveVoiceHelperBinary(platform: string = process.platform, arch: string = process.arch): string | undefined {
  return process.env.FELAN_VOICE_HELPER || bundledBinary(platform, arch);
}

export function subscribe<T>(listeners: Set<(value: T) => void>, listener: (value: T) => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export interface VoiceHelperProcess {
  write(command: Readonly<Record<string, unknown>>): void;
  close(graceful: boolean): Promise<void>;
}

export function spawnVoiceHelper<T>({ args, binaryPath, env = process.env, parse, receive, abort, onLog }: {
  args: string[];
  binaryPath: string | undefined;
  env?: NodeJS.ProcessEnv;
  parse: (line: string) => T;
  receive: (event: T) => void;
  abort: (error: Error) => void;
  onLog?: (line: string) => void;
}): VoiceHelperProcess {
  const binary = binaryPath ?? (env.FELAN_VOICE_HELPER || bundledBinary(process.platform, process.arch));
  if (!binary) throw new VoiceHelperUnavailableError(`@felan-ai/voice has no native binary for ${process.platform}-${process.arch}`);

  const child = spawn(binary, args, { env, windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] });
  const exited = new Promise<true>((resolve) => child.once('close', () => resolve(true)));
  let closing: Promise<void> | undefined;
  child.once('exit', (code, signal) => abort(new Error(`Felan voice helper exited (${signal ?? code ?? 'unknown'})`)));
  child.on('error', (error: NodeJS.ErrnoException) => abort(error.code === 'ENOENT'
    ? new VoiceHelperUnavailableError('Felan voice helper executable was not found', { cause: error })
    : error));
  child.stdin.on('error', () => abort(new Error('Felan voice helper input closed')));
  child.stdout.on('error', () => abort(new Error('Felan voice helper output closed')));
  child.stderr.on('error', () => {});

  const decoder = new TextDecoder('utf-8', { fatal: true });
  readLines(child.stdout, MAX_LINE_BYTES, (line) => {
    if (closing) return;
    let event: T;
    try {
      event = parse(decoder.decode(line));
    } catch {
      abort(new Error('Invalid Felan voice helper event'));
      return;
    }
    receive(event);
  }, () => abort(new Error('Felan voice helper emitted an oversized event')));
  if (onLog) readLines(child.stderr, MAX_LOG_LINE_BYTES, (line) => onLog(line.toString('utf8').replace(/\r$/u, '')));
  else child.stderr.resume();

  async function waitForExit(milliseconds: number): Promise<boolean> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      return await Promise.race([
        exited,
        new Promise<false>((resolve) => { timer = setTimeout(resolve, milliseconds, false); }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  }

  async function reap(graceful: boolean): Promise<void> {
    if (graceful && child.stdin.writable) {
      child.stdin.end(`${JSON.stringify({ type: 'shutdown' })}\n`);
      if (await waitForExit(SHUTDOWN_TIMEOUT_MS)) return;
    }
    if (child.pid !== undefined) child.kill();
    if (await waitForExit(KILL_TIMEOUT_MS)) return;
    if (child.pid !== undefined) child.kill('SIGKILL');
    if (!await waitForExit(KILL_TIMEOUT_MS)) throw new Error('Felan voice helper did not exit after being killed');
  }

  return {
    write(command) {
      const input = child.stdin;
      const line = `${JSON.stringify(command)}\n`;
      if (!input.writable || input.writableLength + Buffer.byteLength(line) > MAX_LINE_BYTES) {
        const error = new Error('Felan voice helper input is unavailable or backpressured');
        abort(error);
        throw error;
      }
      input.write(line);
    },
    close(graceful) { return closing ??= reap(graceful); },
  };
}

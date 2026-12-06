import { spawn } from 'node:child_process';
import { constants } from 'node:fs';
import { access, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { delimiter, isAbsolute, resolve } from 'node:path';
import type { Readable } from 'node:stream';
import { StringDecoder } from 'node:string_decoder';
import type { AgyModelRow } from './contracts.js';

/** @internal */
export interface CommandResult {
  readonly code: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

/** @internal */
export type RunCommand = (file: string, args: readonly string[], options: {
  readonly cwd: string;
  readonly timeoutMs: number;
  readonly signal?: AbortSignal;
}) => Promise<CommandResult>;

const MAX_OUTPUT_BYTES = 1024 * 1024;

function capture(stream: Readable): () => string {
  const chunks: Buffer[] = [];
  let bytes = 0;
  stream.on('data', (chunk: Buffer) => {
    if (bytes === MAX_OUTPUT_BYTES) return;
    const part = chunk.subarray(0, MAX_OUTPUT_BYTES - bytes);
    chunks.push(part);
    bytes += part.length;
  });
  return () => {
    const output = Buffer.concat(chunks, bytes);
    // The byte cap can cut a UTF-8 character in half.
    return bytes === MAX_OUTPUT_BYTES ? new StringDecoder('utf8').write(output) : output.toString('utf8');
  };
}

/** @internal */
export const runCommand: RunCommand = async (file, args, { cwd, timeoutMs, signal }) => {
  if (signal?.aborted) return { code: null, stdout: '', stderr: 'Command aborted' };

  try {
    const child = spawn(file, args, { cwd, shell: false, stdio: ['ignore', 'pipe', 'pipe'] });
    return await new Promise<CommandResult>((done) => {
      const stdout = capture(child.stdout);
      const stderr = capture(child.stderr);
      let failure: string | undefined;
      const stop = (reason: string) => {
        failure ??= reason;
        child.kill('SIGKILL');
        // A descendant can keep the pipes open after the child exits.
        child.stdout.destroy();
        child.stderr.destroy();
      };
      const timer = setTimeout(() => stop('Command timed out'), timeoutMs);
      const abort = () => stop('Command aborted');
      signal?.addEventListener('abort', abort, { once: true });
      child.once('error', (error) => { failure ??= error.message; });
      child.once('close', (code) => {
        clearTimeout(timer);
        signal?.removeEventListener('abort', abort);
        done({ code: failure === undefined ? code : null, stdout: stdout(), stderr: stderr() || failure || '' });
      });
    });
  } catch (error) {
    return { code: null, stdout: '', stderr: error instanceof Error ? error.message : String(error) };
  }
};

async function isExecutableFile(path: string): Promise<boolean> {
  try {
    if (!(await stat(path)).isFile()) return false;
    await access(path, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

export async function findAgy(configuredPath: string | undefined, env = process.env): Promise<string | undefined> {
  if (configuredPath !== undefined) {
    return isAbsolute(configuredPath) && await isExecutableFile(configuredPath) ? configuredPath : undefined;
  }
  for (const dir of env.PATH?.split(delimiter) ?? []) {
    if (!dir) continue;
    const candidate = resolve(dir, 'agy');
    if (await isExecutableFile(candidate)) return candidate;
  }
  return undefined;
}

export async function agyVersion(executable: string, run = runCommand, signal?: AbortSignal): Promise<string | undefined> {
  const { code, stdout } = await run(executable, ['--version'], {
    cwd: tmpdir(),
    timeoutMs: 10_000,
    ...(signal === undefined ? {} : { signal }),
  });
  return code === 0 ? /^\d+\.\d+\.\d+/.exec(stdout.trim())?.[0] : undefined;
}

export function isSupportedAgyVersion(version: string): boolean {
  const match = /^(\d+)\.(\d+)\.\d+$/.exec(version);
  if (!match) return false;
  const major = Number(match[1]);
  return major > 1 || (major === 1 && Number(match[2]) >= 5);
}

export async function listAgyModels(executable: string, run = runCommand, signal?: AbortSignal): Promise<AgyModelRow[]> {
  const { code, stdout, stderr } = await run(executable, ['models'], {
    cwd: tmpdir(),
    timeoutMs: 20_000,
    ...(signal === undefined ? {} : { signal }),
  });
  const rows = new Map<string, AgyModelRow>();
  if (code === 0) {
    for (const line of stdout.split(/\r?\n/)) {
      const tab = line.indexOf('\t');
      if (tab < 0) continue;
      const id = line.slice(0, tab);
      if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(id) || rows.has(id)) continue;
      rows.set(id, { id, name: line.slice(tab + 1).trim() });
    }
    if (rows.size > 0) return [...rows.values()];
  }
  if (/authenticat|\bauth\b|sign[\s-]*in|log[\s-]*in|logged[\s-]+in/i.test(stderr)) {
    throw new Error('Could not list Antigravity models. Run `agy` and sign in.');
  }
  const message = code === 0 ? 'agy models returned no valid model rows' : 'agy models failed';
  const detail = stderr.trim().slice(0, 300);
  throw new Error(detail ? `${message}: ${detail}` : message);
}

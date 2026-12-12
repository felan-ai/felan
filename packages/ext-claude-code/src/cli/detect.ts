import { execFile } from 'node:child_process';
import { constants } from 'node:fs';
import { access, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { delimiter, isAbsolute, resolve } from 'node:path';
import { promisify } from 'node:util';
import type { AgentRuntime } from '@felan-ai/agent-core';
import type { ClaudeCodeSettings } from '../bridge/config.js';

export const MINIMUM_CLAUDE_CODE_VERSION = '2.1.322';

export interface DetectedClaudeCodeCli {
  available: true;
  path: string;
  version: string;
}

type ClaudeCodeCliStatus = DetectedClaudeCodeCli | { available: false; reason: string };

const run = promisify(execFile);

async function executable(path: string): Promise<boolean> {
  try {
    if (!(await stat(path)).isFile()) return false;
    await access(path, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

async function findClaude(configured: string | undefined, env: NodeJS.ProcessEnv): Promise<string | undefined> {
  if (configured !== undefined) return isAbsolute(configured) && await executable(configured) ? configured : undefined;
  for (const dir of env.PATH?.split(delimiter) ?? []) {
    if (!isAbsolute(dir)) continue;
    const candidate = resolve(dir, 'claude');
    if (await executable(candidate)) return candidate;
  }
  return undefined;
}

export async function inspectHostClaudeCodeCli(
  configured?: string, env: NodeJS.ProcessEnv = process.env, signal?: AbortSignal,
): Promise<ClaudeCodeCliStatus> {
  if (process.platform !== 'darwin' && process.platform !== 'linux') {
    return { available: false, reason: 'Claude Code in Felan supports macOS and Linux only.' };
  }
  const path = await findClaude(configured, env);
  if (!path) {
    return { available: false, reason: configured === undefined
      ? 'Claude Code was not found on PATH.'
      : 'pathToClaudeCodeExecutable does not point to an executable file.' };
  }
  let version: string | undefined;
  try {
    const { stdout } = await run(path, ['--version'], {
      cwd: tmpdir(), env, signal, timeout: 5_000, killSignal: 'SIGKILL', maxBuffer: 8 * 1024,
    });
    version = /^(\d+\.\d+\.\d+)(?:\s|$)/.exec(stdout.trim())?.[1];
  } catch {
    // Failed and timed-out probes both leave the version unknown.
  }
  if (!version) return { available: false, reason: 'Could not determine the Claude Code version.' };
  const parts = version.split('.').map(Number);
  const floor = MINIMUM_CLAUDE_CODE_VERSION.split('.').map(Number);
  const firstDifference = parts.findIndex((part, i) => part !== floor[i]);
  if (firstDifference !== -1 && parts[firstDifference] < floor[firstDifference]) {
    return { available: false, reason: `Claude Code ${version} is older than ${MINIMUM_CLAUDE_CODE_VERSION}, the oldest version Felan supports. Update Claude Code.` };
  }
  return { available: true, path, version };
}

/** Claude Code always runs on the Felan process's host, even for a remote workspace. */
export function inspectClaudeCodeCli(
  _runtime: AgentRuntime, settings: ClaudeCodeSettings = {},
): Promise<ClaudeCodeCliStatus> {
  return inspectHostClaudeCodeCli(settings.pathToClaudeCodeExecutable);
}

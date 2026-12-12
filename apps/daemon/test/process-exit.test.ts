import { spawn } from 'node:child_process';
import { describe, expect, it, vi } from 'vitest';
import { skipWorkerJoinOnExit, type ExitingProcess } from '../src/daemon/process-exit.js';

function fakeProcess(platform: NodeJS.Platform, options: { exitCode?: number | string; execve?: boolean } = {}) {
  const listeners: ((code: number) => void)[] = [];
  const execve = vi.fn<(file: string, args?: readonly string[], env?: NodeJS.ProcessEnv) => never>();
  const host: ExitingProcess = { platform, exitCode: options.exitCode, ...(options.execve === false ? {} : { execve }),
    once: (_event, listener) => { listeners.push(listener); } };
  return { host, execve, listeners, exit: (code: number) => { for (const listener of listeners) listener(code); } };
}

/** Runs a module script in a child whose stdin stays open and silent, and reports how it ended. */
async function runChild(script: string): Promise<{ code: number | null; signal: NodeJS.Signals | null; stdout: string; stderr: string }> {
  const built = new URL('../dist/daemon/process-exit.js', import.meta.url).href;
  const child = spawn(process.execPath, ['--input-type=module', '-e', script, built], { stdio: 'pipe' });
  let stdout = ''; let stderr = '';
  child.stdout.setEncoding('utf8').on('data', chunk => { stdout += chunk; });
  child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
  let deadline: NodeJS.Timeout | undefined;
  try {
    return await new Promise((resolve, reject) => {
      deadline = setTimeout(() => reject(new Error(`Child ${child.pid} was still alive after 20 s.\n${stdout}\n${stderr}`)), 20_000);
      child.once('error', reject);
      child.once('close', (code, signal) => resolve({ code, signal, stdout, stderr }));
    });
  } finally { clearTimeout(deadline); child.kill('SIGKILL'); }
}

describe('daemon process exit', () => {
  it.each(['linux', 'win32'] as const)('keeps the ordinary Node exit on %s', platform => {
    const { host, listeners } = fakeProcess(platform);
    skipWorkerJoinOnExit(host);
    expect(listeners).toEqual([]);
  });

  it('keeps the ordinary Node exit when the runtime cannot replace its image', () => {
    const { host, listeners } = fakeProcess('darwin', { execve: false });
    skipWorkerJoinOnExit(host);
    expect(listeners).toEqual([]);
  });

  it.runIf(process.platform !== 'win32')('replaces the image with a shell that exits with the same status', () => {
    const fromListener = fakeProcess('darwin');
    skipWorkerJoinOnExit(fromListener.host); fromListener.exit(3);
    expect(fromListener.execve.mock.calls).toEqual([['/bin/sh', ['sh', '-c', 'exit 3'], {}]]);

    const fromExitCode = fakeProcess('darwin', { exitCode: '7' });
    skipWorkerJoinOnExit(fromExitCode.host); fromExitCode.exit(0);
    expect(fromExitCode.execve.mock.calls).toEqual([['/bin/sh', ['sh', '-c', 'exit 7'], {}]]);

    const unusable = fakeProcess('darwin', { exitCode: 'not a status' });
    skipWorkerJoinOnExit(unusable.host); unusable.exit(0);
    expect(unusable.execve.mock.calls).toEqual([['/bin/sh', ['sh', '-c', 'exit 1'], {}]]);
  });

  // A read on the silent stdin pipe occupies a libuv worker forever, as an unwakeable worker does.
  it.runIf(process.platform === 'darwin')('ends a process whose libuv worker never returns, after earlier exit listeners', async () => {
    const ended = await runChild(`
      import { read, writeSync } from 'node:fs';
      const { skipWorkerJoinOnExit } = await import(process.argv[1]);
      process.once('exit', () => writeSync(1, 'earlier listener ran'));
      skipWorkerJoinOnExit();
      read(0, Buffer.alloc(1), () => {});
      process.exit(7);
    `);
    expect(ended).toEqual({ code: 7, signal: null, stdout: 'earlier listener ran', stderr: '' });
  }, 30_000);

  it.runIf(process.platform === 'darwin')('keeps the exit code of a process that ends by itself', async () => {
    const ended = await runChild(`
      const { skipWorkerJoinOnExit } = await import(process.argv[1]);
      skipWorkerJoinOnExit();
      process.stdin.destroy();
      process.exitCode = 3;
    `);
    expect(ended).toEqual({ code: 3, signal: null, stdout: '', stderr: '' });
  }, 30_000);
});

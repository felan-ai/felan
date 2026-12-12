import { accessSync, constants } from 'node:fs';

const SHELL = '/bin/sh';

/** @internal */
export interface ExitingProcess {
  readonly platform: NodeJS.Platform;
  readonly exitCode?: number | string | null | undefined;
  execve?(file: string, args?: readonly string[], env?: NodeJS.ProcessEnv): never;
  once(event: 'exit', listener: (code: number) => void): unknown;
}

/**
 * Ends the process through an image replacement instead of Node's own exit.
 *
 * Node joins every libuv worker while exiting. macOS can leave an idle worker of a long-lived
 * process unwakeable (libuv/libuv#5280), so a daemon that had finished stopping stayed behind
 * inside exit() forever. A shell that exits at once keeps the exit status and joins nothing.
 * Call it last: an 'exit' listener added afterwards never runs.
 */
export function skipWorkerJoinOnExit(host: ExitingProcess = process): void {
  if (host.platform !== 'darwin' || !host.execve) return;
  host.once('exit', code => {
    const status = Number(host.exitCode ?? code);
    // A failed execve aborts the process, so the shell must be known to run.
    try { accessSync(SHELL, constants.X_OK); } catch { return; }
    host.execve?.(SHELL, ['sh', '-c', `exit ${Number.isInteger(status) ? status & 0xff : 1}`], {});
  });
}

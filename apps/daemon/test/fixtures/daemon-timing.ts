import childProcess, { type ChildProcess } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { syncBuiltinESMExports } from 'node:module';
import { join, resolve } from 'node:path';
import { aroundEach, vi } from 'vitest';
import { reportDaemonTiming } from '../../../../scripts/daemon-process-timing.mjs';

const ms = (value: number | undefined) => value === undefined ? '-' : `${Math.round(value)}ms`;
const between = (from: number | undefined, to: number | undefined) => from === undefined || to === undefined ? undefined : to - from;

export function logDaemonTestDurations(label = 'daemon'): void {
  aroundEach(async (runTest, { task }) => {
    const started = performance.now();
    try { await runTest(); }
    finally { reportDaemonTiming(label, 'test', performance.now() - started, `name=${JSON.stringify(task.name)}`); }
  });
}

type Role = 'daemon' | 'launcher';
type ChildExit = { code: number | null; signal: NodeJS.Signals | null } | { error: Error };
type TraceIdentity = { pid: number; role: Role; origin: number };
type StartupTrace = TraceIdentity & { phases: string[]; firstOutput?: number; listening?: number; ready?: number; launch?: number };
type ExitTrace = TraceIdentity & { nodeExit: number; code: number };

export function createDaemonTiming(label: string, runtimeDirectory: string) {
  const directory = resolve(runtimeDirectory);
  const traceFile = join(directory, `.test-daemon-timing-${randomUUID()}.log`);
  // The detached supervisor discards its temporary stderr capture after readiness.
  const preload = `
    import { appendFileSync } from 'node:fs';
    import { resolve } from 'node:path';
    const args = process.argv.slice(1);
    const directory = ${JSON.stringify(directory)};
    const target = args.some(arg => {
      if (!arg.startsWith('{')) return false;
      try {
        const target = JSON.parse(arg);
        return target.kind === 'isolated' && resolve(target.directory) === directory;
      } catch { return false; }
    });
    const runtimeArg = args.indexOf('--daemon-runtime');
    const launcher = runtimeArg !== -1 && args[runtimeArg + 1] && resolve(args[runtimeArg + 1]) === directory;
    if (target || launcher) {
      const identity = { pid: process.pid, role: target ? 'daemon' : 'launcher', origin: performance.timeOrigin };
      const phases = ['node-preload@' + performance.now().toFixed(1) + 'ms'];
      const record = (...entries) => {
        try {
          appendFileSync(${JSON.stringify(traceFile)}, entries.map(entry => JSON.stringify({ ...identity, ...entry }) + '\\n').join(''), { mode: 0o600 });
        } catch { /* Diagnostics must not change daemon behavior if the test removes its runtime. */ }
      };
      let saved = false;
      let firstOutput, listening, ready, launch;
      const startup = () => ({ phases, firstOutput, listening, ready, launch });
      process.once('exit', code => {
        const exit = { nodeExit: performance.now(), code };
        if (saved) record(exit);
        else record(startup(), exit);
      });
      for (const stream of [process.stdout, process.stderr]) {
        const write = stream.write;
        stream.write = function (chunk, ...rest) {
          firstOutput ??= performance.now();
          if (!saved && stream === process.stderr && typeof chunk === 'string') {
            const phase = /^Daemon (?:startup|foreground launcher) ([\\d.]+) ms: ([^\\r\\n]+)\\r?\\n$/.exec(chunk);
            if (phase) {
              phases.push(phase[2].replaceAll(' ', '-') + '@' + phase[1] + 'ms');
              if (phase[2] === 'IPC listening') listening = Number(phase[1]);
              if (phase[2] === 'spawning host') launch = Number(phase[1]);
              if (phase[2] === 'printing foreground readiness' || phase[2] === 'launcher acknowledged readiness') ready = Number(phase[1]);
              if (launch !== undefined || ready !== undefined) {
                saved = true;
                record(startup());
              }
            }
          }
          return Reflect.apply(write, this, [chunk, ...rest]);
        };
      }
    }
  `;
  const importOption = `--import=data:text/javascript;base64,${Buffer.from(preload).toString('base64')}`;
  let startAt: number | undefined;
  let readyAt: number | undefined;
  let spawned: { role: Role; pid: number | undefined; at: number | undefined } | undefined;
  let exited: { at: number; code: number | null; signal: NodeJS.Signals | null } | undefined;
  let spawnError: string | undefined;
  let flushed = false;
  const stops: Array<{ method: string; at: number; ack?: { at: number; outcome: string } }> = [];

  return {
    startRequest(): void { startAt = performance.now(); },
    ready(): void { readyAt = performance.now(); },
    observeChild(child: ChildProcess, role: Role = 'daemon', launch = performance.now()): Promise<ChildExit> {
      spawned = { role, pid: child.pid, at: child.pid === undefined ? undefined : launch };
      return new Promise(resolve => {
        child.once('exit', (code, signal) => {
          exited = { at: performance.now(), code, signal };
          resolve({ code, signal });
        });
        child.once('error', (error: NodeJS.ErrnoException) => {
          spawnError = error.code ?? error.name;
          resolve({ error });
        });
      });
    },
    stopRequest(method: string): (outcome: string) => void {
      const stop: (typeof stops)[number] = { method, at: performance.now() };
      stops.push(stop);
      return outcome => { stop.ack = { at: performance.now(), outcome }; };
    },
    env(baseEnv: NodeJS.ProcessEnv = process.env): NodeJS.ProcessEnv {
      return { ...baseEnv, FELAN_DAEMON_STARTUP_TRACE: '1', NODE_OPTIONS: [baseEnv.NODE_OPTIONS, importOption].filter(Boolean).join(' ') };
    },
    flush(): void {
      if (flushed || startAt === undefined) return;
      flushed = true;
      const traces: Array<StartupTrace | ExitTrace> = [];
      try {
        for (const row of readFileSync(traceFile, 'utf8').split('\n').slice(0, -1)) traces.push(JSON.parse(row) as StartupTrace | ExitTrace);
      } catch { /* Keep parent timings if the child never wrote its summary. */ }
      const startup = traces.find((trace): trace is StartupTrace => trace.role === 'daemon' && 'phases' in trace);
      const nodeExit = traces.find((trace): trace is ExitTrace => trace.role === 'daemon' && 'nodeExit' in trace);
      const launcher = traces.find((trace): trace is StartupTrace => trace.role === 'launcher' && 'phases' in trace);
      const child = spawned;
      const direct = child?.role === 'daemon';
      const pid = startup?.pid ?? nodeExit?.pid ?? (direct ? child.pid : undefined) ?? '-';
      const parentTime = (trace: TraceIdentity | undefined, elapsed: number | undefined) =>
        trace && elapsed !== undefined ? trace.origin + elapsed - performance.timeOrigin : undefined;
      const launch = (direct ? child.at : parentTime(launcher, launcher?.launch)) ?? startAt;
      const duration = between(launch, parentTime(startup, startup?.ready) ?? readyAt);
      const fields = [`pid=${pid}`, `spawn=${ms(between(startAt, launch))}`, `first-output=${ms(between(launch, parentTime(startup, startup?.firstOutput)))}`,
        `listening=${ms(between(launch, parentTime(startup, startup?.listening)))}`, `ready=${ms(duration)}`,
        `command-ready=${ms(between(startAt, readyAt))}`,
        `phases=${startup?.phases.join(',') ?? '-'}`];
      if (child?.role === 'launcher') {
        fields.push(`launcher-pid=${child.pid ?? '-'}`, `launcher-spawn=${ms(between(startAt, child.at))}`, `launcher-phases=${launcher?.phases.join(',') ?? '-'}`);
      }
      if (spawnError) fields.push(`spawn-error=${spawnError}`);
      reportDaemonTiming(label, 'start', duration, fields.join(' '));

      if (!stops.length && !exited && !nodeExit) return;
      const stopAt = stops[0]?.at;
      const daemonExit = direct ? exited : undefined;
      const daemonExitAt = daemonExit?.at ?? parentTime(nodeExit, nodeExit?.nodeExit);
      const exitAfter = between(stopAt, daemonExitAt);
      const requests = stops.map(request => `${request.method}@${ms(between(stopAt, request.at))}`).join(',') || '-';
      const acks = stops.map(({ ack }) => ack ? `${ack.outcome}@${ms(between(stopAt, ack.at))}` : '-').join(',') || '-';
      const accepted = stops.findLast(({ ack }) => ack?.outcome === 'accepted')?.ack;
      const stopFields = [`pid=${pid}`, `request=${requests}`, `ack=${acks}`, `exit=${ms(exitAfter)}`, `ack-to-exit=${ms(between(accepted?.at, daemonExitAt))}`,
        `code=${daemonExit?.code ?? nodeExit?.code ?? '-'}`, `signal=${daemonExit?.signal ?? '-'}`];
      if (child?.role === 'launcher') stopFields.push(`launcher-exit=${ms(between(stopAt, exited?.at))}`, `launcher-code=${exited?.code ?? '-'}`, `launcher-signal=${exited?.signal ?? '-'}`);
      reportDaemonTiming(label, 'stop', exitAfter, stopFields.join(' '));
    },
  };
}

export async function observeDetachedLaunch<T>(timing: ReturnType<typeof createDaemonTiming>, exits: Promise<unknown>[], run: () => Promise<T>): Promise<T> {
  const env = timing.env();
  const { NODE_OPTIONS, FELAN_DAEMON_STARTUP_TRACE } = process.env;
  vi.stubEnv('NODE_OPTIONS', env.NODE_OPTIONS);
  vi.stubEnv('FELAN_DAEMON_STARTUP_TRACE', env.FELAN_DAEMON_STARTUP_TRACE);
  const originalSpawn = childProcess.spawn;
  const spy = vi.spyOn(childProcess, 'spawn').mockImplementation((command, args, options) => {
    const launch = performance.now();
    const child = originalSpawn(command, args, options);
    if (options?.detached && options.env?.NODE_OPTIONS === env.NODE_OPTIONS) {
      exits.push(timing.observeChild(child, 'daemon', launch));
    }
    return child;
  });
  syncBuiltinESMExports();
  timing.startRequest();
  try { const result = await run(); timing.ready(); return result; }
  finally {
    spy.mockRestore(); syncBuiltinESMExports();
    vi.stubEnv('NODE_OPTIONS', NODE_OPTIONS);
    vi.stubEnv('FELAN_DAEMON_STARTUP_TRACE', FELAN_DAEMON_STARTUP_TRACE);
  }
}

import { spawn } from 'node:child_process';
import { resolve } from 'node:path';
import type { DaemonIdentity } from '@felan-ai/session-protocol';
import type { SessionClient, SessionClientOptions } from './client/client.js';
import { clientDaemonTarget } from './client-daemon-target.js';
import { resolveClientHostComposition, resolveInstalledDaemonEntrypoint } from './daemon-entrypoint.js';
import { FELAN_VERSION } from './version.js';
import { DAEMON_VERSION } from '@felan-ai/daemon/version';
import { formatHostBlocked, hostBlockedRejection, type DaemonRecovery } from './client/daemon-blocked.js';
import { DAEMON_COMMANDS, suggestCommand } from './cli-command-suggestions.js';
import { formatDaemonBuildMismatch } from './client/build-mismatch.js';

const usage = 'Usage: felan daemon [status|start|foreground|stop|restart|logs] [--daemon-runtime <dir>] [--host-config <path>] [--force] [--json]';
const absent = (error: unknown) => ['ENOENT', 'stale_endpoint', 'unavailable'].includes((error as { code?: string }).code ?? '');

export async function runDaemonCommand(args: readonly string[], io: { writeOutput(line: string): void; writeError(line: string): void }, dependencies: {
  createClient?: (options: SessionClientOptions) => SessionClient;
  foreground?: (target: ReturnType<typeof clientDaemonTarget>) => Promise<number>;
} = {}): Promise<number> {
  const action = args[0] && !args[0].startsWith('-') ? args[0] : 'status';
  let force = false; let json = false; let daemonRuntime: string | undefined; let hostConfigPath: string | undefined;
  try {
    if (!DAEMON_COMMANDS.includes(action as typeof DAEMON_COMMANDS[number])) {
      const suggestion = suggestCommand(action, DAEMON_COMMANDS);
      throw new Error(`Unknown daemon command: ${action}.${suggestion ? ` Did you mean: felan daemon ${suggestion}?` : ''}\n${usage}`);
    }
    if (args.includes('--help') || args.includes('-h')) { io.writeOutput(usage); return 0; }
    for (let i = action === args[0] ? 1 : 0; i < args.length; i++) {
      const arg = args[i];
      if (arg === '--force') force = true;
      else if (arg === '--json') json = true;
      else if (arg === '--daemon-runtime' || arg === '--host-config') {
        const value = args[++i]; if (!value || value.startsWith('-')) throw new Error(usage);
        if (arg === '--daemon-runtime') daemonRuntime = resolve(value);
        else hostConfigPath = resolve(value);
      } else throw new Error(usage);
    }
    if (force && !['stop', 'restart'].includes(action)) throw new Error('--force applies only to stop/restart.');
    if (json && action !== 'status') throw new Error('--json applies only to status.');
  } catch (error) { io.writeError((error as Error).message); return 1; }
  const quote = (value: string) => /^[\w\-./~:@]+$/u.test(value) ? value : `'${value.replaceAll("'", "'\\''")}'`;
  const restartCommand = ['felan', 'daemon', 'restart', ...(daemonRuntime ? ['--daemon-runtime', quote(daemonRuntime)] : []),
    ...(hostConfigPath ? ['--host-config', quote(hostConfigPath)] : [])].join(' ');
  const target = clientDaemonTarget(daemonRuntime ? { daemonRuntime } : {});
  if (action === 'foreground') return (dependencies.foreground ?? foreground)(target, hostConfigPath);
  const [{ resolveDaemonTarget }, { holdRefusal, requestDaemonRestart, waitForDaemonStop }] = await Promise.all([
    import('@felan-ai/daemon/client'), import('./client/daemon-stop.js'),
  ]);
  const report = (running: boolean, fields: Record<string, unknown> = {}) => io.writeOutput(JSON.stringify({ running,
    endpoint: resolveDaemonTarget(target).endpoint, clientVersion: FELAN_VERSION, ...fields }));
  let client: SessionClient | undefined;
  const lifetime = new AbortController();
  const interrupt = () => { lifetime.abort(); client?.close(); };
  process.once('SIGINT', interrupt); process.once('SIGTERM', interrupt);
  try {
    const connect = async (launch = false, replacing?: DaemonIdentity) => {
      client?.close();
      const expectedComposition = dependencies.createClient ? undefined : await resolveClientHostComposition(target, hostConfigPath);
      const options: SessionClientOptions = { target, clientVersion: FELAN_VERSION, expectedDaemonVersion: DAEMON_VERSION, ...(expectedComposition ? { expectedComposition } : {}), kind: 'tui', reconnectAttempts: 0,
        diagnostics: event => { if (event.event === 'daemon.launch.elevated') io.writeError(event.message); },
        ...(launch ? { launch: { entrypoint: resolveInstalledDaemonEntrypoint(), ...(hostConfigPath ? { hostConfigPath } : {}), ...(replacing ? { replacing } : {}) } } : {}) };
      client = dependencies.createClient ? dependencies.createClient(options) : new (await import('./client/client.js')).SessionClient(options);
      try { await client.connect(); }
      catch (error) { if (client.status !== 'incompatible' || !client.identity) throw error; }
      return client;
    };
    try { await connect(action === 'start'); }
    catch (error) {
      if (!absent(error)) throw error;
      if (action === 'restart') { await connect(true); io.writeOutput(`Daemon started (${client!.identity!.instanceId}).`); return 0; }
      else if (json) { report(false); return 0; }
      else { io.writeOutput('Daemon is not running.'); return action === 'status' || action === 'stop' ? 0 : 1; }
    }
    const active = client!;
    if (action === 'stop' || action === 'restart') {
      const identity = active.identity!;
      const recovery: DaemonRecovery = { client: 'cli', action, ...(daemonRuntime ? { daemonRuntime } : {}) };
      const status = await active.control('host.status');
      if (!force && status.state === 'blocked') throw new Error(formatHostBlocked(status.blocked, recovery));
      const response = action === 'stop' ? await active.control('host.stop', force ? 'force' : 'drain')
        : await requestDaemonRestart(active, force, { status, onHold: () => io.writeOutput('Waiting for running steps to finish before restarting…') });
      if (response.outcome !== 'accepted') throw new Error(response.error?.code === 'host_blocked'
        ? hostBlockedRejection(response.error.message, response.blocked ?? status.blocked, recovery)
        : holdRefusal(response, recovery) ?? 'Daemon control was not accepted; inspect status before retrying.');
      await waitForDaemonStop(active, lifetime.signal, recovery);
      if (action === 'restart') { await connect(true, identity); io.writeOutput(`Daemon restarted (${client!.identity!.instanceId}).`); }
      else io.writeOutput('Daemon stopped.');
      return 0;
    }
    if (active.status === 'incompatible') {
      const status = await active.control('host.status');
      if (json) { report(true, { compatible: false, daemonVersion: status.daemonVersion, state: status.state }); return 0; }
      io.writeOutput(`Daemon ${status.daemonVersion}: ${status.state}. Its protocol or provider configuration is incompatible with this installation; run ${restartCommand}.`);
      if (status.state === 'blocked') io.writeOutput(formatHostBlocked(status.blocked, { client: 'cli', ...(daemonRuntime ? { daemonRuntime } : {}) }));
      return action === 'status' ? 0 : 1;
    }
    if (action === 'logs') {
      let cursor: string | undefined;
      for (let page = 0; page < 64; page++) {
        const response = await active.request('host.logs', { limit: 100, ...(cursor ? { cursor } : {}) });
        if (response.outcome !== 'accepted') throw new Error('Daemon logs are unavailable or changed; request them again.');
        for (const entry of response.result.entries) io.writeOutput(`${new Date(entry.timestamp).toISOString()} ${entry.level}: ${entry.message}`);
        cursor = response.result.cursor; if (!cursor) return 0;
      }
      throw new Error('Daemon log page limit exceeded.');
    }
    const response = await active.request('host.status', {});
    if (response.outcome !== 'accepted') throw new Error('Daemon status is unavailable.');
    const status = response.result;
    if (json) {
      report(true, { compatible: true, daemonVersion: status.daemonVersion, state: status.state, sessions: status.active.sessions, runs: status.active.runs,
        activeTasks: status.active.work, attachments: status.active.attachments, restartRequired: active.buildMismatch !== undefined,
        setupNeeds: status.setupNeeds.map(need => need.message) });
      return 0;
    }
    io.writeOutput(`Daemon ${status.daemonVersion}: ${status.state}\nSessions: ${status.active.sessions}; runs: ${status.active.runs}; active tasks: ${status.active.work}; attachments: ${status.active.attachments}`);
    if (active.buildMismatch) io.writeOutput(formatDaemonBuildMismatch(active.buildMismatch, `Run ${restartCommand} to apply the new build.`));
    if (status.state === 'blocked') io.writeOutput(formatHostBlocked(status.blocked, { client: 'cli', ...(daemonRuntime ? { daemonRuntime } : {}) }));
    for (const need of status.setupNeeds) io.writeOutput(need.message);
    return 0;
  } catch (error) {
    const message = error instanceof Error ? error.message : 'Daemon operation failed.';
    if (json) io.writeOutput(JSON.stringify({ error: message })); else io.writeError(message);
    return 1;
  }
  finally { client?.close(); process.off('SIGINT', interrupt); process.off('SIGTERM', interrupt); }
}

async function foreground(target: ReturnType<typeof clientDaemonTarget>, hostConfigPath?: string): Promise<number> {
  if (target.kind === 'isolated' && process.env.FELAN_DAEMON_STARTUP_TRACE === '1') {
    process.stderr.write(`Daemon foreground launcher ${performance.now().toFixed(1)} ms: spawning host\n`);
  }
  const child = spawn(process.execPath, [resolveInstalledDaemonEntrypoint(), JSON.stringify(target), ...(hostConfigPath ? ['--host-config', hostConfigPath] : []), '--foreground'], { stdio: 'inherit', ...(process.platform === 'win32' ? {} : { windowsHide: true }) });
  // Windows delivers Ctrl+C to the shared console; child.kill would call TerminateProcess.
  const stop = () => { if (process.platform !== 'win32') child.kill('SIGINT'); };
  process.once('SIGINT', stop); process.once('SIGTERM', stop);
  try { return await new Promise<number>((resolve, reject) => { child.once('error', reject); child.once('exit', (code, signal) => resolve(code ?? (signal ? 1 : 0))); }); }
  finally { process.off('SIGINT', stop); process.off('SIGTERM', stop); }
}

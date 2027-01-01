import type { DaemonTarget } from './target.js';
import { resolveDaemonTarget } from './target.js';
import { installWindowsConsoleDefaults } from './windows-console.js';
import { publishDaemonReadiness } from './supervisor.js';
import { DAEMON_VERSION } from '../version.js';
import { DaemonIdentitySchema, parseSchema, type DaemonIdentity } from '@felan-ai/session-protocol';
import type { HostManager } from './host-config.js';

export async function runDaemonProcess(args: readonly string[], manager?: HostManager): Promise<void> {
  installWindowsConsoleDefaults();
  if (args.length < 1 || args[0]!.length > 65_536) throw new Error('Invalid daemon launch arguments.');
  const target = parseTarget(args[0]!);
  let foreground = false;
  let hostConfigPath: string | undefined;
  let replacing: DaemonIdentity | undefined;
  for (let index = 1; index < args.length; index++) {
    const option = args[index];
    if (option === '--foreground' && !foreground) { foreground = true; continue; }
    if ((option === '--host-config' || option === '--replace') && index + 1 < args.length) {
      const value = args[++index]!;
      if (!value || value.length > 65_536) throw new Error('Invalid daemon launch arguments.');
      if (option === '--host-config' && hostConfigPath === undefined) hostConfigPath = value;
      else if (option === '--replace' && replacing === undefined) replacing = parseSchema(DaemonIdentitySchema, JSON.parse(value));
      else throw new Error('Invalid daemon launch arguments.');
      continue;
    }
    throw new Error('Invalid daemon launch arguments.');
  }
  const activeManager: HostManager = manager ?? { packageName: '@felan-ai/daemon', version: DAEMON_VERSION,
    resolveFrom: new URL('../index.js', import.meta.url).href };
  const trace = target.kind === 'isolated' && process.env.FELAN_DAEMON_STARTUP_TRACE === '1' ? (phase: string) => {
    process.stderr.write(`Daemon startup ${performance.now().toFixed(1)} ms: ${phase}\n`);
  } : undefined;
  trace?.('loading service modules');
  const { startDaemonService } = await import('./service.js');
  trace?.('service modules loaded');
  const service = await startDaemonService(target, { ...(replacing ? { replacing } : {}), ...(hostConfigPath ? { hostConfigPath } : {}), manager: activeManager, ...(trace ? { trace } : {}) });
  let failed = false;
  let removedRuntimeExit: Promise<void> | undefined;
  const exitIfRuntimeRemoved = (): boolean => {
    if (!service.owner.runtimeDirectoryRemoved) return false;
    removedRuntimeExit ??= service.registry.settleWriters().then(() => {
      if (!service.owner.runtimeDirectoryRemoved) return;
      // A normal drain writes management outcomes and closes session files. Ownership is already fenced.
      process.stderr.write('Daemon runtime directory was removed. Local writers settled; the daemon is stopping.\n');
      process.exit(1);
    }).catch(() => {
      failed = true; removedRuntimeExit = undefined;
      process.stderr.write('Daemon shutdown is blocked. Local writers did not settle after runtime removal.\n');
    });
    return true;
  };
  const removeLoss = service.owner.onLost(() => { exitIfRuntimeRemoved(); });
  const stop = () => {
    try { service.owner.assertCurrent(); } catch { /* Ownership loss is handled without a store-writing drain when safe. */ }
    if (exitIfRuntimeRemoved()) return;
    void service.requestStop().then(response => {
      if (response.outcome !== 'accepted') throw new Error('Shutdown was not accepted.');
    }).catch(() => { failed = true; process.stderr.write('Daemon shutdown is blocked. Inspect status and use explicit force only when appropriate.\n'); });
  };
  const fail = () => { failed = true; stop(); };
  process.on('SIGINT', stop); process.on('SIGTERM', stop); process.on('uncaughtException', fail); process.on('unhandledRejection', fail);
  try {
    trace?.(foreground ? 'printing foreground readiness' : 'sending readiness frame');
    if (foreground) process.stdout.write(`Felan daemon ${DAEMON_VERSION}: ${service.lifecycle.state}\n`);
    else {
      try { await publishDaemonReadiness(service.owner, DAEMON_VERSION, 10_000); trace?.('launcher acknowledged readiness'); }
      catch { failed = true; stop(); }
    }
    await service.stopped;
  } finally {
    removeLoss();
    process.off('SIGINT', stop); process.off('SIGTERM', stop); process.off('uncaughtException', fail); process.off('unhandledRejection', fail);
    if (failed) process.exitCode = 1;
  }
}

function parseTarget(text: string): DaemonTarget {
  const value: unknown = JSON.parse(text);
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid daemon target.');
  const kind = Reflect.get(value, 'kind');
  const keys = kind === 'production' ? ['kind', 'agentDir', 'storeRoots'] : kind === 'isolated' ? ['kind', 'directory', 'namespaceId', 'storeRoots'] : [];
  if (!keys.length || Object.keys(value).some(key => !keys.includes(key))) throw new Error('Invalid daemon target fields.');
  const target = value as DaemonTarget;
  resolveDaemonTarget(target); return target;
}

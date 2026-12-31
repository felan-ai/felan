import { AsyncLocalStorage } from 'node:async_hooks';
import { createHash, randomUUID } from 'node:crypto';
import { join, posix, resolve, win32 } from 'node:path';
import { setImmediate as yieldTurn } from 'node:timers/promises';
import { isDeepStrictEqual, stripVTControlCharacters } from 'node:util';
import { DEFAULT_MAX_BYTES, getShellConfig, truncateTail } from '@earendil-works/pi-coding-agent';
import type { AgentRuntime, AgentRuntimeInteractiveTerminalOptions, AgentRuntimeProcess, AgentRuntimeStorage, AgentRuntimeTerminationSignal } from '@felan-ai/agent-core';
import { LIMITS, canonicalRequestPayload, type OperationParams, type Process as ProcessView } from '@felan-ai/session-protocol';
import type { DaemonControlStore } from './control-store.js';
import type { ControlResource } from './control-state.js';
import type { ProcessAdapter, ProcessRecord } from './process-adapter.js';
import { boundedText } from './projection.js';
import { readOwnedOutputRange } from './session-files.js';
import { pathInside } from './target.js';

const FOREGROUND_RESOURCE_PREFIX = 'foreground:';

async function inspectWindowsProcess(runtime: AgentRuntime, pid: number) {
  const root = process.env.SystemRoot;
  if (!root || !/^[a-z]:[\\/]/iu.test(root) || /[\u0000-\u001f\u007f]/u.test(root)) throw new Error('The Windows system directory is unavailable.');
  const executable = win32.join(root, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  if ((await runtime.files?.inspect(executable))?.kind !== 'file') throw new Error('The Windows process inspection executable is unavailable.');
  return runtime.exec(executable, ['-NoProfile', '-NonInteractive', '-Command', `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); $ErrorActionPreference = 'Stop'; Get-CimInstance Win32_Process -Filter 'ProcessId = ${pid}' | Select-Object -ExpandProperty CommandLine`]);
}

/** Matches the command line of `pid` to every identity value; undefined when the probe itself failed. */
async function verifyCommand(runtime: AgentRuntime, pid: number | undefined, windowsHost: boolean, identity: readonly string[]): Promise<boolean | undefined> {
  if (!pid || !Number.isSafeInteger(pid) || pid <= 0) return false;
  const inspection = await (windowsHost ? inspectWindowsProcess(runtime, pid)
    : runtime.exec('ps', ['-o', 'command=', '-p', String(pid)])).catch(() => null);
  if (inspection === null) return undefined;
  return inspection.code === 0 && identity.every(value => inspection.stdout.includes(value));
}

interface Scope { session: string; root: string }
interface Lifetime { scope: Scope; runtime: AgentRuntime; draining: boolean; revoked: boolean }
interface LiveProcess { raw: AgentRuntimeProcess; process: AgentRuntimeProcess; view: ProcessView; transport: boolean; settled: boolean; disposed: boolean; disposal?: Promise<void>; signal?: AgentRuntimeTerminationSignal }
export interface ProcessTrackerOptions {
  store: DaemonControlStore;
  assertCurrent(): void;
  changed(session: string, process: ProcessView, revision: number): void;
  processAdapter?: ProcessAdapter;
  now?: () => number;
}
export interface RegistryProcessOutput {
  data: Uint8Array;
  offset: number;
  nextOffset: number;
  state: 'running' | 'exited' | 'missing' | 'interrupted';
  exitCode?: number;
}

class RuntimeClosedError extends Error {
  constructor() { super('Session runtime is closed to new work.'); }
}

export class RegistryProcesses {
  private readonly live = new Map<string, LiveProcess>();
  private readonly views = new Map<string, ProcessView>();
  private readonly lifetimes = new Set<Lifetime>();
  private readonly starting = new Set<string>();
  private readonly operations = new Map<Promise<unknown>, { scope: Scope; passive: boolean }>();
  private readonly foregroundId = new AsyncLocalStorage<string>();
  private readonly foregroundStarts = new Map<string, string>();
  private readonly cleanup = new AsyncLocalStorage<ReadonlySet<string>>();
  private readonly passiveScope = new AsyncLocalStorage<true>();
  private readonly now: () => number;
  constructor(private readonly options: ProcessTrackerOptions) { this.now = options.now ?? Date.now; }

  wrap(runtime: AgentRuntime, scope: Scope, tasks?: AgentRuntime['tasks']): AgentRuntime {
    const storage = new Map<string, AgentRuntimeStorage>();
    const lifetime: Lifetime = { scope, runtime, draining: false, revoked: false };
    const current = () => this.assertLifetime(lifetime);
    const checked = <T>(operation: () => Promise<T>): Promise<T> => this.track((async () => {
      current(); const value = await operation(); this.options.assertCurrent(); return value;
    })(), scope);
    const wrapped: AgentRuntime = {
      kind: runtime.kind, cwd: runtime.cwd, logger: runtime.logger, ...(runtime.classifier ? { classifier: runtime.classifier } : {}),
      ...(tasks ? { tasks } : {}),
      passive: operation => this.passiveScope.run(true, () => runtime.passive ? runtime.passive(operation) : operation()),
      storage: (kind = 'session') => {
        let result = storage.get(kind);
        if (!result) {
          const original = runtime.storage(kind);
          result = {
            root: original.root,
            readFile: (path, opts) => checked(() => original.readFile(path, opts)),
            writeFile: (path, content) => checked(async () => {
              if (kind === 'session') this.observeJob(path, content, runtime, scope);
              await original.writeFile(path, content);
            }),
            ...(original.replaceFile ? { replaceFile: (path: string, content: Uint8Array) => checked(async () => {
              if (kind === 'session') this.observeJob(path, content, runtime, scope);
              await original.replaceFile!(path, content);
            }) } : {}),
            appendFile: (path, content) => checked(() => original.appendFile(path, content)),
            listFiles: (path, opts) => checked(() => original.listFiles(path, opts)),
            mkdir: (path, opts) => checked(() => original.mkdir(path, opts)),
            remove: (path, opts) => checked(() => original.remove(path, opts)),
            ...(original.removeEmptyDirectory ? { removeEmptyDirectory: (path: string) => checked(() => original.removeEmptyDirectory!(path)) } : {}),
          };
          storage.set(kind, result);
        }
        return result;
      },
      exec: (command, args, opts) => checked(() => runtime.exec(command, args, opts)),
      shell: (command, opts) => checked(() => runtime.shell(command, opts)),
      readFile: (path, opts) => checked(() => runtime.readFile(path, opts)),
      writeFile: (path, content, opts) => checked(() => runtime.writeFile(path, content, opts)),
      ...(runtime.connectLoopbackWebSocket ? { connectLoopbackWebSocket: (url, handlers) => this.track((async () => {
        current();
        const connection = await runtime.connectLoopbackWebSocket!(url, handlers);
        try { current(); }
        catch (error) { connection.close(); throw error; }
        return connection;
      })(), scope) } : {}),
      ...(runtime.watch ? { watch: (path, onChange) => this.track((async () => {
        current();
        const close = await runtime.watch!(path, onChange);
        try { current(); }
        catch (error) { await close(); throw error; }
        return close;
      })(), scope) } : {}),
      listFiles: (path, opts) => checked(() => runtime.listFiles(path, opts)),
      mkdir: (path, opts) => checked(() => runtime.mkdir(path, opts)),
      remove: (path, opts) => checked(() => runtime.remove(path, opts)),
      ...(runtime.files ? { files: {
        inspect: path => checked(() => runtime.files!.inspect(path)),
        canonicalPath: path => checked(() => runtime.files!.canonicalPath(path)),
        move: (source, target) => checked(() => runtime.files!.move(source, target)),
        removeEmptyDirectory: path => checked(() => runtime.files!.removeEmptyDirectory(path)),
        touch: (path, modifiedAt) => checked(() => runtime.files!.touch(path, modifiedAt)),
        ensurePrivateDirectory: (path, options) => checked(() => runtime.files!.ensurePrivateDirectory(path, options)),
        snapshot: (path, maxBytes) => checked(() => runtime.files!.snapshot(path, maxBytes)),
        append: (path, content, expected) => checked(() => runtime.files!.append(path, content, expected)),
      } } : {}),
      ...(runtime.readAgentFile ? { readAgentFile: (path: string) => checked(() => runtime.readAgentFile!(path)) } : {}),
      ...(runtime.privateRuntime ? { privateRuntime: { ensureDirectory: (name: string) => checked(() => runtime.privateRuntime!.ensureDirectory(name)) } } : {}),
      ...(runtime.processes ? { processes: {
        startShell: (command, opts) => this.start(lifetime, 'foreground', command, opts?.cwd, () => runtime.processes!.startShell(command, opts), this.foregroundId.getStore()),
        ...(runtime.processes.startStdio ? { startStdio: (command: string, args: readonly string[], opts?: Parameters<NonNullable<NonNullable<AgentRuntime['processes']>['startStdio']>>[2]) => this.start(lifetime, 'foreground', command, opts?.cwd, () => runtime.processes!.startStdio!(command, args, opts), undefined, true) } : {}),
      } } : {}),
      ...(runtime.terminals ? { terminals: {
        startShell: async (command, opts) => {
          const id = opts?.id ?? randomUUID();
          await this.start(lifetime, 'pty', command, opts?.cwd, () => runtime.terminals!.startShell(command, opts), id);
          return this.terminalHandle(lifetime, id)!;
        },
        attach: id => this.terminalHandle(lifetime, id),
        ...(runtime.terminals.startInteractive ? {
          startInteractive: (opts: AgentRuntimeInteractiveTerminalOptions) => this.track((async () => {
            this.assertLifetime(lifetime, true);
            const terminal = await runtime.terminals!.startInteractive!(opts);
            try { this.options.assertCurrent(); }
            catch (error) { await terminal.dispose(); throw error; }
            return terminal;
          })(), scope),
        } : {}),
      } } : {}),
    };
    lifetime.runtime = wrapped; this.lifetimes.add(lifetime);
    return wrapped;
  }

  seal(session: string): void { for (const lifetime of this.lifetimes) if (lifetime.scope.session === session) lifetime.draining = true; }
  revoke(session: string): void { for (const lifetime of this.lifetimes) if (lifetime.scope.session === session) { lifetime.revoked = true; this.lifetimes.delete(lifetime); } }
  revokeRuntime(runtime: AgentRuntime): void { for (const lifetime of this.lifetimes) if (lifetime.runtime === runtime) { lifetime.revoked = true; this.lifetimes.delete(lifetime); } }
  sealAll(): void { for (const lifetime of this.lifetimes) lifetime.draining = true; }
  withCleanup<T>(session: string | readonly string[], operation: () => Promise<T>): Promise<T> {
    return this.cleanup.run(new Set([...(this.cleanup.getStore() ?? []), ...(typeof session === 'string' ? [session] : session)]), operation);
  }

  private assertLifetime(lifetime: Lifetime, starting = false): void {
    this.options.assertCurrent();
    if (!lifetime.scope.session) throw new Error('Session runtime is not bound yet.');
    if (lifetime.revoked || lifetime.draining && (starting || !this.cleanup.getStore()?.has(lifetime.scope.session))) throw new RuntimeClosedError();
  }

  private runtime(session: string, root: string): AgentRuntime | undefined {
    return [...this.lifetimes].reverse().find(item => !item.revoked && item.scope.session === session && item.scope.root === root)?.runtime;
  }

  private terminalHandle(lifetime: Lifetime, id: string): AgentRuntimeProcess | undefined {
    this.assertLifetime(lifetime);
    const live = this.live.get(id);
    if (!live || live.view.root !== lifetime.scope.root || live.view.kind !== 'pty') return undefined;
    const checked = <T>(operation: () => Promise<T>) => {
      this.assertLifetime(lifetime);
      return this.track(operation(), lifetime.scope);
    };
    return {
      pid: live.raw.pid,
      read: (offset, options) => checked(() => live.process.read(offset, options)),
      write: content => checked(() => live.process.write(content)),
      terminate: signal => checked(() => live.process.terminate(signal)),
      ...(live.process.interrupt ? { interrupt: () => checked(() => live.process.interrupt!()) } : {}),
      dispose: async () => {},
    };
  }

  list(root: string): ProcessView[] {
    return this.options.store.resources(root).map(row => this.views.get(row.id) ?? resourceView(row));
  }

  prepareForeground(session: string, settings: { shell?: string | undefined; prefix?: string | undefined } = {}) {
    const lifetime = this.currentLifetime(session); this.assertLifetime(lifetime, true);
    if (!lifetime.runtime.processes) throw processFault('unavailable', 'Foreground processes are unavailable.');
    const shell = getShellConfig(settings.shell).shell;
    return { shell, prefix: settings.prefix, assertCurrent: () => this.assertLifetime(lifetime, true) };
  }

  async startForeground(requestId: string, session: string, params: OperationParams<'shell.execute'>,
    prepared = this.prepareForeground(session)): Promise<{ resourceId: string }> {
    const lifetime = this.currentLifetime(session);
    this.assertLifetime(lifetime, true);
    const request = this.options.store.request(requestId);
    if (request?.session !== session || request.op !== 'shell.execute' || request.phase !== 'dispatch_intent') throw new Error('Foreground start requires its committed shell dispatch.');
    const payload = canonicalRequestPayload({ v: 1, id: requestId, op: 'shell.execute', session, params });
    if (request.identity.bytes !== Buffer.byteLength(payload) || request.identity.sha256 !== createHash('sha256').update(payload).digest('hex')) throw new Error('Shell command differs from its admitted payload.');
    if (!lifetime.runtime.processes) throw new Error('Foreground processes are unavailable.');
    if (this.foregroundStarts.has(requestId)) throw new Error('Foreground dispatch cannot be repeated.');
    const resourceId = `${FOREGROUND_RESOURCE_PREFIX}${requestId}`;
    if (this.options.store.resource(resourceId)) throw processFault('already_resolved', 'Foreground dispatch already has a durable resource intent.');
    this.foregroundStarts.set(requestId, resourceId);
    return this.track((async () => {
      prepared.assertCurrent();
      const command = prepared.prefix ? `${prepared.prefix}\n${params.command}` : params.command;
      const process = await this.foregroundId.run(resourceId, () => lifetime.runtime.processes!.startShell(command, { shellFlavor: 'posix', shell: prepared.shell }));
      this.assertLifetime(lifetime, true);
      const live = this.live.get(resourceId);
      if (!live || live.process !== process || live.view.session !== session) throw new Error('Foreground process identity changed.');
      return { resourceId };
    })().catch(error => { this.foregroundStarts.delete(requestId); throw error; }), lifetime.scope);
  }

  async waitForeground(requester: string, id: string, onOutput?: (output: string) => void): Promise<{ output: string; exitCode: number | undefined; cancelled: boolean; truncated: boolean; fullOutputPath?: string }> {
    const row = this.authorizeResource(requester, id); const live = this.live.get(id);
    if (row.kind !== 'foreground' || !live) throw new Error('Foreground process is unavailable.');
    const lifetime = this.currentLifetime(row.session); this.assertLifetime(lifetime);
    return this.track((async () => {
      let offset = 0; let retained = 0; let total = 0; let discarded = false; const chunks: string[] = [];
      const decoder = new TextDecoder(); let pending = ''; let fullOutputPath: string | undefined;
      const storage = lifetime.runtime.storage('session');
      const append = async (raw: string) => {
        const text = stripVTControlCharacters(raw).replace(/[\x00-\x08\x0B\x0C\x0E-\x1F\uFFF9-\uFFFB\r]/gu, '');
        if (!text) return;
        total += Buffer.byteLength(text);
        if (!fullOutputPath && total > DEFAULT_MAX_BYTES) {
          const directory = join(storage.root, 'shell-output'); await storage.mkdir(directory, { recursive: true });
          fullOutputPath = join(directory, `${id}.log`); await storage.writeFile(fullOutputPath, Buffer.from(chunks.join('')));
        }
        if (fullOutputPath) await storage.appendFile(fullOutputPath, Buffer.from(text));
        chunks.push(text); retained += Buffer.byteLength(text);
        while (retained > DEFAULT_MAX_BYTES * 2 && chunks.length > 1) { retained -= Buffer.byteLength(chunks.shift()!); discarded = true; }
        onOutput?.(truncateTail(chunks.join('')).content);
      };
      try { for (;;) {
        const result = await live.process.read(offset, { waitMs: 1000, maxBytes: LIMITS.processReadBytes });
        this.assertLifetime(lifetime); this.assertLiveIdentity(this.authorizeResource(requester, id), live);
        if (!Number.isSafeInteger(result.nextOffset) || result.nextOffset !== offset + result.output.byteLength || result.output.byteLength > LIMITS.processReadBytes) throw new Error('Foreground output range is unavailable.');
        const decoded = pending + decoder.decode(result.output, { stream: true });
        const split = splitShellOutput(decoded);
        pending = split.pending;
        await append(split.complete); offset = result.nextOffset;
        if (!result.running && result.output.byteLength === 0) {
          await append(pending + decoder.decode());
          const resultText = truncateTail(chunks.join(''));
          return { output: resultText.content, exitCode: result.exitCode, cancelled: result.exitCode === undefined,
            truncated: discarded || resultText.truncated, ...(fullOutputPath ? { fullOutputPath } : {}) };
        }
        if (!result.output.byteLength) await yieldTurn();
      } } finally { for (const [request, resource] of this.foregroundStarts) if (resource === id) this.foregroundStarts.delete(request); }
    })(), lifetime.scope);
  }

  async cancelForeground(session: string): Promise<void> {
    const rows = this.options.store.resources().filter(row => row.session === session && row.kind === 'foreground'
      && row.id.startsWith(FOREGROUND_RESOURCE_PREFIX) && row.state === 'running');
    for (const row of rows) await this.stop(row.root, row.id);
  }

  async read(requester: string, id: string, offset: number, limit: number): Promise<RegistryProcessOutput> {
    if (!Number.isSafeInteger(offset) || offset < 0 || !Number.isSafeInteger(limit) || limit < 1 || limit > LIMITS.processReadBytes) throw new Error('Invalid process read range.');
    const row = this.authorizeResource(requester, id);
    if (row.kind === 'detached') {
      const lifetime = this.currentLifetime(requester); this.assertLifetime(lifetime);
      if (!row.reference || !row.startIdentity) throw new Error('Detached output identity is unavailable.');
      const root = this.currentLifetime(row.root); this.assertLifetime(root);
      const storage = root.runtime.storage('session'); const reference = row.reference;
      const directory = this.options.processAdapter?.storageDirectory(root.runtime);
      if (!directory || !pathInside(directory, reference)) throw new Error('Detached output is outside its root storage.');
      return this.track((async () => {
        const info = this.describeJob(root.runtime, reference, await storage.readFile(reference, { maxBytes: 65536 }));
        this.assertLifetime(lifetime); this.assertLifetime(root);
        const current = this.authorizeResource(requester, id);
        if (current.reference !== reference || current.startIdentity !== row.startIdentity || current.kind !== 'detached'
          || !info || info.id !== id || info.startIdentity !== row.startIdentity || info.kind !== 'detached') throw new Error('Detached output identity changed.');
        const adapter = this.options.processAdapter!;
        if (!adapter.readOutputRange && root.runtime.kind !== 'host') throw processFault('unavailable', 'Remote process output reading is unavailable.');
        const data = adapter.readOutputRange
          ? await adapter.readOutputRange(root.runtime, info.outputPath, offset, limit)
          : readOwnedOutputRange(this.options.store.owner, info.outputPath, offset, limit);
        if (!(data instanceof Uint8Array) || data.byteLength > limit || !Number.isSafeInteger(offset + data.byteLength)) throw new Error('Invalid process output range.');
        this.assertLifetime(lifetime); this.assertLifetime(root); this.authorizeResource(requester, id);
        const state = current.state === 'exited' ? 'exited' : current.state === 'reconciling' ? 'interrupted' : info.status === 'unknown' ? 'missing'
          : info.status !== 'running' ? 'exited' : current.state;
        const exitCode = current.state === 'exited' ? current.exitCode ?? info.exitCode : info.exitCode;
        return { data, offset, nextOffset: offset + data.byteLength, state,
          ...(state === 'exited' && typeof exitCode === 'number' && Number.isInteger(exitCode) ? { exitCode } : {}) };
      })(), lifetime.scope);
    }
    const live = this.live.get(id);
    if (!live) return { data: new Uint8Array(), offset, nextOffset: offset, state: row.state === 'exited' ? 'exited' : row.state === 'interrupted' ? 'interrupted' : 'missing',
      ...(row.exitCode === undefined ? {} : { exitCode: row.exitCode }) };
    const lifetime = this.creatorLifetime(row);
    this.assertLifetime(lifetime);
    this.assertLiveIdentity(row, live);
    return this.track((async () => {
      const snapshot = await live.process.read(offset, { maxBytes: limit });
      this.assertLifetime(lifetime); this.assertLiveIdentity(this.authorizeResource(requester, id), live);
      if (!(snapshot.output instanceof Uint8Array) || snapshot.output.byteLength > limit
        || !Number.isSafeInteger(snapshot.nextOffset) || snapshot.nextOffset !== offset + snapshot.output.byteLength) {
        throw Object.assign(new Error('Process output range is no longer retained.'), { code: 'resync_required' });
      }
      return { data: new Uint8Array(snapshot.output), offset, nextOffset: snapshot.nextOffset,
        state: snapshot.running ? 'running' : 'exited', ...(snapshot.exitCode === undefined ? {} : { exitCode: snapshot.exitCode }) };
    })(), lifetime.scope);
  }

  async write(requester: string, id: string, data: Uint8Array): Promise<number> {
    if (!(data instanceof Uint8Array) || data.byteLength > LIMITS.processWriteBytes) throw new Error('Invalid process input size.');
    const bytes = new Uint8Array(data);
    const row = this.authorizeResource(requester, id); const live = this.live.get(id);
    if (!live || live.disposed || live.disposal || live.settled || !live.view.controllable) throw new Error('Process stdin is unavailable.');
    const lifetime = this.creatorLifetime(row);
    this.assertLifetime(lifetime); this.assertLiveIdentity(row, live);
    return this.track((async () => {
      await live.process.write(bytes);
      this.assertLifetime(lifetime); this.assertLiveIdentity(this.authorizeResource(requester, id), live);
      return bytes.byteLength;
    })(), lifetime.scope);
  }

  assertWritable(requester: string, id: string): void {
    const row = this.authorizeResource(requester, id); const live = this.live.get(id);
    if (!live || live.disposed || live.disposal || live.settled || !live.view.controllable) throw processFault('unavailable', 'Process stdin is unavailable.');
    this.assertLifetime(this.creatorLifetime(row)); this.assertLiveIdentity(row, live);
  }

  async prepareStop(requester: string, id: string): Promise<void> {
    let row = this.authorizeResource(requester, id);
    this.assertLifetime(this.creatorLifetime(row));
    if (row.state === 'exited' || this.live.has(id)) return;
    await this.refresh(row.root);
    row = this.authorizeResource(requester, id); this.assertLifetime(this.creatorLifetime(row));
    if (row.state !== 'exited' && (row.kind !== 'detached' || !this.views.get(id)?.controllable)) throw processFault('unavailable', 'Process identity is missing or unverified.');
  }

  async stopForSession(requester: string, id: string, signal: 'SIGTERM' | 'SIGKILL'): Promise<void> {
    if (signal !== 'SIGTERM' && signal !== 'SIGKILL') throw new Error('Unsupported process termination signal.');
    const row = this.authorizeResource(requester, id);
    const lifetime = this.creatorLifetime(row);
    this.assertLifetime(lifetime);
    return this.track((async () => {
      await this.stop(row.root, id, signal);
      this.assertLifetime(lifetime); this.authorizeResource(requester, id);
    })(), lifetime.scope);
  }

  private currentLifetime(session: string): Lifetime {
    const lifetime = this.openLifetime(session);
    if (!lifetime) throw new Error('Process creator runtime is unavailable.');
    return lifetime;
  }

  private openLifetime(session: string): Lifetime | undefined {
    const stored = this.options.store.sessionMetadata(session);
    return stored.state === 'open' ? [...this.lifetimes].reverse().find(item => !item.revoked && item.scope.session === session && item.scope.root === stored.root) : undefined;
  }

  /** A PTY kept across reload may outlive its child creator's runtime; its root then controls it. */
  private creatorLifetime(row: ControlResource): Lifetime {
    return this.openLifetime(row.session) ?? this.currentLifetime(row.root);
  }

  private authorizeResource(requester: string, id: string): ControlResource {
    this.options.assertCurrent();
    const session = this.options.store.findSessionMetadata(requester);
    const row = this.options.store.resource(id);
    if (!session || session.state !== 'open' || !row || row.root !== session.root) throw new Error('Process not found in the authorized session scope.');
    const creator = this.options.store.findSessionMetadata(row.session);
    if (!creator || creator.root !== row.root) throw new Error('Process creator identity is invalid.');
    let ancestor = creator; const seen = new Set<string>();
    while (ancestor.id !== requester && ancestor.parent && !seen.has(ancestor.id)) {
      seen.add(ancestor.id);
      const parent = this.options.store.findSessionMetadata(ancestor.parent);
      if (!parent || parent.root !== row.root) break;
      ancestor = parent;
    }
    if (ancestor.id !== requester) throw new Error('Process belongs to another session lineage.');
    return row;
  }

  private assertLiveIdentity(row: ControlResource, live: LiveProcess): void {
    if (this.live.get(row.id) !== live || live.view.session !== row.session || live.view.root !== row.root || live.view.kind !== row.kind) throw new Error('Retained process identity changed.');
  }

  blocksEviction(root: string, sessions?: ReadonlySet<string>): boolean { return this.activeCount(root, sessions) > 0; }
  /** In-flight runtime operations plus running or unverified processes of a root, or only of `sessions` in it; stdio service transports are excluded. */
  activeCount(root: string, sessions?: ReadonlySet<string>): number {
    const owns = (scope: Scope) => scope.root === root && (!sessions || sessions.has(scope.session));
    return [...this.operations.values()].filter(({ scope, passive }) => owns(scope) && !passive).length
      + this.options.store.resources(root).filter(row => owns(row) && !this.live.get(row.id)?.transport && (row.state === 'running' || row.state === 'reconciling')).length;
  }
  /** Work a daemon stop would interrupt: in-flight runtime operations and live non-transport processes. Detached jobs survive the daemon. */
  async interruptibleCount(): Promise<number> {
    return [...this.operations.values()].filter(({ passive }) => !passive).length + await this.liveCount();
  }
  /** Live non-transport processes. Unlike an in-flight runtime operation, such a process need not end with its step. */
  async liveCount(): Promise<number> {
    await this.observeLive();
    return [...this.live.values()].filter(item => !item.transport && !item.settled && !item.disposed).length;
  }

  async observeLive(): Promise<void> {
    await Promise.all([...this.live.values()].filter(item => !item.transport).map(item => this.observe(item)));
  }

  /** Roots that still hold undisposed live handles, including PTYs kept by a reload that never reopened its root. */
  liveRoots(): Set<string> { return new Set([...this.live.values()].filter(item => !item.disposed).map(item => item.view.root)); }

  /** Reconciles a root's processes; a failed per-process probe leaves that row unchanged, while store and ownership failures propagate. */
  async refresh(root: string): Promise<void> {
    for (const row of this.options.store.resources(root)) {
      const live = this.live.get(row.id);
      if (live) { await this.observe(live); continue; }
      if (row.state === 'exited') continue;
      // Live handles end with the daemon that started them.
      if (row.kind !== 'detached' && row.state === 'running' && !this.starting.has(row.id)) { this.update(row, 'interrupted'); continue; }
      if (row.kind !== 'detached' || !row.reference || !row.startIdentity) continue;
      const runtime = this.runtime(row.session, root) ?? this.runtime(root, root);
      if (!runtime) continue;
      const adapter = this.options.processAdapter;
      if (!adapter || !pathInside(adapter.storageDirectory(runtime), row.reference)) { this.update(row, 'missing'); continue; }
      const bytes = await runtime.storage('session').readFile(row.reference, { maxBytes: 64 * 1024 }).catch(() => undefined);
      this.options.assertCurrent();
      if (!bytes) { this.update(row, 'missing'); continue; }
      let info: ProcessRecord | undefined;
      try { info = this.describeJob(runtime, row.reference, bytes); } catch { this.update(row, 'missing'); continue; }
      if (!info || info.id !== row.id || info.startIdentity !== row.startIdentity || info.kind !== 'detached') { this.update(row, 'missing'); continue; }
      const cwd = row.cwd ?? info.cwd;
      const job = await Promise.resolve().then(() => adapter.inspectDetached(runtime, row.id)).catch(() => undefined);
      this.options.assertCurrent();
      if (!job) continue;
      if (job.status !== 'running') {
        const state = job.status === 'unknown' ? 'missing' : 'exited';
        this.update(row, state, { ...resourceView(row), state, command: boundedText(info.command, 16384), startedAt: info.startedAt,
          ...(cwd === undefined ? {} : { cwd }),
          ...(info.exitCode === undefined ? {} : { exitCode: info.exitCode }) });
        continue;
      }
      const windowsHost = process.platform === 'win32' && runtime.kind === 'host';
      // Windows process inspection cannot see the process IDs of a POSIX layer such as Git Bash, so a Windows host takes
      // the adapter's own identity check when the adapter reports one.
      const verified = windowsHost && job.verified !== undefined ? job.verified
        : await verifyCommand(runtime, job.pid, windowsHost, [...info.commandIdentity, row.startIdentity]);
      this.options.assertCurrent();
      if (verified === undefined) continue;
      this.update(row, verified ? 'running' : 'reconciling', {
        id: row.id, session: row.session, root, kind: 'detached', state: verified ? 'running' : 'interrupted',
        ...(cwd === undefined ? {} : { cwd }),
        command: boundedText(info.command, 16384), startedAt: info.startedAt, controllable: verified, outputOffset: 0,
      });
    }
  }

  async stop(root: string, id: string, signal: 'SIGTERM' | 'SIGKILL' = 'SIGTERM'): Promise<void> {
    this.options.assertCurrent();
    const row = this.options.store.resource(id);
    if (!row || row.root !== root) throw new Error('Process not found in this root session.');
    const live = this.live.get(id);
    if (live) { await live.process.terminate(signal); await live.process.read(0, { maxBytes: 0 }); return; }
    if (row.state === 'exited') return;
    await this.refresh(root);
    this.options.assertCurrent();
    if (this.options.store.resource(id)?.state === 'exited') return;
    const runtime = this.runtime(row.session, root) ?? this.runtime(root, root);
    if (!runtime || !this.views.get(id)?.controllable || row.kind !== 'detached') throw new Error('Process identity is missing or unverified.');
    const adapter = this.options.processAdapter;
    if (!adapter) throw processFault('unavailable', 'Detached process control is unavailable.');
    await adapter.stopDetached(runtime, id, signal);
    await this.refresh(root);
  }

  /** Settles a root's live handles and operations; `keepTerminals` leaves PTYs running for the root's next runtime. */
  async settle(root: string, fenced = false, sessions?: ReadonlySet<string>, keepTerminals = false): Promise<void> {
    const owns = (scope: Scope) => scope.root === root && (!sessions || sessions.has(scope.session));
    const settles = (item: LiveProcess) => owns(item.view) && !item.disposed && !item.disposal && !(keepTerminals && item.view.kind === 'pty');
    for (const lifetime of this.lifetimes) if (owns(lifetime.scope)) lifetime.draining = true;
    const failures: unknown[] = [];
    // An operation the drain itself refused left nothing behind, for example a read of a detached job's output that was in flight.
    const join = async (operations: Promise<unknown>[]) => {
      const results = await Promise.allSettled(operations);
      for (const result of results) if (result.status === 'rejected' && !(result.reason instanceof RuntimeClosedError)) failures.push(result.reason);
    };
    for (;;) {
      // Terminate first: a pending foreground read may need process exit to unblock.
      const handles = [...this.live.values()].filter(settles);
      await join(handles.map(async item => {
        if (!item.settled) await item.raw.terminate('SIGTERM');
      }));
      const pending = [...this.operations].filter(([, { scope }]) => owns(scope));
      // A passive operation only observes state, so its own failure leaves nothing to settle; the stop still waits for it to end.
      await join(pending.map(([operation, { passive }]) => passive ? operation.catch(() => {}) : operation));
      await join(handles.map(async item => {
        if (item.disposal) await item.disposal.catch(() => {});
        if (item.disposed) return;
        const snapshot = await item.raw.read(0, { maxBytes: 0 });
        if (snapshot.running) throw new Error('A live process did not settle.');
        item.settled = true;
        if (!fenced) {
          item.view = { ...item.view, state: 'exited', controllable: false, outputOffset: snapshot.nextOffset, ...(snapshot.exitCode === undefined ? {} : { exitCode: snapshot.exitCode }) };
          const row = this.options.store.resource(item.view.id);
          if (row) this.update(row, 'exited', item.view);
        }
        await item.raw.dispose(); item.disposed = true;
        this.live.delete(item.view.id); this.views.delete(item.view.id);
      }));
      if (failures.length) throw new AggregateError(failures, 'Owned processes did not settle.');
      if (![...this.operations.values()].some(({ scope }) => owns(scope)) && ![...this.live.values()].some(settles)) break;
    }
  }

  private start<T extends AgentRuntimeProcess>(lifetime: Lifetime, kind: ProcessView['kind'], command: string, cwdOverride: string | undefined, create: () => Promise<T>, requestedId?: string, transport = false): Promise<T> {
    const scope = lifetime.scope;
    return this.track((async () => {
      this.assertLifetime(lifetime, true);
      const id = requestedId ?? randomUUID();
      const previous = this.options.store.resource(id);
      if (this.live.has(id) || this.starting.has(id) || previous && (previous.session !== scope.session || previous.root !== scope.root || previous.kind !== kind)) throw new Error('Process identity is already registered.');
      const runtimeCwd = lifetime.runtime.cwd;
      const cwd = cwdOverride === undefined ? runtimeCwd : (/^(?:[a-z]:|\\\\)/iu.test(runtimeCwd) ? win32 : posix).resolve(runtimeCwd, cwdOverride);
      const row: ControlResource = previous ?? { id, ...scope, kind, state: 'running', updatedAt: this.now() };
      const intent: ProcessView = { id, ...scope, kind, cwd, state: 'running', command: boundedText(command, 16384), startedAt: this.now(), controllable: false, outputOffset: 0 };
      this.starting.add(id);
      let process: T;
      try {
        this.update(row, 'running', intent);
        try { process = await create(); } catch (error) { this.update(row, 'missing'); throw error; }
      } finally { this.starting.delete(id); }
      try { this.options.assertCurrent(); } catch (error) {
        await process.terminate('SIGTERM'); await process.dispose(); throw error;
      }
      const view: ProcessView = { ...intent, startedAt: this.now(), controllable: true };
      const live: LiveProcess = { raw: process, process, view, transport, settled: false, disposed: false };
      const wrapped = new Proxy(process, { get: (target, key) => {
        const closed = () => live.disposed || live.disposal !== undefined;
        const current = () => { this.options.assertCurrent(); if (closed()) throw new Error('Process handle is disposed.'); };
        const disposedSnapshot = () => ({ output: new Uint8Array(), nextOffset: live.view.outputOffset, running: false,
          ...(live.view.exitCode === undefined ? {} : { exitCode: live.view.exitCode }), ...(live.signal ? { signal: live.signal } : {}) });
        if (key === 'read' || transport && (key === 'readStdout' || key === 'readStderr')) return (...args: Parameters<AgentRuntimeProcess['read']>) => {
          if (closed()) return Promise.resolve(disposedSnapshot());
          return this.track((async () => {
          current(); const read = Reflect.get(target, key, target) as AgentRuntimeProcess['read'];
          // A read that overlaps disposal may fail or describe a handle the runtime is tearing down.
          const snapshot = await read.apply(target, args).catch((error: unknown) => { if (closed()) return undefined; throw error; });
          this.options.assertCurrent();
          if (!snapshot || closed()) return disposedSnapshot();
          this.record(live, row, snapshot, key === 'read');
          return { ...snapshot, running: !live.settled, ...(live.view.exitCode === undefined ? {} : { exitCode: live.view.exitCode }), ...(!snapshot.running && live.signal ? { signal: live.signal } : {}) };
          })(), scope, transport);
        };
        if (key === 'terminate') return (signal: AgentRuntimeTerminationSignal = 'SIGTERM') => {
          if (live.disposed) return Promise.resolve();
          // Disposal already ends the process; signalling a handle mid-disposal would race its teardown.
          if (live.disposal) return live.disposal;
          current();
          live.signal = signal;
          return this.track(target.terminate(signal).catch(error => { delete live.signal; throw error; }), scope);
        };
        if (key === 'dispose') return () => {
          if (live.disposed) return Promise.resolve();
          if (!live.disposal) {
            current();
            live.disposal = this.track(this.release(live, row), scope).catch((error: unknown) => { delete live.disposal; throw error; });
          }
          return live.disposal;
        };
        const value: unknown = Reflect.get(target, key, target);
        if (typeof value !== 'function') return value;
        return (...args: unknown[]) => {
          if (closed() && key === 'closeInput') return Promise.resolve();
          current();
          // A PTY outlives its starting runtime across reload; its callers check their own current lifetime.
          if ((key === 'write' || key === 'resize') && kind !== 'pty') this.assertLifetime(lifetime);
          return this.track(Promise.resolve(Reflect.apply(value, target, args)).then(result => { this.options.assertCurrent(); return result; }), scope);
        };
      } });
      live.process = wrapped; this.live.set(id, live); this.update(row, 'running', view); return wrapped;
    })(), scope);
  }

  /** Takes the final snapshot before disposing: runtimes may reject reads from a disposed handle or discard its exit state. */
  private async release(live: LiveProcess, row: ControlResource): Promise<void> {
    const snapshot = live.settled ? undefined : await live.raw.read(live.view.outputOffset, { maxBytes: 0 }).catch(() => undefined);
    await live.raw.dispose(); live.disposed = true;
    this.options.assertCurrent();
    if (this.live.get(row.id) !== live) return;
    // Disposal ends a running process, so a handle never seen exiting is recorded as exited without a status.
    if (!live.settled) this.record(live, row, snapshot && !snapshot.running ? snapshot : { running: false, nextOffset: live.view.outputOffset }, false);
    this.live.delete(row.id); this.views.delete(row.id);
  }

  private describeJob(runtime: AgentRuntime, path: string, bytes: Uint8Array): ProcessRecord | undefined {
    const adapter = this.options.processAdapter;
    if (!adapter || !pathInside(adapter.storageDirectory(runtime), path)) return undefined;
    const info = adapter.describeJob(runtime, path, bytes);
    if (info && !pathInside(adapter.storageDirectory(runtime), info.outputPath)) throw new Error('Process output is outside its root storage.');
    return info;
  }

  private observeJob(path: string, bytes: Uint8Array, runtime: AgentRuntime, scope: Scope): void {
    const absolute = resolve(runtime.storage('session').root, path);
    const directory = this.options.processAdapter?.storageDirectory(runtime);
    if (!directory || !pathInside(directory, absolute)) return;
    const info = this.describeJob(runtime, absolute, bytes);
    if (!info) return;
    const previous = this.options.store.resource(info.id);
    const cwd = previous?.cwd ?? info.cwd ?? (previous ? undefined : runtime.cwd);
    const row: ControlResource = previous ?? { id: info.id, ...scope, kind: info.kind, state: 'running', reference: absolute,
      ...(info.startIdentity ? { startIdentity: info.startIdentity } : {}), updatedAt: this.now() };
    if (previous && (previous.root !== scope.root || previous.reference !== absolute || previous.startIdentity !== info.startIdentity)) throw new Error('Background job identity changed.');
    this.update(row, info.status === 'running' ? 'running' : info.status === 'unknown' ? 'missing' : 'exited', {
      id: info.id, session: row.session, root: row.root, kind: row.kind as ProcessView['kind'], state: info.status === 'running' ? 'running' : info.status === 'unknown' ? 'missing' : 'exited',
      ...(cwd === undefined ? {} : { cwd }),
      command: boundedText(info.command, 16384), startedAt: info.startedAt, controllable: this.live.has(info.id), outputOffset: 0,
      ...(info.exitCode === undefined ? {} : { exitCode: info.exitCode }),
    }, info.notice === 'pending');
  }
  private record(live: LiveProcess, row: ControlResource, snapshot: { running: boolean; nextOffset: number; exitCode?: number }, advance: boolean): void {
    if (this.live.get(row.id) !== live) return;
    live.settled ||= !snapshot.running;
    live.view = { ...live.view, state: live.settled ? 'exited' : 'running', controllable: !live.settled, outputOffset: advance ? Math.max(live.view.outputOffset, snapshot.nextOffset) : live.view.outputOffset, ...(snapshot.exitCode === undefined ? {} : { exitCode: snapshot.exitCode }) };
    if (this.options.store.resource(row.id)) this.update(row, live.view.state, live.view);
  }

  /** Records an exit nobody has read yet, e.g. a PTY kept across reload; a failed probe leaves the handle as it was. */
  private async observe(live: LiveProcess): Promise<void> {
    if (live.settled || live.disposed || live.disposal) return;
    const snapshot = await this.track(live.raw.read(live.view.outputOffset, { maxBytes: 0 }), live.view, true).catch(() => undefined);
    this.options.assertCurrent();
    const row = this.options.store.resource(live.view.id);
    if (!snapshot || !row || this.live.get(live.view.id) !== live || live.disposed || live.disposal) return;
    this.record(live, row, snapshot, false);
  }

  /** `notice` replaces the row's pending-notice flag; leaving it undefined keeps the stored flag. */
  private update(row: ControlResource, state: ControlResource['state'], view?: ProcessView, notice?: boolean): void {
    this.options.assertCurrent();
    const old = this.options.store.resource(row.id);
    const previous = this.views.get(row.id) ?? resourceView(old ?? row);
    const known = view ?? previous;
    const next: ProcessView = { ...known, state: state === 'reconciling' ? 'interrupted' : state, controllable: state === 'running' && known.controllable };
    const resource: ControlResource = { ...(old ?? row), state,
      ...(view ? { command: next.command, startedAt: next.startedAt } : {}),
      ...(next.cwd === undefined ? {} : { cwd: next.cwd }),
      ...(next.exitCode === undefined ? {} : { exitCode: next.exitCode }) };
    if (state !== 'exited') delete resource.exitCode;
    if (notice === true) resource.notice = 'pending';
    else if (notice === false) delete resource.notice;
    const resourceChanged = !old || !isDeepStrictEqual(old, resource);
    const viewChanged = !isDeepStrictEqual(previous, next);
    if (!resourceChanged && !viewChanged) return;
    const revision = resourceChanged ? this.options.store.putResource(resource).revisions[row.session]!
      : this.options.store.advanceTransientRevision(row.session);
    this.views.set(row.id, next);
    this.options.changed(row.session, next, revision);
  }
  private track<T>(operation: Promise<T>, scope: Scope, passive = this.passiveScope.getStore() === true): Promise<T> {
    this.operations.set(operation, { scope, passive }); void operation.then(() => this.operations.delete(operation), () => this.operations.delete(operation)); return operation;
  }
}

function resourceView(row: ControlResource): ProcessView {
  return { id: row.id, session: row.session, root: row.root, kind: row.kind,
    state: row.state === 'reconciling' ? 'interrupted' : row.state, command: row.command ?? '', startedAt: row.startedAt ?? row.updatedAt,
    ...(row.cwd === undefined ? {} : { cwd: row.cwd }),
    controllable: false, outputOffset: 0, ...(row.exitCode === undefined ? {} : { exitCode: row.exitCode }) };
}

function processFault(code: string, message: string): Error & { code: string } { return Object.assign(new Error(message), { code }); }

function splitShellOutput(value: string): { complete: string; pending: string } {
  const start = Math.max(0, value.length - 256); const tail = value.slice(start);
  const osc = tail.lastIndexOf('\x1b]');
  if (osc >= 0 && !/[\x07\x9c]|\x1b\\/u.test(tail.slice(osc + 2))) return { complete: value.slice(0, start + osc), pending: tail.slice(osc) };
  const incomplete = /(?:\x1b(?:\[[0-?]*[ -/]*|[()][ -/]*)?|\x9b[0-?]*[ -/]*)$/u.exec(tail);
  return incomplete ? { complete: value.slice(0, start + incomplete.index), pending: incomplete[0] } : { complete: value, pending: '' };
}

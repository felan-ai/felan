import type { AgentRuntime } from '@felan-ai/agent-core';
import { parseWorkspaceParams, parseWorkspaceResult, ProtocolValidationError, WorkspaceMethods, type WorkspaceAccess,
  type WorkspaceEvent, type WorkspaceMethod, type WorkspaceParams, type WorkspaceResult } from '@felan-ai/session-protocol';
import { WorkspaceBrowserViews, type WorkspaceEventSink } from './browser.js';
import { workspaceError, WorkspaceError } from './errors.js';
import { filesHandlers } from './files.js';
import { gitHandlers } from './git.js';
import type { WorkspaceContext, WorkspaceDispatch, WorkspaceHandler, WorkspaceModel } from './handlers.js';
import { hasCode, openFolder, runtimePath, WorkspaceFolderMissing, type WorkspaceFolder, type WorkspaceTarget } from './paths.js';
import { WorkspaceProcessScope } from './process-scope.js';
import { WorkspaceTerminals, type BindTerminalSession } from './terminal.js';
import { WorkspaceWatcher } from './watcher.js';

const folderCacheMs = 5_000;
type FolderResolution = { runtime: AgentRuntime; cwd: string; folder: string; expiresAt: number; resolved: Promise<WorkspaceFolder | undefined> };

interface WorkspaceServiceOptions {
  lookup(session: string): Promise<WorkspaceTarget | undefined>;
  retainSession?(session: string): () => void;
  onWatchActivity?(session: string, runtime: AgentRuntime): void;
  onTerminalActivity?(session: string, runtime: AgentRuntime): Promise<boolean>;
  ask?: WorkspaceModel;
  bindTerminalSession?: BindTerminalSession;
}
export interface WorkspaceSubscription {
  call<M extends WorkspaceMethod>(method: M, params: WorkspaceParams<M>, access: WorkspaceAccess): Promise<WorkspaceResult<M>>;
  close(): void | Promise<void>;
}

function withFolder<M extends WorkspaceMethod>(handler: (folder: WorkspaceFolder | undefined, params: WorkspaceParams<M>, context: WorkspaceContext) =>
  WorkspaceResult<M> | Promise<WorkspaceResult<M>>): WorkspaceHandler<M> {
  return async (context, params) => handler(await context.folder(), params, context);
}

const dispatch: WorkspaceDispatch<Exclude<WorkspaceMethod, `terminal.${string}` | `browser.${string}`>> = {
  'files.list': withFolder<'files.list'>(filesHandlers['files.list']),
  'files.read': withFolder<'files.read'>(filesHandlers['files.read']),
  'files.find': withFolder<'files.find'>(filesHandlers['files.find']),
  'files.resolve': withFolder<'files.resolve'>(filesHandlers['files.resolve']),
  'git.repositories': withFolder<'git.repositories'>(gitHandlers['git.repositories']),
  'git.status': async (context, params) => {
    const result = await gitHandlers['git.status'](await context.folder(), params);
    return context.modelAvailable && result.available && result.repository ? { ...result, writesMessages: true } : result;
  },
  'git.diff': withFolder<'git.diff'>(gitHandlers['git.diff']),
  'git.log': withFolder<'git.log'>(gitHandlers['git.log']),
  'git.branches': withFolder<'git.branches'>(gitHandlers['git.branches']),
  'git.commitFiles': withFolder<'git.commitFiles'>(gitHandlers['git.commitFiles']),
  'git.commitDiff': withFolder<'git.commitDiff'>(gitHandlers['git.commitDiff']),
  'git.pullRequestUrl': withFolder<'git.pullRequestUrl'>(gitHandlers['git.pullRequestUrl']),
  'git.commitMessage': withFolder<'git.commitMessage'>(gitHandlers['git.commitMessage']),
  'git.action': async (context, params) => {
    try { return await gitHandlers['git.action'](await context.folder(), params, context); }
    finally { context.refresh(); }
  },
  'watch.start': context => context.watch(true),
  'watch.stop': context => context.watch(false),
};

export class WorkspaceService {
  private readonly directCaller = {};
  private readonly sinks = new Map<string, Map<object, { listener: WorkspaceEventSink; close(reason?: 'session_closed'): Promise<void> | undefined }>>();
  private readonly browser = new WorkspaceBrowserViews();
  private readonly watcher: WorkspaceWatcher;
  private readonly terminals: WorkspaceTerminals;
  private readonly dispatch: WorkspaceDispatch;
  private readonly ask: WorkspaceModel;
  private readonly folders = new Map<string, FolderResolution>();
  private readonly activeProcesses = new Map<string, { runtime: AgentRuntime; processes: WorkspaceProcessScope }>();
  private readonly releasedRuntimes = new WeakSet<AgentRuntime>();
  private closing: Promise<void> | undefined;

  constructor(private readonly options: WorkspaceServiceOptions) {
    this.terminals = new WorkspaceTerminals(options.bindTerminalSession, (session, runtime) => {
      void options.onTerminalActivity?.(session, runtime).then(changed => {
        if (changed && !this.closing) this.emit(session, { type: 'event', event: 'watch.changed', data: {} });
      }).catch(() => {});
    });
    this.dispatch = { ...dispatch, ...this.terminals.handlers, ...this.browser.handlers };
    this.watcher = new WorkspaceWatcher(session => this.options.lookup(session),
      session => this.emit(session, { type: 'event', event: 'watch.changed', data: {} }), options.onWatchActivity);
    this.ask = options.ask ?? (async () => { throw workspaceError('unavailable', 'The host model service is unavailable.'); });
  }

  call<M extends WorkspaceMethod>(session: string, method: M, params: WorkspaceParams<M>, access: WorkspaceAccess): Promise<WorkspaceResult<M>> {
    return this.invoke(session, method, params, access, this.directCaller);
  }

  subscribe(session: string, listener: WorkspaceEventSink): WorkspaceSubscription {
    this.assertOpen();
    const release = this.options.retainSession?.(session);
    const owner = {};
    const listeners = this.sinks.get(session) ?? new Map();
    this.sinks.set(session, listeners);
    let closedMessage = 'The workspace subscription is closed.';
    const close = (reason?: 'session_closed') => {
      if (!listeners.delete(owner)) return;
      if (reason === 'session_closed') closedMessage = 'The session is closed.';
      if (!listeners.size) this.sinks.delete(session);
      try {
        this.browser.detach(owner);
        return this.watcher.stop(session, owner);
      } finally { release?.(); }
    };
    listeners.set(owner, { listener, close });
    return {
      call: async (method, params, access) => {
        if (!listeners.has(owner)) throw workspaceError('unavailable', closedMessage);
        return this.invoke(session, method, params, access, owner);
      },
      close,
    };
  }

  refresh(session: string): void { this.watcher.refresh(session); }
  rebind(session: string, runtime?: AgentRuntime): void {
    if (this.closing) return;
    this.folders.delete(session);
    if (runtime) this.watcher.rebind(session, { runtime, folder: runtime.cwd });
    this.browser.rebind(session, runtime);
  }

  async releaseRuntime(session: string, runtime: AgentRuntime): Promise<void> {
    this.releasedRuntimes.add(runtime);
    await Promise.all([this.stopProcesses(session), this.watcher.suspend(session)]);
  }

  async sessionClosed(session: string): Promise<void> {
    const subscriptions = [...(this.sinks.get(session)?.values() ?? [])];
    this.browser.close(session);
    await Promise.all([this.stopProcesses(session), this.watcher.stopSession(session), this.terminals.closeSession(session),
      ...subscriptions.map(subscription => subscription.close('session_closed'))]);
  }

  close(): Promise<void> {
    if (this.closing) return this.closing;
    this.browser.close();
    const sessions = new Set([...this.sinks.keys(), ...this.activeProcesses.keys()]);
    this.closing = Promise.all([
      ...[...sessions].flatMap(session => [this.stopProcesses(session),
        ...[...(this.sinks.get(session)?.values() ?? [])].map(subscription => subscription.close())]),
      this.watcher.close(), this.terminals.close(),
    ]).then(() => {});
    return this.closing;
  }

  private async stopProcesses(session: string): Promise<void> {
    this.folders.delete(session);
    const active = this.activeProcesses.get(session);
    if (!active) return;
    await active.processes.stop();
    if (this.activeProcesses.get(session) === active) this.activeProcesses.delete(session);
  }

  private async resolveFolder(session: string, target: WorkspaceTarget): Promise<WorkspaceFolder | undefined> {
    const { runtime, folder } = target;
    target.processes?.signal.throwIfAborted();
    const cached = this.folders.get(session);
    if (cached?.runtime === runtime && cached.cwd === runtime.cwd && cached.folder === folder && cached.expiresAt > performance.now()) {
      const resolved = await cached.resolved;
      target.processes?.signal.throwIfAborted();
      return resolved?.invalidate ? { ...resolved, reused: true } : resolved;
    }
    const invalidate = () => { if (this.folders.get(session) === resolution) this.folders.delete(session); };
    const resolution: FolderResolution = { runtime, cwd: runtime.cwd, folder, expiresAt: Infinity, resolved: openFolder(target).then(resolved => {
      if (!resolved || /[\r\n]/.test(resolved.root) || runtimePath(resolved.root).relative(folder, resolved.root) !== '') {
        invalidate();
        return resolved;
      }
      resolution.expiresAt = performance.now() + folderCacheMs;
      return { ...resolved, invalidate };
    }, error => { invalidate(); throw error; }) };
    this.folders.set(session, resolution);
    return resolution.resolved;
  }

  private assertOpen(): void {
    if (this.closing) throw workspaceError('unavailable', 'The workspace service is closed.');
  }

  private emit(session: string, event: WorkspaceEvent): void {
    for (const { listener } of [...(this.sinks.get(session)?.values() ?? [])]) {
      try { void Promise.resolve(listener(event)).catch(() => undefined); } catch { /* A viewer does not own session lifetime. */ }
    }
  }

  private async invoke<M extends WorkspaceMethod>(session: string, method: M, params: WorkspaceParams<M>, access: WorkspaceAccess,
    owner: object): Promise<WorkspaceResult<M>> {
    this.assertOpen();
    if (!Object.hasOwn(WorkspaceMethods, method)) throw workspaceError('unsupported_operation', 'Unknown workspace method.');
    if (access !== 'control' && (access !== 'view' || WorkspaceMethods[method].access === 'control')) {
      throw workspaceError('forbidden', 'This workspace method requires control access.');
    }
    const input = parseWorkspaceParams(method, params);
    let target: Promise<WorkspaceTarget | undefined> | undefined;
    let folder: Promise<WorkspaceFolder | undefined> | undefined;
    const usesFolder = /^(?:files|git)\./.test(method);
    const readOnly = WorkspaceMethods[method].access === 'view';
    const lookup = () => target ??= this.options.lookup(session).then(resolved => {
      this.assertOpen();
      if (!resolved) return;
      if (this.releasedRuntimes.has(resolved.runtime)) throw workspaceError('unavailable', 'The session workspace is closing.');
      if (!usesFolder) return resolved;
      const active = this.activeProcesses.get(session);
      if (active && active.runtime === resolved.runtime) return { ...resolved, processes: active.processes };
      const processes = new WorkspaceProcessScope();
      this.activeProcesses.set(session, { runtime: resolved.runtime, processes });
      return { ...resolved, processes };
    });
    let result: WorkspaceResult<M>;
    try {
      const open = () => folder ??= lookup().then(resolved => {
        if (resolved) return readOnly ? this.resolveFolder(session, resolved) : openFolder(resolved);
      });
      const dispatchRequest = () => this.dispatch[method]({ session, caller: owner, lookup, folder: open,
        browserSink: this.sinks.get(session)?.get(owner)?.listener,
        emit: event => this.emit(session, event), refresh: () => this.refresh(session), ask: this.ask, modelAvailable: this.options.ask !== undefined,
        watch: async enabled => {
          if (enabled) await this.watcher.start(session, owner);
          else await this.watcher.stop(session, owner);
          return null;
        },
      }, input);
      const call = async () => {
        try { return await dispatchRequest(); }
        catch (error) {
          const cached = await folder?.catch(() => undefined);
          if (!cached?.reused) throw error;
          if (!(error instanceof WorkspaceFolderMissing)) {
            if (cached.runtime.kind !== 'host' || !cached.runtime.files ||
              !(error instanceof WorkspaceError && error.code === 'unavailable' || hasCode(error, 'ENOENT', 'ENOTDIR'))) throw error;
            const current = await lookup();
            if (!current || await openFolder(current)) throw error;
          }
          cached.invalidate?.();
          folder = Promise.resolve(undefined);
          return dispatchRequest();
        }
      };
      const runtime = readOnly && usesFolder ? (await lookup())?.runtime : undefined;
      result = await (runtime?.passive ? runtime.passive(call) : call());
    } catch (error) {
      if (error instanceof WorkspaceError || error instanceof ProtocolValidationError) throw error;
      throw workspaceError('unavailable', 'The workspace operation could not finish.');
    }
    try { return parseWorkspaceResult(method, result); }
    catch { throw workspaceError('unavailable', 'The workspace result is invalid or exceeds its limit.'); }
  }
}

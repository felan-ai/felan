import { AsyncLocalStorage } from 'node:async_hooks';
import { closeSync, constants, existsSync, fstatSync, openSync, writeFileSync } from 'node:fs';
import { stat } from 'node:fs/promises';
import { dirname } from 'node:path';
import { randomUUID } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';
import { announceRunHold, type AgentRuntime, type AgentSession, type SessionEntry } from '@felan-ai/agent-core';
import { AbsolutePathSchema, parseInteraction, parseSchema, type ClientKind, type Interaction, type InteractionAnswer, type KnownSessionChange, type OperationParams, type Origin, type Policy, type PublishedGit, type SessionSnapshot } from '@felan-ai/session-protocol';
import { RegistryExecutions, ExecutionHost } from './executions.js';
import { executionSummaryCache } from './execution-summary-cache.js';
import { syncDescriptor } from './durability.js';
import type { ExecutionMetadata } from './control-state.js';
import type { ProcessAdapter } from './process-adapter.js';
import type { SessionRuntime } from './session-runtime.js';
import type { ControlCommit, DaemonControlStore, DeepReadonly } from './control-store.js';
import { interactionForProtocol } from './interaction-protocol.js';
import { ControlStoreError, SessionProfileSchema, type ControlSession, type ControlSessionMetadata, type SessionProfile } from './control-state.js';
import { assertOwnedFile, DaemonSecurityError } from './native-ownership.js';
import { LegacySessionIndex, readTranscriptPreview, transcriptHasConversation, transcriptPreview, type LegacySession, type LegacySummary } from './legacy-sessions.js';
import type { DaemonOwnership } from './ownership.js';
import type { SessionLifecycle, DaemonSessionServices, SessionOpenRequest, SessionResources, SessionBinding, SessionTargetIdentity, SessionExecutionPolicy } from './session-lifecycle-contracts.js';
import { profilePolicy, SessionProjection, type ProjectionOutput } from './projection.js';
import { RegistryProcesses } from './processes.js';
import { isConversationEntry, prepareTranscriptDeletion } from './session-files.js';
import { canonicalProspectivePath, pathInside } from './target.js';
import { sessionTip } from './session-cursor.js';
import type { createUiVocabulary } from './ui-vocabulary.js';
import { shutdownStep } from './shutdown-error.js';
import { HostWorkers } from './host-workers.js';
import { assertStagedWorker } from './worker.js';
import { syncOwnedDirectory, withSessionDirectory } from './persistence.js';
import { installStepHold, RUN_CONTINUED_MESSAGE_TYPE, RUN_CONTINUED_TEXT, type ContinueRecord, type ParkedStep } from './run-hold.js';
import { canonicalPath } from './profile-storage.js';
import { describeFolder } from './worktrees.js';
import { diagnosticMessage } from './admission.js';
import type { RootPreparation } from './commands.js';
import { SessionGit } from '../remote/session-git.js';
import { WorkspaceViewerCounts } from './workspace-viewers.js';

/** @internal */
export const PROJECTION_CLEANUP_LIMIT_MS = 30_000;

export interface RegistryOpenRequest extends Omit<SessionOpenRequest, 'resources' | 'ownership' | 'services' | 'policy' | 'execution' | 'extensionConfigOverrides'> {
  cwd: string;
  sessionDir?: string;
  policy?: SessionExecutionPolicy;
  systemPromptAppend?: string;
  clientRoot?: true;
  providerContext?: unknown;
  execution?: DeepReadonly<ExecutionMetadata>;
  extensionConfigOverrides?: DeepReadonly<NonNullable<SessionOpenRequest['extensionConfigOverrides']>>;
}
export interface RegistryService {
  readonly disposeWhenIdle?: boolean;
  busy(): boolean;
  settle(mode?: 'drain' | 'force'): Promise<void>;
  dispose(): Promise<void>;
}
export interface RegistryOptions {
  owner: DaemonOwnership;
  store: DaemonControlStore;
  lifecycle: SessionLifecycle;
  services(context: { request: RegistryOpenRequest; getExecutionPolicy(): SessionExecutionPolicy }): Omit<DaemonSessionServices, 'currentRun'>;
  now?: () => number;
  idleMs?: number;
  workspaceViewers?: WorkspaceViewerCounts;
  processAdapter?: ProcessAdapter;
  acquireRun?: SessionRuntime['acquireRun'];
  onShutdown?(): void;
  commandAvailable?(session: string, name: string): boolean;
  onViewCancellationDiagnostic?(event: { session: string; elementId: string; reason: 'failed' | 'timeout' | 'limit' }): void;
  onDiagnostic?(event: { scope: 'projection' | 'registry'; session?: string; error: unknown }): void;
}
export interface RegistryMutationContext {
  readonly session: AgentSession;
  assertCurrent(): void;
}
const nonRunMutations = new Set(['set_model', 'set_thinking', 'session.rename', 'session.entry.label', 'session.branch.select', 'session.export', 'command.invoke', 'shell.execute', 'processes.write', 'processes.stop', 'steer', 'follow_up', 'queue.update', 'queue.clear', 'executions.steer', 'executions.cancel', 'ui.action']);
type MoveAuthor = 'user' | 'agent';
type PrepareMoveRoot = (cwd: string) => Promise<RootPreparation>;
type MoveState = 'pending' | 'moved';
type MoveTarget = { cwd: string; by: MoveAuthor; extensionPaths: readonly string[]; validate?: () => void };
type Relocation = { fromCwd: string; fromRuntime: AgentRuntime; pendingCwd?: string; held: boolean; cwdPublished?: boolean };
type RunTrigger = Parameters<AgentSession['sendCustomMessage']>[0];
const restartTrigger: RunTrigger = { customType: RUN_CONTINUED_MESSAGE_TYPE, content: RUN_CONTINUED_TEXT, display: false };
interface Entry {
  binding: SessionBinding;
  projection: SessionProjection;
  attachments: Map<string, { principal: string; kind: ClientKind }>;
  services: Set<RegistryService>;
  prepareUiAction?: ReturnType<typeof createUiVocabulary>['prepareAction'];
  dispatches: Set<string>;
  writers: Set<Promise<void>>;
  host?: ExecutionHost;
  lastDetached: number;
  disposing?: Promise<void>;
  runtimeDisposed?: boolean;
  cancelling?: Promise<void>;
  projectionFailed?: boolean;
  projectionCancellation?: Promise<void>;
  runAbort?: AbortController;
  runPending?: boolean;
  cancellingViews?: Promise<void>;
  viewActions?: Set<AbortController>;
  viewCancellation?: { attempted: Set<string>; rounds: number };
  command?: { runId: string; views: Set<string> };
  parked?: ParkedStep;
  held?: ContinueRecord;
  move?: MoveTarget;
}
class RegistryOpeningCancelled extends Error {}
export class SessionMoveReopenError extends Error {}
interface StepHold { held: boolean; readonly ended: AbortController; changed(): void }

export class SessionRegistry {
  readonly processes: RegistryProcesses;
  readonly recovery: ReturnType<DaemonControlStore['recover']>['value'] | undefined;
  readonly sessionGit = new SessionGit();
  private readonly entries = new Map<string, Entry>();
  private readonly workspaceDisposal = new Set<(session: string, runtime: AgentRuntime) => Promise<void>>();
  private readonly executionManagers = new Map<string, RegistryExecutions>();
  private readonly runtimeOpening = new AsyncLocalStorage<{ workerSession?: string; scope?: { session: string; root: string } }>();
  private readonly hostWorkers: HostWorkers;
  private readonly bindingActivation = new AsyncLocalStorage<{ binding: SessionBinding; active: boolean }>();
  private readonly opening = new Map<string, Promise<SessionBinding>>();
  private readonly pathClaims = new Set<string>();
  private readonly copyClaims = new Set<string>();
  private readonly reservations = new Map<string, { token: symbol; id: string }>();
  private readonly lifecycleWriters = new Set<Promise<unknown>>();
  private readonly lateWriters = new Map<string, Promise<void>>();
  private readonly reloadAttachments = new Map<string, Entry['attachments']>();
  private readonly relocations = new Map<string, Relocation>();
  private readonly deliveredGit = new Map<string, { cwd: string; git: PublishedGit }>();
  private readonly invalidationListeners = new Set<(revisions: Readonly<Record<string, number>>) => void>();
  private readonly observers = new Map<(event: ProjectionOutput) => void, ((session: string) => void) | undefined>();
  private readonly listeners = new Map<string, Set<(event: ProjectionOutput) => void>>();
  private readonly interactionListeners = new Set<(interaction: Interaction) => void>();
  private readonly retainedServices = new Map<string, Set<RegistryService>>();
  private readonly shutdownInterruptions = new Map<string, string>();
  private readonly workspaceViewers: WorkspaceViewerCounts;
  private readonly closing = new Set<string>();
  private readonly closes = new Map<string, Promise<void>>();
  private readonly now: () => number;
  private readonly startedAt: number;
  private readonly legacy: LegacySessionIndex;
  private legacyListing: { expires: number; value: Promise<LegacySession[]> } | undefined;
  private readonly previews = new Map<string, string>();
  private stopping = false;
  private draining = false;
  private failure?: unknown;
  private failureSettlement: Promise<void> | undefined;
  private readonly cancellationFailures = new Set<unknown>();
  private readonly lossUnsubscribe: () => void;
  private commandDispatcher: ((session: string, name: string) => boolean) | undefined;
  private stepHold: StepHold | undefined;
  private readonly continuing = new Set<string>();
  private readonly heldWaiters = new Set<() => void>();
  private restored = false;

  constructor(readonly options: RegistryOptions) {
    options.owner.assertCurrent();
    if (options.store.owner !== options.owner) throw new Error('Registry and store require the same held ownership.');
    this.now = options.now ?? Date.now;
    this.startedAt = this.now();
    this.workspaceViewers = options.workspaceViewers ?? new WorkspaceViewerCounts();
    this.legacy = new LegacySessionIndex(options.owner);
    if (options.store.needsRecovery) {
      const held = options.store.heldRuns();
      this.recovery = options.store.recover(held).value;
      // Records are consumed at startup, so a crash during a continued run interrupts it instead of continuing it twice.
      options.store.clearHeldRuns();
      for (const record of this.recovery.continueRuns) this.continuing.add(record.session);
    }
    this.processes = new RegistryProcesses({ ...(options.processAdapter ? { processAdapter: options.processAdapter } : {}), store: options.store, now: this.now, assertCurrent: () => options.owner.assertCurrent(),
      changed: (id, process, rev) => this.publish({ v: 1, session: id, rev, change: { type: 'process.updated', process } }) });
    this.sessionGit.observe(id => this.publishGit(id));
    this.hostWorkers = new HostWorkers({ owner: options.owner, processes: this.processes, lifecycle: () => this.options.lifecycle,
      assertNewWork: () => this.assertHostWork(), fail: error => this.fence(error),
      claim: (id, path) => {
        if (this.options.store.findSessionMetadata(id) || this.hostWorkers.owns(id)) throw registryError('invalid_request', 'Worker transcript must have a fresh identity.');
        if (this.pathClaims.has(path) || this.reservations.has(path) || this.copyClaims.has(path) || this.list().some(row => row.piPath === path)) throw registryError('busy', 'Session transcript already has a writer.');
        this.pathClaims.add(path);
      },
      release: path => this.pathClaims.delete(path),
      openSession: request => this.runtimeOpening.run({ workerSession: request.worker!.sessionManager.getSessionId() }, () => this.options.lifecycle.openSession(request)),
    });
    this.lossUnsubscribe = options.owner.onLost(error => { this.fence(error); });
    // The cache watches deletions from the start, so a root deleted before its executions are listed leaves no result text behind.
    executionSummaryCache(this);
  }

  wrapOpeningRuntime(runtime: AgentRuntime, root: string): AgentRuntime {
    const opening = this.runtimeOpening.getStore();
    if (!opening) throw new Error('Runtime factories must run inside lifecycle.openSession.');
    const scope = { session: opening.workerSession ?? '', root };
    opening.scope = scope;
    return this.processes.wrap(runtime, scope, { changed: tasks => {
      this.taskGraphs.set(root, tasks.map(task => ({ ...task, blockedBy: [...task.blockedBy] })));
      for (const row of this.list()) if (row.root === root) {
        this.publish({ v: 1, session: row.id, rev: Math.max(1, this.options.store.sessionMetadata(row.id).revision), change: { type: 'tasks.updated' } });
      }
    } });
  }

  private readonly taskGraphs = new Map<string, readonly import('@felan-ai/agent-core').AgentRuntimeTask[]>();

  taskSnapshot(root: string): readonly import('@felan-ai/agent-core').AgentRuntimeTask[] | undefined {
    return this.taskGraphs.get(root);
  }

  assertAdmission(): void {
    this.options.owner.assertCurrent(); this.options.store.assertCurrent();
    if (this.failure) throw new Error('Registry is not admitting work.');
    if (this.stopping) throw new RegistryOpeningCancelled('Registry is not admitting work.');
  }

  assertDispatch(id: string): void {
    this.assertSessionAccess(id, false);
  }
  /** A binding's own services run while its open or reload still holds the session reservation. */
  assertServiceAccess(id: string): void {
    this.assertSessionAccess(id, this.opening.has(id));
  }

  private assertSessionAccess(id: string, activatingBinding: boolean): void {
    this.assertAdmission();
    const session = this.options.store.sessionMetadata(id);
    if (session.deletedAt !== undefined) throw registryError('not_found', 'Session was deleted.');
    if (this.entries.get(id)?.projectionFailed) throw registryError('unavailable', 'Session projection failed; it reopens once cleanup finishes, try again shortly.');
    if (this.reservations.has(session.piPath) && !activatingBinding) throw registryError('busy', 'Session has a lifecycle operation in progress.');
    if (session.state !== 'open' || this.entries.get(id)?.disposing || this.entries.get(id)?.cancelling || this.closing.has(id) || this.closing.has(session.root) || this.copyClaims.has(session.piPath)) throw new Error('Session is closing, cancelling or has a pinned copy in progress.');
  }

  assertNewWork(): void {
    this.assertAdmission();
    if (this.draining) throw registryError('busy', 'Daemon is draining.');
  }

  assertHostWork(): void {
    try { this.assertNewWork(); }
    catch (error) {
      if (error instanceof Error && (this.failure || this.stopping || this.draining)) error.name = 'AbortError';
      throw error;
    }
  }

  failExecution(error: unknown): void { this.fence(error); }
  get fenced(): boolean { return this.failure !== undefined; }

  beginDrain(): void {
    if (this.draining && this.stopping && !this.failure) { this.options.owner.assertCurrent(); this.options.store.assertCurrent(); return; }
    this.assertAdmission(); this.draining = true;
    this.hostWorkers.interrupt();
  }

  /** Refuses new work like a drain but leaves host workers running, so a hold can count activity before it commits. */
  holdAdmission(): void {
    this.assertAdmission(); this.draining = true;
  }

  /** Reopens admission after an abandoned drain; a registry that started shutting down cannot resume. */
  endDrain(): void {
    this.assertAdmission();
    this.releaseHeld();
    this.draining = false;
    // Children queued while admission was closed could not start, and a hold may end without any job finishing to start them.
    for (const entry of this.entries.values()) entry.host?.resumeQueued();
  }

  /**
   * Parks every active run at its next step end. Once every resident session is idle or parked and nothing else runs, writes
   * one continue record per parked run and resolves with their number. A run that parks later, while the daemon stays held,
   * gets its record when it parks. When `signal` aborts or a record cannot be written, the parked runs continue and no
   * record remains.
   */
  async holdRuns(signal: AbortSignal, outside: () => Promise<{ busy: boolean; questions: number }>): Promise<number> {
    this.assertAdmission();
    if (!this.draining || this.stepHold) throw new Error('Runs are held only once, after admission closed.');
    const hold: StepHold = { held: false, ended: new AbortController(), changed: () => {} };
    this.stepHold = hold;
    try {
      for (const entry of this.entries.values()) announceRunHold(entry.binding.runtime.session, hold.ended.signal);
      for (;;) {
        signal.throwIfAborted();
        const { busy, questions } = await outside();
        // A run waiting for a person or a process that outlasts every held run ends only with outside help.
        if (questions) throw new Error('A run waits for a person\'s answer, so it cannot reach the end of its step.');
        const work = await this.processes.interruptibleCount(); const live = await this.processes.liveCount();
        // The synchronous check comes last, so no run can start between it and the record write.
        const quiet = this.runsQuiet();
        if (live && quiet) throw new Error('A live process keeps running after every run reached the end of its step; a restart would interrupt it.');
        if (!busy && !work && quiet) break;
        // Parks and settled runs wake the wait; the interval only re-reads process and provider work.
        await new Promise<void>(resolve => {
          const done = () => { clearTimeout(timer); signal.removeEventListener('abort', done); hold.changed = () => {}; resolve(); };
          const timer = setTimeout(done, 100);
          hold.changed = done; signal.addEventListener('abort', done, { once: true });
        });
      }
      signal.throwIfAborted();
      const parked = [...this.entries].filter(([, entry]) => entry.parked);
      const records = parked.map(([id, entry]) => this.continueRecord(id, entry, entry.parked!));
      this.options.store.putHeldRuns(records);
      parked.forEach(([, entry], index) => { entry.held = records[index]!; });
      hold.held = true;
      return records.length;
    } catch (error) {
      if (this.stepHold === hold) this.releaseHeld();
      throw error;
    }
  }

  /** True while a hold waits for or holds runs; a subagent completion then reaches only an idle parent. */
  get holdingRuns(): boolean { return this.stepHold !== undefined; }

  isHeld(id: string): boolean { return this.relocations.get(id)?.held === true || this.entries.get(id)?.held !== undefined; }
  /** True while the session's root runtime is being replaced for a move to another folder. */
  isMoving(id: string): boolean { return this.relocations.has(id); }
  /** The eviction of a resident session that is in progress, which `restore` waits for before reopening it. */
  eviction(id: string): Promise<void> | undefined { return this.entries.get(id)?.disposing; }

  /** Ends a continued child run whose next step failed, as a restart interruption. */
  interruptContinued(id: string): void { this.interruptRun(id); }

  /** Ends a continued child run that reached its turn limit before another step, as the limit's abort ends an unheld run. */
  settleContinued(id: string): void {
    this.continuing.delete(id);
    this.require(id).projection.settleRun(this.options.store.sessionMetadata(id).run.id);
  }

  /** True when the session is resident with no run, so a completion can start one even while runs are held. */
  idleForCompletion(id: string): boolean {
    const entry = this.entries.get(id);
    return !!entry && !this.relocations.has(id) && !entry.parked && !entry.held && !entry.dispatches.size && !entry.writers.size && entry.binding.runtime.session.isIdle;
  }

  /**
   * Deletes every continue record before the parked runs take their next step, so a later crash cannot continue them twice.
   * The steps are released even when the delete fails; a stale record then fails its transcript check once the run goes on.
   */
  private releaseHeld(): void {
    if (!this.stepHold) return;
    this.stepHold.ended.abort();
    this.stepHold = undefined;
    const entries = [...this.entries].filter(([id]) => !this.relocations.has(id));
    try { this.options.store.deleteHeldRuns(entries.filter(([, entry]) => entry.held).map(([id]) => id)); }
    finally { for (const [, entry] of entries) { delete entry.held; entry.parked?.release('continue'); } }
  }

  /**
   * Waits for `work`, or less once `held()` is true: a run held after `held` was reported waits for the next daemon, so a stop
   * must not wait for it to end.
   */
  private async untilHeld(held: () => boolean, work: Promise<unknown> | undefined): Promise<void> {
    if (!work) return;
    if (!this.stepHold?.held) { await work; return; }
    let wake!: () => void;
    const reached = new Promise<void>(resolve => { wake = resolve; });
    const check = () => { if (held()) wake(); };
    this.heldWaiters.add(check); check();
    try { await Promise.race([work, reached]); } finally { this.heldWaiters.delete(check); }
  }

  private rootHeld(root: string): boolean {
    return this.relocations.get(root)?.held === true || [...this.entries.values()].some(entry => entry.held && entry.binding.rootSessionId === root);
  }

  /** Forgets one run's hold when the run is cancelled, closed or interrupted, so no later daemon continues it. */
  private dropHeld(id: string): void {
    const entry = this.entries.get(id);
    if (!entry?.held) return;
    this.options.store.deleteHeldRuns([id]);
    delete entry.held;
  }

  private parked(id: string, entry: Entry, step: ParkedStep): void {
    const hold = this.stepHold;
    if (this.entries.get(id) !== entry) { step.release('continue'); return; }
    if (!hold) {
      if (entry.move && !this.closing.has(id) && !this.stopping && !entry.cancelling) this.parkForMove(id, entry, step);
      else step.release('continue');
      return;
    }
    entry.parked = step;
    // A run an extension started after the hold was reported, such as for a background command's finish notice.
    if (hold.held) {
      try {
        const record = this.continueRecord(id, entry, step);
        this.options.store.putHeldRuns([record]);
        entry.held = record;
      } catch (error) {
        // Without a record the next daemon cannot continue the run, so it goes on here instead of waiting parked.
        this.diagnostic({ scope: 'registry', session: id, error });
        step.release('continue');
        return;
      }
      for (const check of this.heldWaiters) check();
    }
    hold.changed();
  }

  private continueRecord(id: string, entry: Entry, step: ParkedStep): ContinueRecord {
    const stored = this.options.store.sessionMetadata(id);
    const queue = entry.projection.heldInput();
    if (!stored.run.id || !queue || !step.leaf) throw new Error('The parked run cannot be recorded.');
    const turns = stored.execution ? this.executionHost(id).heldTurns(id) : undefined;
    return { version: 1, session: id, root: stored.root, ...(stored.parent ? { parent: stored.parent } : {}),
      run: { id: stored.run.id, ...(stored.run.origin ? { origin: stored.run.origin } : {}), ...(stored.run.turnId ? { turnId: stored.run.turnId } : {}) },
      leaf: step.leaf, queue, ...(turns === undefined ? {} : { turns }) };
  }

  /** Every resident session is idle or parked at a step end with nothing else in flight. */
  private runsQuiet(): boolean {
    if (this.opening.size || this.closes.size || this.lifecycleWriters.size || this.lateWriters.size) return false;
    for (const entry of this.entries.values()) {
      if (entry.cancelling || entry.disposing || entry.projectionFailed) return false;
      // The run's own dispatch stays open while it is parked; anything else, such as a queued input still being admitted, must finish.
      if (entry.parked) { if (entry.dispatches.size > 1 || !entry.projection.heldInput()) return false; continue; }
      if (!entry.binding.runtime.session.isIdle || entry.dispatches.size || entry.writers.size || [...entry.services].some(service => service.busy())) return false;
    }
    return true;
  }

  async waitForDrain(signal?: AbortSignal): Promise<void> {
    this.assertAdmission();
    if (!this.draining) throw new Error('Drain must be started before waiting.');
    for (;;) {
      signal?.throwIfAborted();
      await this.join([...this.entries.keys()].map(id => this.cancelViews(id)));
      await this.join([...this.opening.values(), ...this.closes.values(), ...this.lifecycleWriters], undefined, true);
      await this.hostWorkers.settle();
      for (const entry of this.entries.values()) {
        if (entry.held) continue;
        const root = entry.binding.rootSessionId;
        // A held child keeps its execution job open, so its root's executions settle only in the next daemon.
        if (!this.rootHeld(root)) await this.untilHeld(() => this.rootHeld(root), entry.host?.settle());
        await entry.cancelling;
        await entry.projectionCancellation;
        if (!entry.binding.runtime.session.isIdle) await this.untilHeld(() => entry.held !== undefined, entry.binding.runtime.session.waitForIdle());
        if (entry.held) continue;
        await this.join([...entry.writers]);
        for (const service of entry.services) await service.settle('drain');
      }
      this.assertAdmission();
      if (!await this.activeWork()) return;
      await delay(10, undefined, { signal });
    }
  }

  /** Units of work a drain waits for and a forced stop interrupts: busy resident sessions (including child executions) and live processes. Detached jobs survive a restart and are excluded. */
  async activeWork(): Promise<number> {
    const work = await this.activeWorkByKind();
    return work.sessions + work.processes;
  }

  /** The same units split into busy sessions and in-flight runtime operations plus live processes. */
  async activeWorkByKind(): Promise<{ sessions: number; processes: number }> {
    this.options.owner.assertCurrent();
    const processes = await this.processes.interruptibleCount();
    const held = new Set([...this.entries.values()].filter(entry => entry.held).map(entry => entry.binding.rootSessionId));
    for (const [id, move] of this.relocations) if (move.held) held.add(id);
    // A root with a held run keeps that run's execution job open, so only completions this daemon can still deliver count there.
    const busy = [...this.entries].filter(([id, entry]) => !entry.held && (this.lateWriters.has(id) || !entry.binding.runtime.session.isIdle || entry.dispatches.size || entry.writers.size
      || (held.has(entry.binding.rootSessionId) ? entry.host?.hasDeliverableCompletion() : entry.host?.hasPendingWork() || entry.host?.hasActiveJobs())
      || [...entry.services].some(service => service.busy()))).length;
    return { sessions: busy + [...this.lateWriters.keys()].filter(id => !this.entries.has(id)).length, processes };
  }

  create(request: RegistryOpenRequest): Promise<SessionBinding> {
    this.assertNewWork();
    if (request.parentSessionId && (this.closing.has(request.parentSessionId) || this.closing.has(request.rootSessionId!))) throw new Error('Parent session is closing.');
    if (request.target.kind === 'resume') throw new Error('Restore registered sessions by ID.');
    if (request.parentSessionId && request.rootSessionId && request.extensionConfigOverrides === undefined) {
      const overrides = this.options.store.sessionMetadata(request.rootSessionId).profile?.extensionConfigOverrides;
      if (overrides) request = { ...request, extensionConfigOverrides: overrides };
    }
    const key = randomUUID();
    const opening = this.open(request);
    this.opening.set(key, opening);
    void opening.then(() => this.opening.delete(key), () => this.opening.delete(key));
    return opening;
  }

  async openWorker(parent: string, worker: import('./session-lifecycle-contracts.js').SessionWorkerConfiguration): Promise<SessionBinding> {
    this.assertNewWork(); this.assertDispatch(parent);
    const owner = this.options.store.sessionMetadata(parent);
    const root = this.require(owner.root).binding;
    const manager = worker.sessionManager;
    const { path } = assertStagedWorker(this.options.owner, root.resources, worker,
      id => this.hostWorkers.owns(id) || this.list().some(row => row.id === id));
    const key = randomUUID();
    const opening = this.open({ cwd: manager.getCwd(), sessionDir: dirname(path), target: { kind: 'resume', sessionFile: path },
      parentSessionId: parent, rootSessionId: owner.root, policy: this.getPolicy(parent),
      extensionPaths: this.options.store.sessionMetadata(owner.root).profile?.extensionPaths ?? [], allowedTools: worker.allowedTools, worker });
    this.opening.set(key, opening);
    try { return await opening; } finally { this.opening.delete(key); }
  }

  openHostWorker(worker: import('./session-lifecycle-contracts.js').SessionWorkerConfiguration): Promise<SessionBinding> { return this.hostWorkers.open(worker); }

  hostWorkSignal(): AbortSignal { this.assertHostWork(); return this.hostWorkers.signal; }

  closeHostWorker(id: string): Promise<void> { return this.hostWorkers.close(id); }

  async runWorker<T>(id: string, operation: () => Promise<T>): Promise<T> {
    if (this.hostWorkers.owns(id)) return this.hostWorkers.run(id, operation);
    this.assertNewWork(); this.assertDispatch(id);
    const entry = this.require(id);
    if (!entry.binding.runtime.session.isIdle || entry.writers.size) throw registryError('busy', 'Worker is already running.');
    const work = Promise.resolve().then(() => { this.assertDispatch(id); return operation(); });
    const settled = work.then(() => {}, () => {});
    entry.writers.add(settled);
    try { return await work; }
    finally { entry.writers.delete(settled); if (!entry.projectionFailed) entry.projection.refresh(); }
  }

  async validateConfiguration(request: RegistryOpenRequest, resources?: SessionResources): Promise<void> {
    if (!request.extensionConfigOverrides?.length) return;
    this.assertAdmission();
    if (!this.options.lifecycle.validateConfiguration) throw registryError('unavailable', 'The lifecycle cannot validate session configuration before execution.');
    const resolved = resources ?? await this.options.lifecycle.resolveResources({ cwd: request.cwd, ...(request.sessionDir ? { sessionDir: request.sessionDir } : {}) });
    const services = this.options.services({ request, getExecutionPolicy: () => request.policy ?? { mode: 'host-default', generation: 0 } });
    // Lifecycle providers receive mutable config values, never the canonical frozen profile.
    const overrides = structuredClone(request.extensionConfigOverrides) as NonNullable<SessionOpenRequest['extensionConfigOverrides']>;
    await this.options.lifecycle.validateConfiguration(resolved, overrides, packages => services.extensions.configuration(packages));
    this.assertAdmission();
  }

  /** A custom session directory becomes an owned, remembered store root only once a request using it has been validated. */
  async ownSessionDirectory(resources: SessionResources): Promise<void> {
    await this.options.owner.ownRoot(resources.sessionDir);
    this.assertAdmission();
  }

  assertClientSessionDirectory(resources: SessionResources): void {
    this.assertAdmission();
    const path = canonicalProspectivePath(resources.sessionDir);
    const reserved = [this.options.store.directory, this.options.owner.target.runtimeDirectory,
      resources.sessionStorageBase, resources.agentStorageRoot,
      ...resources.writableRoots.filter(root => root !== resources.sessionDir)];
    if (path === resources.agentDir || reserved.some(root => pathInside(root, path))) throw registryError('forbidden', 'Client session directory is reserved for daemon state.');
  }

  /**
   * Continues the runs a previous daemon held, parents before children, then restores the sessions startup recovery found
   * with a background job that may still run or still owes a finish notice, so their extensions watch the jobs and deliver
   * the notices without waiting for a prompt. A held run that cannot continue is interrupted, as an unheld run is at restart.
   */
  async restoreRecovered(): Promise<void> {
    try { await this.restoreRecoveredSessions(); } finally { this.restored = true; }
  }

  /** True until `restoreRecovered` settles when startup recovery found runs to continue or sessions to restore. */
  get restoring(): boolean {
    return !this.restored && ((this.recovery?.continueRuns.length ?? 0) + (this.recovery?.restoreSessions.length ?? 0)) > 0;
  }

  private async restoreRecoveredSessions(): Promise<void> {
    for (const record of this.recovery?.continueRuns ?? []) {
      try {
        if (this.stopping || this.draining || this.failure) throw new Error('The daemon stopped before the held run continued.');
        // A continued subagent delivers its completion to its parent, so the parent chain must be resident.
        for (const ancestor of this.ancestors(record.session)) await this.restore(ancestor);
        const execution = this.options.store.sessionMetadata(record.session).execution;
        await this.restore(record.session, execution ? { systemPromptAppend: execution.request.appendSystemPrompt ?? '' } : {});
        const entry = this.require(record.session);
        const { session } = entry.binding.runtime;
        // An extension can start the next turn while the session opens, as a background command's finish notice does. That turn
        // already runs under the held run's ID, so the run joins it: interrupting would leave a live run marked as stopped.
        const joins = session.isStreaming;
        if (!joins && session.sessionManager.getLeafId() !== record.leaf) throw new Error('The transcript changed after the run was held.');
        const work = execution ? this.executionHost(record.session).resumeHeld(record.session, record.turns ?? 0, steer => this.continueFrom(entry, record, joins, restartTrigger, steer))
          : this.continueRoot(record.session, entry, record, joins, restartTrigger);
        void work.catch(error => this.diagnostic({ scope: 'registry', session: record.session, error }));
      } catch (error) {
        this.continuing.delete(record.session);
        this.diagnostic({ scope: 'registry', session: record.session, error });
        try {
          if (this.entries.has(record.session)) this.interruptRun(record.session);
          else if (this.options.store.findSessionMetadata(record.session)) this.options.store.interruptSessionRun(record.session, record.run.id);
          if (this.options.store.findSessionMetadata(record.session)?.execution) this.executionHost(record.session).abandonHeld(record.session);
        } catch (cleanup) { this.diagnostic({ scope: 'registry', session: record.session, error: cleanup }); }
      }
    }
    for (const id of this.recovery?.restoreSessions ?? []) {
      if (this.stopping || this.draining || this.failure) return;
      try { await this.restore(id); } catch (error) {
        try { this.options.onDiagnostic?.({ scope: 'registry', session: id, error }); } catch { /* Diagnostics cannot block recovery. */ }
      }
    }
  }

  /** The session's ancestors, root first. */
  private ancestors(id: string): string[] {
    const chain: string[] = [];
    for (let parent = this.options.store.sessionMetadata(id).parent; parent; parent = this.options.store.sessionMetadata(parent).parent) chain.unshift(parent);
    return chain;
  }

  /** Continues a held root run as a daemon run under its original run ID. */
  private async continueRoot(id: string, entry: Entry, record: ContinueRecord, joins: boolean, trigger: RunTrigger): Promise<void> {
    const origin: Origin = record.run.origin ?? { kind: 'automation', source: 'restart' };
    const key = `hold:${record.run.id}`;
    let finish!: () => void;
    const writer = new Promise<void>(resolve => { finish = resolve; });
    entry.writers.add(writer); entry.dispatches.add(key); entry.projection.setOrigin(origin);
    this.continuing.delete(id);
    let failed = false;
    try {
      entry.projection.syncCursor();
      const work = joins ? this.continueFrom(entry, record, joins, trigger) : this.executeRun(id, entry, () => this.continueFrom(entry, record, joins, trigger));
      await work.catch((error: unknown) => {
        if (error instanceof Error && error.name === 'AbortError') return;
        failed = true; throw error;
      });
    } finally {
      try {
        entry.dispatches.delete(key);
        if (!this.failure && !entry.projectionFailed) {
          // Nobody watched the continued run fail, so it reads as a restart interruption rather than a finished run.
          if (failed && !entry.cancelling) this.interruptRun(id);
          else if (!entry.cancelling && !entry.held) entry.projection.settleRun(record.run.id);
          entry.projection.refresh();
        }
      } catch (error) { this.projectionFailed(id, error); throw error; }
      finally { entry.writers.delete(writer); finish(); }
    }
  }

  /**
   * Re-queues the held run's user input and then `steer`, and starts the next step through Pi's normal run start, or waits for
   * the turn already in progress when the run `joins` it.
   */
  private async continueFrom(entry: Entry, record: ContinueRecord, joins: boolean, trigger: RunTrigger, steer?: string): Promise<void> {
    this.continuing.delete(entry.binding.sessionId);
    const session = entry.binding.runtime.session;
    for (const item of record.queue) {
      await entry.projection.withQueueOrigin(item.origin, async () => {
        if (item.kind === 'steer') session.agent.steer(item.message); else session.agent.followUp(item.message);
      });
    }
    if (steer) await session.steer(steer);
    entry.projection.clearInterruptedQueue();
    if (joins) {
      if (trigger !== restartTrigger) await session.sendCustomMessage(trigger, { triggerTurn: false });
      await session.waitForIdle();
    } else await session.sendCustomMessage(trigger, { triggerTurn: true });
  }

  restore(id: string, context: Pick<RegistryOpenRequest, 'systemPromptAppend' | 'providerContext'> = {}): Promise<SessionBinding> {
    this.assertAdmission();
    const stored = this.options.store.findSessionMetadata(id);
    if (!stored) throw registryError('not_found', 'Session is not registered.');
    if (stored.deletedAt !== undefined) throw registryError('not_found', 'Session was deleted.');
    if (this.lateWriters.has(id)) throw registryError('busy', 'Session transcript already has a writer.');
    if (this.reloadAttachments.has(id) && this.opening.has(id)) return this.opening.get(id)!;
    if (this.closing.has(id)) throw new Error('Session is closing.');
    const entry = this.entries.get(id);
    if (entry?.disposing) return entry.disposing.then(() => this.restore(id, context));
    if (entry) return Promise.resolve(entry.binding);
    const pending = this.opening.get(id);
    if (pending) return pending;
    if (this.pathClaims.has(stored.piPath)) throw registryError('busy', 'Session transcript already has a writer.');
    const reopening = stored.state === 'closed';
    if (reopening) this.options.store.updateSession(id, { state: 'open' });
    const operation = this.open({ cwd: stored.cwd, sessionDir: directoryOf(stored.piPath), target: { kind: 'resume', sessionFile: stored.piPath },
      rootSessionId: stored.root, ...(stored.parent ? { parentSessionId: stored.parent } : {}), policy: profilePolicy(stored), ...profileOptions(stored.profile), ...context }, stored)
      .catch(error => {
        // A failed reopen leaves the session closed, as it was before.
        if (reopening && !this.failure && !this.entries.has(id) && this.options.store.sessionMetadata(id).state === 'open') this.options.store.transitionSessionForSafety(id, 'closed');
        throw error;
      });
    this.opening.set(id, operation);
    void operation.then(() => this.opening.delete(id), () => this.opening.delete(id));
    return operation;
  }

  /** Unregistered pre-daemon transcripts that `adopt` can register in place. */
  async legacySessions(cwd?: string, fresh = false): Promise<LegacySession[]> {
    this.assertAdmission();
    const now = Date.now();
    // Paged listings share one short-lived index pass. A scan cannot narrow by cwd, so the filter applies after it.
    if (fresh || !this.legacyListing || this.legacyListing.expires <= now) {
      this.legacyListing = { expires: now + 2_000, value: this.legacy.discover(this.options.store.sessionMetadatas()) };
    }
    const rows = await this.legacyListing.value;
    const current = this.options.store.sessionMetadatas();
    const ids = new Set(current.map(session => session.id)); const paths = new Set(current.map(session => session.piPath));
    return rows.filter(row => !ids.has(row.id) && !this.hostWorkers.owns(row.id) && !paths.has(row.path) && (cwd === undefined || row.cwd === cwd));
  }

  legacySummary(row: LegacySession): Promise<LegacySummary> { return this.legacy.summary(row); }

  /** Reads the titles of listed pre-daemon transcripts, newest first, so the first listing rarely waits for them. */
  async warmLegacySessions(signal: AbortSignal): Promise<void> {
    this.assertAdmission();
    await this.legacy.warm(await this.legacySessions(), signal);
  }

  /** Registers a discovered pre-daemon transcript under its existing ID and file; later turns append to that file. */
  adopt(id: string, profile: Pick<RegistryOpenRequest, 'policy'>, sessionDir?: string): Promise<SessionBinding> {
    this.assertNewWork();
    if (this.options.store.findSessionMetadata(id)) return this.restore(id);
    const pending = this.opening.get(id);
    if (pending) return pending;
    const operation = (async () => {
      const candidates = sessionDir === undefined ? await this.legacySessions(undefined, true)
        : await this.legacy.discover(this.options.store.sessionMetadatas(), { sessionDir });
      const legacy = candidates.find(row => row.id === id);
      if (!legacy) throw registryError('not_found', 'Session is not registered.');
      this.assertNewWork();
      try {
        return await this.open({ cwd: legacy.cwd, sessionDir: dirname(legacy.path), target: { kind: 'resume', sessionFile: legacy.path }, clientRoot: true, ...profile });
      } catch (error) {
        if (sessionDir !== undefined && error instanceof DaemonSecurityError && ['root_not_owned', 'root_conflict'].includes(error.code)) {
          throw registryError('forbidden', error.message);
        }
        throw error;
      }
    })();
    this.opening.set(id, operation);
    void operation.then(() => this.opening.delete(id), () => this.opening.delete(id));
    return operation;
  }

  /** First user message for session listings. Transcripts only grow, so a found preview is cached for the daemon's lifetime. */
  async preview(session: Readonly<Pick<ControlSession, 'id' | 'piPath'>>): Promise<string> {
    const cached = this.previews.get(session.id);
    if (cached) return cached;
    const live = this.entries.get(session.id)?.binding.runtime.session.sessionManager;
    const preview = live ? transcriptPreview(live.getEntries()) : await readTranscriptPreview(session.piPath);
    if (preview) this.previews.set(session.id, preview);
    return preview;
  }

  list(root?: string): DeepReadonly<ControlSessionMetadata[]> { return this.options.store.sessionMetadatas(root).filter(session => session.deletedAt === undefined); }
  /** Sessions clients list and count. A draft appears with its first message. */
  listed(): DeepReadonly<ControlSessionMetadata[]> { return this.list().filter(session => !session.draft); }
  binding(id: string): SessionBinding | undefined { return this.entries.get(id)?.binding; }
  projection(id: string): SessionProjection { return this.require(id).projection; }
  async refreshModelAvailability(signal: AbortSignal): Promise<void> {
    this.assertAdmission(); signal.throwIfAborted();
    const work = [...this.entries].filter(([id, entry]) => !this.closing.has(id) && !entry.disposing).map(async ([, entry]) => {
      const refresh = entry.binding.runtime.session.modelRuntime.getAvailable(undefined, { signal });
      const settled = refresh.then(() => {}, () => {});
      entry.writers.add(settled);
      try {
        await refresh;
        signal.throwIfAborted(); this.options.owner.assertCurrent();
        entry.projection.refresh();
      } finally { entry.writers.delete(settled); }
    });
    const results = await Promise.allSettled(work);
    const failure = results.find(result => result.status === 'rejected');
    if (failure?.status === 'rejected') throw failure.reason;
  }
  recordResource(resource: Parameters<DaemonControlStore['putResource']>[0], change?: KnownSessionChange): void {
    const commit = this.options.store.putResource(resource);
    if (change) this.publish({ v: 1, session: commit.value.session, rev: commit.revisions[commit.value.session]!, change });
  }
  getPolicy(id: string): SessionExecutionPolicy { return profilePolicy(this.options.store.sessionMetadata(id)); }

  bindCommandDispatcher(available: (session: string, name: string) => boolean): () => void {
    if (this.commandDispatcher) throw new Error('A command dispatcher is already bound.');
    this.commandDispatcher = available;
    try { for (const entry of this.entries.values()) entry.projection.refresh(); }
    catch (error) { this.commandDispatcher = undefined; throw error; }
    return () => { if (this.commandDispatcher === available) this.commandDispatcher = undefined; };
  }

  async attach(id: string, metadata: { principal: string; kind: ClientKind }): Promise<{ attachment: string; snapshot: SessionSnapshot }> {
    await this.restore(id); this.assertAdmission();
    const entry = this.require(id); const attachment = randomUUID();
    if (entry.projectionFailed) throw registryError('unavailable', 'Session projection failed; cleanup is still in progress.');
    const snapshot = entry.projection.snapshot();
    if (!entry.attachments.size && snapshot.git?.repository) this.deliveredGit.set(id, { cwd: snapshot.cwd, git: snapshot.git });
    entry.attachments.set(attachment, { ...metadata });
    return { attachment, snapshot };
  }
  detach(id: string, attachment: string): void {
    const entry = this.entries.get(id);
    const saved = this.reloadAttachments.get(id);
    if (saved !== entry?.attachments) saved?.delete(attachment);
    if (!entry) { if (!saved?.size) this.deliveredGit.delete(id); return; }
    const kind = entry.attachments.get(attachment)?.kind;
    if (entry.attachments.delete(attachment) && !entry.attachments.size) {
      entry.lastDetached = this.now();
      this.deliveredGit.delete(id);
    }
    if (kind === 'acp' && !this.stopping && !this.failure) this.relaxPolicy(this.options.store.sessionMetadata(id).root);
  }
  attachmentCount(id: string): number { return this.entries.get(id)?.attachments.size ?? this.reloadAttachments.get(id)?.size ?? 0; }
  subscribe(id: string, listener: (event: ProjectionOutput) => void): () => void {
    this.require(id).projection.refresh();
    const listeners = this.listeners.get(id) ?? new Set(); listeners.add(listener); this.listeners.set(id, listeners);
    return () => { listeners.delete(listener); if (!listeners.size) this.listeners.delete(id); };
  }
  observe(listener: (event: ProjectionOutput) => void, lifecycle?: (session: string) => void): () => void {
    this.observers.set(listener, lifecycle);
    return () => { this.observers.delete(listener); };
  }
  observeWorkspaceDisposal(listener: (session: string, runtime: AgentRuntime) => Promise<void>): () => void {
    this.workspaceDisposal.add(listener);
    return () => { this.workspaceDisposal.delete(listener); };
  }
  registerService(id: string, service: RegistryService): () => void {
    const entry = this.require(id); entry.services.add(service);
    return () => entry.services.delete(service);
  }
  registerUiActions(id: string, prepare: ReturnType<typeof createUiVocabulary>['prepareAction']): () => void {
    const entry = this.require(id);
    if (entry.prepareUiAction) throw new Error('Session UI actions are already bound.');
    entry.prepareUiAction = prepare;
    return () => { if (entry.prepareUiAction === prepare) delete entry.prepareUiAction; };
  }
  prepareUiAction(id: string, request: OperationParams<'ui.action'>) {
    const entry = this.require(id);
    const prepare = entry.prepareUiAction;
    if (!prepare) throw registryError('unavailable', 'Session UI actions are unavailable.');
    const execute = prepare(request);
    if (request.outcome !== 'cancel') return execute;
    return async (context: Parameters<typeof execute>[0]) => {
      const controller = new AbortController();
      const signal = AbortSignal.any([context.signal, controller.signal]);
      const actions = entry.viewActions ??= new Set();
      actions.add(controller);
      let onAbort!: () => void;
      const aborted = new Promise<never>((_resolve, reject) => {
        onAbort = () => reject(signal.reason);
        signal.addEventListener('abort', onAbort, { once: true });
      });
      try {
        signal.throwIfAborted();
        await Promise.race([execute({ ...context, signal }), aborted]);
      } finally {
        signal.removeEventListener('abort', onAbort);
        actions.delete(controller);
      }
    };
  }
  executionHost(id: string): ExecutionHost {
    const existing = this.entries.get(id)?.host;
    if (existing instanceof ExecutionHost) return existing;
    const root = this.options.store.sessionMetadata(id).root;
    let manager = this.executionManagers.get(root);
    if (!manager) { manager = new RegistryExecutions(this, root); this.executionManagers.set(root, manager); }
    return manager.host(id);
  }
  assertRunAvailable(id: string): void {
    const stored = this.options.store.sessionMetadata(id);
    if (stored.state !== 'open' || stored.execution && !stored.execution.completedAt || this.closing.has(id) || this.copyClaims.has(stored.piPath) || this.entries.get(id)?.move
      || this.relocations.has(id) || this.running(id) || this.continuing.has(id)) throw registryError('busy', 'Wait for the current run to finish.');
  }

  async runAdmitted<T>(requestId: string, id: string, origin: Origin, effect: (session: AgentSession) => Promise<T>): Promise<T> {
    this.assertNewWork();
    this.assertDispatch(id);
    const entry = this.require(id); this.assertRunAvailable(id);
    const request = this.options.store.request(requestId);
    if (request?.session !== id) throw new Error('Admitted request belongs to another session.');
    const run = { state: 'running' as const, id: randomUUID(), origin };
    let finish!: () => void;
    const writer = new Promise<void>(resolve => { finish = resolve; });
    entry.writers.add(writer);
    entry.dispatches.add(requestId); entry.projection.setOrigin(origin);
    if (request.op === 'command.invoke') entry.command = { runId: run.id, views: new Set() };
    try {
      entry.projection.syncCursor();
      this.commitDispatch(requestId, id);
      entry.projection.publish({ type: 'run.updated', run }, { run });
      this.assertDispatch(id);
      return await this.executeRun(id, entry, effect);
    }
    finally {
      try {
        entry.dispatches.delete(requestId);
        if (entry.command?.runId === run.id) delete entry.command;
        if (!this.failure && !entry.projectionFailed) {
          if (!entry.cancelling && !entry.held) entry.projection.settleRun(run.id);
          entry.projection.refresh();
        }
      } catch (error) { this.projectionFailed(id, error); throw error; }
      finally { entry.writers.delete(writer); finish(); }
    }
  }

  async resumeInteraction(id: string, answer: DeepReadonly<InteractionAnswer>, continuationId: string, dispatch: () => void): Promise<void> {
    await this.restore(id);
    this.assertDispatch(id);
    const entry = this.require(id);
    const stored = this.options.store.sessionMetadata(id);
    if (this.closing.has(id) || this.copyClaims.has(stored.piPath) || this.running(id)) throw registryError('busy', 'Session is busy.');
    const continuation = this.options.store.continuation(continuationId);
    if (!continuation || continuation.session !== id || continuation.phase !== 'ready') throw registryError('already_resolved', 'Continuation is no longer ready.');
    const origin: Origin = { kind: 'automation', source: `interaction:${continuation.interaction}` };
    const run = { state: 'running' as const, id: continuationId, origin };
    let finish!: () => void;
    const writer = new Promise<void>(resolve => { finish = resolve; });
    entry.writers.add(writer); entry.dispatches.add(continuationId); entry.projection.setOrigin(origin);
    try {
      entry.projection.syncCursor();
      dispatch();
      entry.projection.publish({ type: 'run.updated', run }, { run });
      this.assertDispatch(id);
      await this.executeRun(id, entry, session => session.prompt(`A previously deferred question was answered:\n${JSON.stringify(answer)}`)).catch((error: unknown) => {
        if (!(error instanceof Error && error.name === 'AbortError')) throw error;
      });
    } finally {
      try {
        entry.dispatches.delete(continuationId);
        if (!this.failure && !entry.projectionFailed) {
          if (!entry.cancelling && !entry.held) entry.projection.settleRun(run.id);
          entry.projection.refresh();
        }
      } catch (error) { this.projectionFailed(id, error); throw error; }
      finally { entry.writers.delete(writer); finish(); }
    }
  }

  isRunPending(id: string): boolean { return this.entries.get(id)?.runPending === true; }

  private async executeRun<T>(id: string, entry: Entry, effect: (session: AgentSession) => Promise<T>): Promise<T> {
    if (!this.options.acquireRun || entry.binding.parentSessionId) return effect(entry.binding.runtime.session);
    const controller = new AbortController();
    entry.runAbort = controller;
    entry.runPending = true;
    let release: (() => void) | undefined;
    try {
      release = await this.options.acquireRun({ id, root: entry.binding.rootSessionId }, controller.signal);
      controller.signal.throwIfAborted();
      this.assertDispatch(id);
      delete entry.runPending;
      return await effect(entry.binding.runtime.session);
    } finally {
      delete entry.runAbort;
      delete entry.runPending;
      release?.();
    }
  }

  async mutateAdmitted<T>(requestId: string, id: string, effect: (context: RegistryMutationContext) => Promise<T>): Promise<T> {
    const entry = this.require(id);
    const request = this.options.store.request(requestId);
    if (request?.session !== id || !nonRunMutations.has(request.op)) throw new Error('Request is not a supported non-run mutation for this session.');
    let active = true;
    const assertCurrent = () => {
      if (!active) throw new Error('Mutation dispatch has settled.');
      this.assertDispatch(id);
      if (this.entries.get(id) !== entry) throw new Error('Session runtime changed.');
    };
    assertCurrent();
    if (entry.dispatches.has(requestId)) throw new Error('Request is already executing.');
    let finish!: () => void;
    const writer = new Promise<void>(resolve => { finish = resolve; });
    entry.writers.add(writer); entry.dispatches.add(requestId);
    try {
      this.commitDispatch(requestId, id);
      assertCurrent();
      return await effect({ session: entry.binding.runtime.session, assertCurrent });
    } finally {
      active = false;
      entry.dispatches.delete(requestId);
      try {
        if (!this.failure && !entry.projectionFailed) {
          if (!entry.cancelling) entry.projection.settleRun(this.options.store.sessionMetadata(id).run.id);
          entry.projection.refresh();
        }
      }
      catch (error) { this.projectionFailed(id, error); throw error; }
      finally { entry.writers.delete(writer); finish(); }
    }
  }

  private commitDispatch(requestId: string, id: string): void {
    const commit: ControlCommit<unknown> = this.options.store.markDispatched(requestId);
    const stored = this.options.store.sessionMetadata(id);
    if (commit.revisions[id] !== stored.revision || Object.keys(commit.revisions).some(session => session !== id)) {
      throw new Error('Dispatch checkpoint does not match the committed session revision.');
    }
    // Dispatch intent advances the revision before execution changes the run state.
    this.publish({ v: 1, session: id, rev: stored.revision, change: { type: 'run.updated', run: stored.run } });
  }

  publishCommitted(revisions: Readonly<Record<string, number>>): void {
    for (const [id, revision] of Object.entries(revisions)) {
      const stored = this.options.store.sessionMetadata(id);
      if (stored.revision !== revision) throw new Error('Checkpoint differs from the committed revision.');
      if (this.entries.has(id) || this.relocations.has(id)) this.publish({ v: 1, session: id, rev: revision, change: { type: 'run.updated', run: stored.run } });
    }
  }

  subscribeInteractions(listener: (interaction: Interaction) => void): () => void {
    this.interactionListeners.add(listener);
    return () => this.interactionListeners.delete(listener);
  }

  publishInteraction(interaction: Interaction, revisions: Readonly<Record<string, number>>): void {
    if (interaction.scope.kind === 'host') {
      for (const listener of this.interactionListeners) listener(structuredClone(interaction));
      return;
    }
    const id = interaction.scope.session;
    const revision = revisions[id];
    if (revision !== this.options.store.sessionMetadata(id).revision) throw new Error('Interaction differs from its committed revision.');
    this.publish({ v: 1, session: id, rev: revision, change: {
      type: interaction.state === 'waiting' || interaction.state === 'deferred' ? 'interaction.requested' : 'interaction.resolved', interaction,
    } });
  }

  subscribeInvalidation(listener: (revisions: Readonly<Record<string, number>>) => void): () => void {
    this.invalidationListeners.add(listener); return () => { this.invalidationListeners.delete(listener); };
  }

  /** Closes the session tree if needed, then deletes every transcript in it and records tombstones for request retries. */
  async deleteAdmitted(requestId: string, id: string): Promise<void> {
    this.assertAdmission();
    if (this.relocations.has(id)) await this.close(id);
    const tree = this.descendants(id).map(session => this.options.store.sessionMetadata(session));
    const paths = tree.map(session => session.piPath);
    if (paths.some(path => this.reservations.has(path))) throw registryError('busy', 'Session has a lifecycle operation in progress.');
    const token = Symbol('deletion');
    for (const path of paths) this.reservations.set(path, { token, id });
    const work = (async () => {
      await this.close(id);
      this.assertAdmission();
      const removals = paths.map(path => prepareTranscriptDeletion(this.options.owner, path));
      const commit = this.options.store.markSessionDeleted(requestId);
      for (const session of tree) { this.previews.delete(session.id); await this.sessionGit.remove(session.id); }
      this.publishCommitted(commit.revisions);
      for (const session of tree) for (const lifecycle of this.observers.values()) { try { lifecycle?.(session.id); } catch {} }
      for (const remove of removals) remove();
    })().finally(() => { for (const path of paths) if (this.reservations.get(path)?.token === token) this.reservations.delete(path); });
    return this.trackLifecycle(work);
  }

  /** The session and every registered descendant, parents before children. */
  private descendants(id: string): string[] {
    const rows = this.list(); const tree = [id];
    for (let index = 0; index < tree.length; index++) for (const row of rows) if (row.parent === tree[index] && !tree.includes(row.id)) tree.push(row.id);
    return tree;
  }

  /** Applies session configuration now when the root can reload; otherwise persists it for the next reload or resume. */
  configureAdmitted(requestId: string, id: string, configuration: { values: OperationParams<'config.set'>['values']; overrides: NonNullable<SessionProfile['extensionConfigOverrides']> }): Promise<void> {
    try { return this.reloadAdmitted(requestId, id, configuration).then(() => undefined); }
    catch (error) {
      if (!['busy', 'unavailable'].includes((error as { code?: unknown }).code as string)) throw error;
    }
    this.assertAdmission();
    const commit = this.options.store.configureSession(requestId, configuration.values, configuration.overrides);
    this.publishCommitted(commit.revisions);
    return Promise.resolve();
  }

  reloadAdmitted(requestId: string, id: string, configuration?: { values: OperationParams<'config.set'>['values']; overrides: NonNullable<SessionProfile['extensionConfigOverrides']> }): Promise<SessionBinding> {
    this.assertDispatch(id); const stored = this.options.store.sessionMetadata(id); const entry = this.entries.get(id);
    const request = this.options.store.request(requestId);
    if (request?.op !== (configuration ? 'config.set' : 'session.reload') || request.session !== id || request.phase !== 'intent') throw registryError('request_conflict', 'Reload request differs.');
    if (stored.parent) throw registryError('unavailable', 'Only root sessions can reload.');
    this.assertRootIdle(stored, entry, 'reloading');
    return this.replaceRoot(stored, entry, {
      beforeDispose: () => {
        if (configuration) this.options.store.configureSession(requestId, configuration.values, configuration.overrides);
        else this.commitDispatch(requestId, id);
      },
      reopen: token => this.reopenInFolder(id, stored.cwd, token),
    });
  }

  async moveAdmitted(requestId: string, id: string, cwd: string, by: MoveAuthor = 'user',
    prepareRoot?: PrepareMoveRoot, validate?: () => void): Promise<{ state: MoveState }> {
    this.assertAdmission();
    const request = this.options.store.request(requestId);
    if (request?.op !== 'session.move' || request.session !== id || request.phase !== 'intent') throw registryError('request_conflict', 'Move request differs.');
    return { state: await this.beginMove(id, cwd, by, prepareRoot, () => this.commitDispatch(requestId, id), validate) };
  }

  requestMove(id: string, cwd: string, by: MoveAuthor, prepareRoot?: PrepareMoveRoot): Promise<MoveState> {
    return this.beginMove(id, cwd, by, prepareRoot);
  }

  cancelMove(id: string): void {
    this.assertAdmission();
    this.clearPendingMove(id);
  }

  private clearPendingMove(id: string): void {
    const entry = this.entries.get(id);
    if (!entry?.move) return;
    delete entry.move;
    this.publishMoveCwd(id, this.options.store.sessionMetadata(id).cwd);
  }

  private async beginMove(id: string, cwd: string, by: MoveAuthor, prepareRoot?: PrepareMoveRoot, dispatch?: () => void, validate?: () => void): Promise<MoveState> {
    this.assertAdmission();
    if (this.options.store.sessionMetadata(id).parent) throw registryError('unavailable', 'Only root sessions can move.');
    const target = await canonicalWorkingDirectory(cwd);
    const check = () => {
      this.assertAdmission();
      validate?.();
      const stored = this.options.store.sessionMetadata(id);
      const relocation = this.relocations.get(id);
      if (relocation && (target === relocation.fromCwd || target === stored.cwd)) return { stored, same: true };
      this.assertDispatch(id);
      this.assertNewWork();
      if (this.opening.has(id) || this.lateWriters.has(id)) throw registryError('busy', 'Session has a lifecycle operation in progress.');
      return { stored, same: target === stored.cwd };
    };
    const sameFolder = (): MoveState => { dispatch?.(); this.clearPendingMove(id); return 'moved'; };
    if (check().same) return sameFolder();
    const prepared = await prepareRoot?.(target);
    if (prepared && (prepared.cwd !== target || await canonicalWorkingDirectory(cwd) !== target)) {
      throw registryError('target_mismatch', 'The target folder changed during preparation.');
    }
    let { stored, same } = check();
    if (!same && !this.entries.has(id)) { await this.restore(id); ({ stored, same } = check()); }
    if (same) return sameFolder();
    const entry = this.require(id);
    const move: MoveTarget = { cwd: target, by, extensionPaths: [...(prepared?.extensionPaths ?? [])], ...(validate ? { validate } : {}) };
    if (this.runInFlight(stored, entry)) {
      dispatch?.();
      entry.move = move;
      this.publishMoveCwd(id, stored.cwd, target);
      return 'pending';
    }
    this.assertRootIdle(stored, entry, 'moving');
    dispatch?.();
    await this.trackLifecycle(this.relocate(stored, entry, move));
    return 'moved';
  }

  private runInFlight(stored: DeepReadonly<ControlSessionMetadata>, entry: Entry | undefined): boolean {
    return !['idle', 'interrupted'].includes(stored.run.state) || !!entry && !entry.binding.runtime.session.isIdle;
  }

  private pendingMoveIsValid(id: string, move: MoveTarget): boolean {
    try { move.validate?.(); return true; }
    catch (error) {
      this.clearPendingMove(id);
      this.diagnostic({ scope: 'registry', session: id, error });
      return false;
    }
  }

  private parkForMove(id: string, entry: Entry, step: ParkedStep): void {
    if (!this.pendingMoveIsValid(id, entry.move!)) { step.release('continue'); return; }
    try {
      const record = this.continueRecord(id, entry, step);
      this.options.store.putHeldRuns([record]);
      entry.held = record;
    } catch (error) {
      this.diagnostic({ scope: 'registry', session: id, error });
      step.release('continue');
      return;
    }
    const stored = this.options.store.sessionMetadata(id);
    void this.trackLifecycle(this.relocate(stored, entry, entry.move!, step)).catch(error => this.diagnostic({ scope: 'registry', session: id, error }));
  }

  private moveWhenIdle(id: string, entry: Entry): void {
    if (!entry.move || this.entries.get(id) !== entry || this.relocations.has(id) || this.closing.has(id)
      || this.stopping || this.failure || entry.held || entry.cancelling || entry.disposing || entry.projectionFailed) return;
    const stored = this.options.store.sessionMetadata(id);
    if (this.runInFlight(stored, entry) || entry.dispatches.size || !this.pendingMoveIsValid(id, entry.move)) return;
    void this.trackLifecycle(this.relocate(stored, entry, entry.move)).catch(error => this.diagnostic({ scope: 'registry', session: id, error }));
  }

  private async relocate(stored: DeepReadonly<ControlSessionMetadata>, entry: Entry, move: MoveTarget, step?: ParkedStep): Promise<void> {
    const id = stored.id;
    const relocation: Relocation = { fromCwd: stored.cwd, fromRuntime: entry.binding.agentRuntime,
      ...(entry.move ? { pendingCwd: move.cwd } : {}), held: step !== undefined };
    this.relocations.set(id, relocation);
    delete entry.move;
    let trigger: RunTrigger | undefined;
    let failure: SessionMoveReopenError | undefined;
    try {
      await this.replaceRoot(stored, entry, {
        moving: true,
        beforeDispose: async () => {
          move.validate?.();
          if (step) {
            step.release('end');
            // Pi's session loop can start again after a step ends if it has queued input. The hold record owns that input now.
            await entry.binding.runtime.session.abort();
          }
          await this.join([...entry.writers]);
          const unknownFolder = { worktree: false };
          const [from, to] = await Promise.all([describeFolder(stored.cwd).catch(() => unknownFolder), describeFolder(move.cwd).catch(() => unknownFolder)]);
          trigger = moveMessage(move.by, stored.cwd, move.cwd, from, to, relocation.held);
          this.assertAdmission();
          if (this.closing.has(id)) throw new RegistryOpeningCancelled('Session closed during move.');
          if (this.running(id)) throw registryError('busy', 'Wait for the current run to finish before moving.');
          move.validate?.();
        },
        reopen: async token => {
          const result = await this.reopenMovedRoot(stored, move, relocation, token);
          const { binding } = result;
          if (result.failure) {
            failure = result.failure;
            trigger = moveFailedMessage(move.cwd, stored.cwd, failure.cause);
          }
          const projection = this.projection(id);
          projection.publish({ type: 'catalog.updated', catalog: projection.catalog() });
          if (!failure) {
            if (!step) {
              await binding.runtime.session.sendCustomMessage(trigger!, { triggerTurn: false });
              projection.refresh();
            }
            delete relocation.pendingCwd;
            this.publishMoveCwd(id, move.cwd);
          }
          return binding;
        },
      });
      if (!step) {
        if (failure) throw failure;
        return;
      }
      if (this.closing.has(id)) throw new RegistryOpeningCancelled('Session closed during move.');
      if (this.stopping) return;
      const reopened = this.require(id);
      const record = entry.held!;
      const session = reopened.binding.runtime.session;
      // An extension may already have started the next turn while the replacement was activating.
      const joins = session.isStreaming;
      if (!joins && session.sessionManager.getLeafId() !== record.leaf) throw new Error('The transcript changed after the run was held.');
      this.options.store.deleteHeldRuns([id]);
      this.relocations.delete(id);
      void this.continueRoot(id, reopened, record, joins, trigger!).catch(error => this.diagnostic({ scope: 'registry', session: id, error }));
    } catch (error) {
      step?.release('continue');
      if (!this.failure) {
        if (relocation.pendingCwd) {
          delete relocation.pendingCwd;
          this.publishMoveCwd(id, this.options.store.sessionMetadata(id).cwd);
        }
        if (step && (!this.stopping || this.closing.has(id))) {
          const current = this.entries.get(id);
          if (current) delete current.held;
          try { this.options.store.deleteHeldRuns([id]); }
          finally { this.interruptRun(id); }
        }
      }
      if (!(error instanceof RegistryOpeningCancelled) || !step) throw error;
    } finally {
      this.relocations.delete(id);
      if (!this.failure && !this.stopping && !this.closing.has(id)) this.publishGit(id);
      this.stepHold?.changed();
    }
  }

  private async reopenMovedRoot(stored: DeepReadonly<ControlSessionMetadata>, move: MoveTarget, relocation: Relocation, token: symbol):
    Promise<{ binding: SessionBinding; failure?: SessionMoveReopenError }> {
    const { id } = stored;
    const oldProfile = this.options.store.sessionMetadata(id).profile;
    const { extensionPaths: _oldPaths, ...rest } = oldProfile ?? {};
    const profile = parseSchema(SessionProfileSchema, { ...rest, ...(move.extensionPaths.length ? { extensionPaths: move.extensionPaths } : {}) });
    this.updateReopenMetadata(id, { cwd: move.cwd, profile: Object.keys(profile).length ? profile : undefined });
    try { return { binding: await this.reopenInFolder(id, move.cwd, token, true, move.validate) }; }
    catch (error) {
      if (this.failure) throw error;
      const restored = this.options.store.updateSession(id, { cwd: stored.cwd, profile: oldProfile }).value;
      delete relocation.pendingCwd;
      this.publish({ v: 1, session: id, rev: restored.revision, change: { type: 'cwd.updated', cwd: restored.cwd } });
      if (error instanceof RegistryOpeningCancelled) throw error;
      const failure = new SessionMoveReopenError(`Could not open the session in ${move.cwd}: ${error instanceof Error ? error.message : 'Unknown error.'}`, { cause: error });
      try { return { binding: await this.reopenInFolder(id, stored.cwd, token, true), failure }; }
      catch (rollback) {
        if (this.failure || rollback instanceof RegistryOpeningCancelled) throw rollback;
        throw new SessionMoveReopenError(`${failure.message} The previous folder could not be reopened.`, { cause: new AggregateError([error, rollback]) });
      }
    }
  }

  private publishMoveCwd(id: string, cwd: string, pendingCwd?: string): void {
    const relocation = this.relocations.get(id);
    if (relocation && pendingCwd === undefined) relocation.cwdPublished = true;
    const git = relocation?.cwdPublished ? this.takeGitUpdate(id, cwd) : undefined;
    const rev = this.options.store.advanceTransientRevision(id);
    this.publish({ v: 1, session: id, rev, change: { type: 'cwd.updated', cwd,
      ...(pendingCwd === undefined ? {} : { pendingCwd }), ...(git ? { git } : {}) } });
  }

  private canRefreshWorkspaceGit(id: string, runtime: AgentRuntime): boolean {
    const entry = this.entries.get(id);
    const move = this.relocations.get(id);
    return entry?.binding.agentRuntime === runtime && !entry.disposing && !this.closing.has(id) && !this.stopping && !this.failure
      && !(move && !move.cwdPublished && move.fromRuntime === runtime);
  }

  refreshWatchedGit(id: string, runtime: AgentRuntime): void {
    if (this.canRefreshWorkspaceGit(id, runtime)) void this.sessionGit.refresh(id);
  }

  async refreshTerminalGit(id: string, runtime: AgentRuntime): Promise<boolean> {
    if (!this.canRefreshWorkspaceGit(id, runtime)) return false;
    await this.sessionGit.refresh(id);
    return this.canRefreshWorkspaceGit(id, runtime) && this.sessionGit.get(id, this.options.store.sessionMetadata(id).cwd)?.repository === true;
  }

  gitForView(id: string, cwd: string): PublishedGit | undefined {
    const relocation = this.relocations.get(id);
    if (relocation && !relocation.cwdPublished) {
      return relocation.fromCwd === cwd ? this.sessionGit.get(id, cwd) : undefined;
    }
    return this.sessionGit.getAndRefresh(id, cwd);
  }

  private takeGitUpdate(id: string, cwd: string): PublishedGit | undefined {
    if (!this.attachmentCount(id)) return;
    const git = this.sessionGit.get(id, cwd);
    const previous = this.deliveredGit.get(id);
    if (!git || !git.repository && !previous?.git.repository || previous?.cwd === cwd && isDeepStrictEqual(previous.git, git)) return;
    this.deliveredGit.set(id, { cwd, git });
    return git;
  }

  private publishGit(id: string): void {
    const relocation = this.relocations.get(id);
    if (relocation && !relocation.cwdPublished || !this.attachmentCount(id)) return;
    const cwd = this.options.store.sessionMetadata(id).cwd;
    const git = this.takeGitUpdate(id, cwd);
    if (!git) return;
    const rev = this.options.store.advanceTransientRevision(id);
    const change = { type: 'git.updated', git };
    this.publish({ v: 1, session: id, rev, change });
  }

  private assertRootIdle(stored: DeepReadonly<ControlSessionMetadata>, entry: Entry | undefined, action: 'reloading' | 'moving'): void {
    if (this.runInFlight(stored, entry) || entry?.dispatches.size) throw registryError('busy', `Wait for the current run to finish before ${action}.`);
    if (this.opening.has(stored.id) || entry?.disposing || entry?.cancelling || entry?.writers.size) throw registryError('busy', 'Session has a lifecycle operation in progress.');
  }

  private replaceRoot(stored: DeepReadonly<ControlSessionMetadata>, entry: Entry | undefined, options: {
    moving?: true;
    beforeDispose(): void | Promise<void>;
    reopen(token: symbol): Promise<SessionBinding>;
  }): Promise<SessionBinding> {
    const id = stored.id;
    if (!entry && this.pathClaims.has(stored.piPath)) throw registryError('busy', 'Session transcript already has a writer.');
    const token = Symbol('reload'); this.reservations.set(stored.piPath, { token, id });
    const attachments = entry?.attachments ?? new Map(); this.reloadAttachments.set(id, attachments);
    const work = (async () => {
      try {
        const preparing = options.beforeDispose(); if (preparing) await preparing;
        this.settleInteractions(id, 'cancel');
        // Like Pi's /reload, only the root runtime reloads: busy children and queued executions keep running and deliver to the next root runtime.
        for (const [child, value] of [...this.entries]) {
          if (child !== id && value.binding.rootSessionId === id && !value.disposing && !this.childBusy(child, value)) await this.disposeEntry(child, false, { keepTerminals: true });
        }
        if (options.moving && entry) for (const view of entry.projection.presentations()) entry.projection.setPresentation({ id: view.id, remove: true });
        if (entry) await this.disposeEntry(id, false, { preserveView: true, keepTerminals: true, keepExecutions: true });
        this.assertAdmission();
        if (this.closing.has(id) || this.options.store.sessionMetadata(id).state !== 'open') throw new RegistryOpeningCancelled(options.moving ? 'Session closed during move.' : 'Session closed during reload.');
        const binding = await options.reopen(token);
        const reloaded = this.require(id); reloaded.attachments = attachments; reloaded.host?.resumeQueued();
        if (!options.moving) {
          const revisions = { [id]: this.options.store.sessionMetadata(id).revision };
          for (const listener of this.invalidationListeners) listener(revisions);
        }
        return binding;
      } catch (error) {
        if (!this.entries.has(id) && !this.failure) {
          try {
            const current = this.options.store.sessionMetadata(id);
            if (current.state === 'open' && current.residency !== 'evicted') this.options.store.transitionSessionForSafety(id, 'evicted');
          } catch (cleanup) { this.fence(cleanup); throw new AggregateError([error, cleanup], options.moving ? 'Move failed while restoring evicted state.' : 'Reload failed while restoring evicted state.'); }
        }
        throw error;
      } finally {
        this.reloadAttachments.delete(id); this.reservations.delete(stored.piPath);
        if (!this.entries.has(id)) this.pathClaims.delete(stored.piPath);
      }
    })();
    this.opening.set(id, work);
    void work.then(() => this.opening.delete(id), () => this.opening.delete(id));
    return options.moving ? work : this.trackLifecycle(work);
  }

  private async reopenInFolder(id: string, cwd: string, token: symbol, moving = false, validate?: () => void): Promise<SessionBinding> {
    if (moving && await canonicalWorkingDirectory(cwd) !== cwd) throw registryError('target_mismatch', 'The target folder changed during reopening.');
    validate?.();
    const current = this.options.store.sessionMetadata(id);
    this.pathClaims.add(current.piPath);
    return this.open({ cwd, sessionDir: dirname(current.piPath), target: { kind: 'resume', sessionFile: current.piPath },
      rootSessionId: current.root, policy: profilePolicy(current), ...profileOptions(current.profile) }, current, undefined, token, moving);
  }

  private updateReopenMetadata(id: string, patch: Parameters<DaemonControlStore['updateSession']>[1]): void {
    this.publishReopenMetadata(this.options.store.updateSession(id, patch).value);
  }

  private publishReopenMetadata(value: DeepReadonly<ControlSessionMetadata>): void {
    this.publish({ v: 1, session: value.id, rev: value.revision, change: { type: 'metadata.updated', title: value.title, state: value.state, residency: value.residency } });
  }

  private trackLifecycle<T>(work: Promise<T>): Promise<T> {
    this.lifecycleWriters.add(work);
    void work.then(() => this.lifecycleWriters.delete(work), () => this.lifecycleWriters.delete(work));
    return work;
  }

  cancelAdmitted(requestId: string, id: string, runId?: string): Promise<void> {
    this.assertAdmission();
    if (!this.entries.has(id)) throw registryError('not_found', 'Cancel session is not resident.');
    const request = this.options.store.request(requestId);
    if (request?.session !== id || request.op !== 'cancel') throw registryError('request_conflict', 'Cancel request belongs to another operation or session.');
    if (runId && this.options.store.sessionMetadata(id).run.id !== runId) throw registryError('not_found', 'Run not found.');
    this.commitDispatch(requestId, id);
    return this.cancel(id, runId);
  }

  closeAdmitted(requestId: string, id: string): Promise<void> {
    this.assertAdmission();
    const request = this.options.store.request(requestId);
    if (request?.session !== id || request.op !== 'close') throw new Error('Close request belongs to another operation or session.');
    this.commitDispatch(requestId, id);
    return this.close(id);
  }

  async forkAdmitted(requestId: string, id: string, from: OperationParams<'fork'>['from']): Promise<SessionBinding> {
    return this.copyAdmitted(requestId, id, from);
  }

  async cloneAdmitted(requestId: string, id: string): Promise<SessionBinding> {
    return this.copyAdmitted(requestId, id);
  }

  private async copyAdmitted(requestId: string, id: string, from?: OperationParams<'fork'>['from']): Promise<SessionBinding> {
    await this.restore(id);
    this.assertDispatch(id);
    const source = this.require(id);
    const stored = this.options.store.sessionMetadata(id);
    const request = this.options.store.request(requestId);
    if (request?.session !== id || request.op !== (from ? 'fork' : 'session.clone')) throw new Error('Copy request belongs to another operation or session.');
    const path = this.options.owner.assertOwnsPath(stored.piPath);
    this.copyClaims.add(path);
    let finish!: () => void;
    const writer = new Promise<void>(resolve => { finish = resolve; });
    source.writers.add(writer); source.dispatches.add(requestId);
    try {
      let target: RegistryOpenRequest['target'] = { kind: 'clone', sourceSessionFile: path };
      if (from) {
        const choices = source.binding.runtime.session.getUserMessagesForForking();
        const choice = from.kind === 'entry' ? choices.find(item => item.entryId === from.entryId)
          : Number.isSafeInteger(from.position) && from.position >= 0 ? choices[from.position] : undefined;
        if (!choice) throw new Error('Fork selector does not identify a stored user message.');
        target = { kind: 'fork', sourceSessionFile: path, entryId: choice.entryId, position: 'before' };
      }
      this.commitDispatch(requestId, id);
      this.assertAdmission();
      if (this.closing.has(id) || this.closing.has(stored.root)) throw new Error('Source session is closing.');
      const key = randomUUID();
      const opening = this.open({ cwd: stored.cwd, sessionDir: directoryOf(path), ...profileOptions(stored.profile),
        target }, undefined, path);
      this.opening.set(key, opening);
      try { return await opening; }
      finally { this.opening.delete(key); }
    } finally {
      this.copyClaims.delete(path); source.dispatches.delete(requestId); source.writers.delete(writer); finish();
    }
  }

  async cancel(id: string, runId?: string): Promise<void> {
    this.assertAdmission();
    const entry = this.require(id);
    if (entry.disposing) throw new Error('Session runtime is being evicted.');
    const stored = this.options.store.sessionMetadata(id);
    if (runId && stored.run.id !== runId) throw registryError('not_found', 'Run not found.');
    if (entry.projectionFailed) return entry.projectionCancellation;
    if (entry.cancelling) return entry.cancelling;
    if (['idle', 'interrupted'].includes(stored.run.state) && entry.binding.runtime.session.isIdle) return;
    this.dropHeld(id);
    entry.runAbort?.abort();
    const operation = Promise.resolve().then(async () => {
      if (!entry.projectionFailed) entry.projection.transitionForSafety('cancelling', stored.run.id);
      this.settleInteractions(id, 'cancel');
      await this.cancelViews(id);
      await entry.binding.runtime.session.abort();
      await this.processes.cancelForeground(id);
      await this.join([...entry.writers]);
      this.options.owner.assertCurrent();
      if (!entry.binding.runtime.session.isIdle) throw new Error('Cancelled session has not settled.');
      if (!entry.projectionFailed) {
        entry.projection.transitionForSafety('idle', stored.run.id);
        entry.projection.refresh();
      }
    });
    entry.cancelling = operation;
    try { await operation; }
    catch (error) { this.cancellationFailures.add(error); throw error; }
    finally {
      delete entry.cancelling;
      if (!this.draining && !this.stopping && !this.closing.has(id)) delete entry.viewCancellation;
    }
    this.moveWhenIdle(id, entry);
    if (!this.stopping && !this.failure && !entry.projectionFailed && !this.entries.get(stored.root)?.projectionFailed && !this.closing.has(id) && !this.closing.has(stored.root)) this.entries.get(stored.root)?.host?.resumeQueued();
  }

  /** Applies ACP approval policy to the open session tree; running tool calls keep the approvals they already had. */
  tightenPolicy(root: string): void { this.setPolicy(root, 'acp-strict'); }
  /** Returns the session tree to host defaults once no ACP client is attached to it. */
  relaxPolicy(root: string): void {
    const tree = this.list().filter(item => item.root === root);
    if (tree.some(item => [...this.entries.get(item.id)?.attachments.values() ?? []].some(attachment => attachment.kind === 'acp'))) return;
    this.setPolicy(root, 'host-default');
  }
  private setPolicy(root: string, effective: Policy['effective']): void {
    this.assertAdmission();
    for (const stored of this.list().filter(item => item.root === root && item.state === 'open')) {
      if (stored.policy.effective !== effective) this.policyUpdate(stored.id, { effective, generation: stored.policy.generation + 1 });
    }
  }

  retainWorkspace(session: string): () => void {
    this.assertAdmission();
    const stored = this.options.store.findSessionMetadata(session);
    if (!stored || stored.deletedAt !== undefined) throw registryError('not_found', 'Session is not registered.');
    if (stored.state === 'closed' || this.closing.has(session)) throw registryError('unavailable', 'The session is closing or closed.');
    return this.workspaceViewers.retain(session);
  }

  async evictIdle(): Promise<string[]> {
    this.assertAdmission(); const evicted: string[] = []; const idle = this.options.idleMs ?? 60_000;
    for (const [id, entry] of this.entries) {
      if (this.closing.has(id) || entry.disposing || entry.attachments.size || this.workspaceViewers.service.count(id)
        || this.hasWarmChildren(id) || this.now() - entry.lastDetached < idle || this.busy(id)) continue;
      if (this.options.store.sessionMetadata(id).draft && await this.discardDraft(id)) { evicted.push(id); continue; }
      if (this.workspaceViewers.service.count(id)) continue;
      await this.disposeEntry(id, false); evicted.push(id);
    }
    // A draft that was not resident at startup gets its idle window from startup, so a reconnecting client keeps it.
    for (const row of this.list()) {
      if (!row.draft || this.workspaceViewers.service.count(row.id) || this.entries.has(row.id) || this.opening.has(row.id) || this.closing.has(row.id) || this.now() - Math.max(row.updatedAt, this.startedAt) < idle) continue;
      if (await this.discardDraft(row.id)) evicted.push(row.id);
    }
    return evicted;
  }

  /**
   * Removes a draft with no conversation, children, pending interaction or running process. Any other draft becomes a normal session.
   * A draft that changed during the check is left for a later pass.
   */
  private async discardDraft(id: string): Promise<boolean> {
    const entry = this.entries.get(id);
    const conversation = entry ? entry.binding.runtime.session.sessionManager.getEntries().some(isConversationEntry) : await transcriptHasConversation(this.options.store.sessionMetadata(id).piPath);
    // The transcript read yields, so an attach, deletion or other lifecycle operation may have started meanwhile.
    const stored = this.options.store.findSessionMetadata(id);
    if (!stored?.draft || stored.deletedAt !== undefined || this.entries.get(id) !== entry || this.opening.has(id) || this.closing.has(id)
      || this.workspaceViewers.service.count(id) || this.reservations.has(stored.piPath) || this.copyClaims.has(stored.piPath)) return false;
    const engaged = this.list().some(row => row.parent === id)
      || this.options.store.interactions().some(item => item.scope.kind === 'session' && item.scope.session === id && (item.state === 'waiting' || item.state === 'deferred'))
      || this.processes.blocksEviction(stored.root);
    if (conversation || engaged) { if (entry) entry.projection.materialize(); else this.options.store.updateSession(id, { draft: false }); return false; }
    this.closing.add(id);
    try {
      if (entry) await this.disposeEntry(id, false);
      const remove = prepareTranscriptDeletion(this.options.owner, stored.piPath);
      const commit = this.options.store.discardDraft(id);
      this.previews.delete(id);
      await this.sessionGit.remove(id);
      this.publishCommitted(commit.revisions);
      remove();
      return true;
    } finally { this.closing.delete(id); }
  }

  close(id: string): Promise<void> {
    this.options.owner.assertCurrent();
    if (this.hostWorkers.owns(id)) return this.closeHostWorker(id);
    const stored = this.options.store.sessionMetadata(id);
    const pending = this.closes.get(id);
    if (pending) return pending;
    if (stored.state === 'closed') return Promise.resolve();
    this.closing.add(id);
    this.clearPendingMove(id);
    const rows = this.list(); const descendants = new Set([id]);
    for (let changed = true; changed;) {
      changed = false;
      for (const row of rows) if (row.parent && descendants.has(row.parent) && !descendants.has(row.id)) { descendants.add(row.id); changed = true; }
    }
    for (const descendant of descendants) this.processes.seal(descendant);
    const released = this.releaseWorkspace(id);
    const operation = this.processes.withCleanup([...descendants], () => this.performClose(id, released));
    this.closes.set(id, operation);
    void operation.then(() => { this.closes.delete(id); this.closing.delete(id); }, () => {});
    return operation;
  }

  private async performClose(id: string, released: Promise<void>): Promise<void> {
    await released;
    await this.join([...this.opening.values()], undefined, true);
    await this.entries.get(id)?.disposing;
    const stored = this.options.store.sessionMetadata(id);
    if (stored.state === 'closed') return;
    const descendants = this.list().filter(item => item.parent === id && item.state === 'open');
    // Host shutdown cancels its full descendant tree and waits beyond terminal status records.
    const entry = this.entries.get(id);
    this.dropHeld(id);
    this.settleInteractions(id, 'close');
    if (entry && !entry.projectionFailed) await this.cancelViews(id);
    if (!entry?.projectionFailed) await entry?.host?.shutdown();
    for (const child of descendants) await this.close(child.id);
    if (entry) {
      if (!entry.projectionFailed) { entry.runAbort?.abort(); await entry.cancelling; }
      await entry.projectionCancellation;
      if (!entry.projectionFailed) {
        await entry.binding.runtime.session.abort();
        await this.processes.cancelForeground(id);
        await Promise.all(entry.writers);
        entry.projection.settleRun(this.options.store.sessionMetadata(id).run.id);
        await this.processes.settle(stored.root, false, id === stored.root ? undefined : new Set([id]));
        for (const service of entry.services) await this.processes.withCleanup(id, () => service.settle());
      }
      await this.disposeEntry(id, true);
    } else {
      this.options.store.transitionSessionForSafety(id, 'closed');
    }
  }

  async shutdown(options: { interrupt?: boolean } = {}): Promise<void> {
    this.options.onShutdown?.();
    if (options.interrupt) for (const row of this.list()) {
      if (row.state === 'open' && ['running', 'waiting', 'cancelling'].includes(row.run.state) && row.run.id && !this.isHeld(row.id)) this.shutdownInterruptions.set(row.id, row.run.id);
    }
    this.stopping = true;
    const workspace = this.releaseWorkspaces();
    // Held runs end before anything waits on them: their continue records already describe how the next daemon resumes them.
    await this.join([...this.entries.values()].filter(entry => entry.held).map(entry => shutdownStep('session-abort', () => entry.binding.runtime.session.abort(), entry.binding.sessionId)));
    if (this.failure) {
      await shutdownStep('registry-fenced', async () => { await this.failureSettlement; throw new Error('Registry is fenced; verify settlement before releasing ownership.'); });
    }
    const hostWorkers = shutdownStep('session-dispose', () => this.hostWorkers.shutdown());
    const cancellations = [...this.entries].map(([id, entry]) => {
      if (!options.interrupt) return shutdownStep('session-cancel-views', () => this.cancelViews(id), id);
      this.closing.add(id);
      entry.runAbort?.abort();
      return (async () => {
        await shutdownStep('session-interactions', () => this.settleInteractions(id, 'shutdown'), id);
        await this.join([shutdownStep('session-cancel-views', () => this.cancelViews(id), id),
          shutdownStep('session-host-shutdown', () => entry.host?.shutdown(), id),
          shutdownStep('session-abort', () => entry.runtimeDisposed ? undefined : entry.binding.runtime.session.abort(), id)]);
      })();
    });
    const closing = this.join([...this.closes.values()], undefined, true).catch(error => {
      // Failed closes retain their intent; force retries them after in-flight closes finish.
      if (!options.interrupt || this.failure) throw error;
    });
    await this.join([workspace, hostWorkers, ...cancellations, shutdownStep('registry-pending', () => this.join([...this.opening.values(), closing, ...this.lifecycleWriters, ...this.lateWriters.values()], undefined, true))]);
    if (this.failure) await shutdownStep('registry-fenced', async () => { await this.failureSettlement; throw this.failure; });
    if (options.interrupt) {
      const retry = [...this.closes.keys()]; this.closes.clear();
      await this.join(retry.map(id => shutdownStep('session-close', () => this.close(id), id)));
    }
    for (const [id, entry] of this.entries) {
      this.closing.add(id);
      await entry.projectionCancellation;
      await shutdownStep('session-interactions', () => this.settleInteractions(id, 'shutdown'), id);
      if (!options.interrupt) {
        entry.runAbort?.abort();
        await shutdownStep('session-cancel-views', () => this.cancelViews(id), id);
        await shutdownStep('session-host-shutdown', () => entry.host?.shutdown(), id);
        await shutdownStep('session-abort', async () => { await entry.cancelling; if (!entry.runtimeDisposed) await entry.binding.runtime.session.abort(); }, id);
      }
      await shutdownStep('session-cancel-foreground', () => this.processes.cancelForeground(id), id);
      if (!options.interrupt) await shutdownStep('session-writers', () => this.join([...entry.writers]), id);
      await shutdownStep('session-processes', () => this.processes.settle(entry.binding.rootSessionId), id);
      for (const service of entry.services) {
        await shutdownStep('session-services', () => this.processes.withCleanup(id, async () => { await service.settle(); await service.dispose(); }), id);
        entry.services.delete(service);
      }
      if (options.interrupt) {
        if (!entry.runtimeDisposed) {
          await shutdownStep('session-runtime', () => this.processes.withCleanup(id, () => entry.binding.runtime.dispose()), id);
          entry.runtimeDisposed = true;
        }
        await shutdownStep('session-writers', async () => { await entry.cancelling; await this.join([...entry.writers]); }, id);
      }
      if (!entry.projectionFailed && !entry.held) await shutdownStep('session-run', () => entry.projection.settleRun(this.options.store.sessionMetadata(id).run.id), id);
      await shutdownStep('session-dispose', () => this.disposeEntry(id, false), id);
    }
    // A failed reload leaves its kept PTYs without a resident root.
    await shutdownStep('live-roots', async () => { for (const root of this.processes.liveRoots()) await this.processes.settle(root); });
    for (const [id, services] of this.retainedServices) for (const service of services) {
      await shutdownStep('retained-services', async () => { await service.settle(); await service.dispose(); }, id);
      services.delete(service);
    }
    for (const [id, run] of this.shutdownInterruptions) {
      await shutdownStep('session-run', () => { if (this.options.store.sessionMetadata(id).state === 'open') this.options.store.interruptSessionRun(id, run); }, id);
      this.shutdownInterruptions.delete(id);
    }
    await shutdownStep('registry-pending', () => this.join([...this.lateWriters.values(), executionSummaryCache(this).settle()]));
    this.retainedServices.clear(); this.lossUnsubscribe(); this.listeners.clear();
    // The caller closes the store/profile and releases ownership only after this resolves.
  }

  /**
   * A root stays for process and interaction work anywhere in its tree, since descendant processes fall back to its lifetime.
   * A child stays only for its own: evicting it settles nothing else, and gating it on the whole tree kept every finished
   * subagent resident while any other session of the tree had work. A child also stays until its parent accepts its completion
   * notice, because its execution host shutdown cancels the delivery retry.
   */
  private busy(id: string): boolean {
    const entry = this.require(id); const stored = this.options.store.sessionMetadata(id);
    const own = stored.parent ? new Set([id]) : undefined;
    return !!entry.move || this.copyClaims.has(stored.piPath) || this.reservations.has(stored.piPath) || !entry.binding.runtime.session.isIdle || entry.binding.runtime.session.pendingMessageCount > 0 || entry.dispatches.size > 0
      || ['running', 'waiting', 'cancelling'].includes(stored.run.state) || !!stored.execution?.completionPending || !!entry.host?.hasPendingWork() || !!entry.host?.hasActiveJobs() || !!entry.host?.hasExecutingJobs()
      || [...entry.services].some(service => !service.disposeWhenIdle || service.busy()) || this.processes.blocksEviction(stored.root, own)
      || this.options.store.interactions().some(item => item.scope.kind === 'session' && item.scope.root === stored.root && (!own || own.has(item.scope.session)) && item.state === 'waiting');
  }

  /** Whether a turn or admitted run is in progress, the condition Pi itself uses to defer conflicting work. */
  running(id: string): boolean {
    const entry = this.entries.get(id);
    return !!entry && (!entry.binding.runtime.session.isIdle || entry.dispatches.size > 0);
  }

  private childBusy(id: string, entry: Entry): boolean {
    return this.running(id) || entry.writers.size > 0 || !!entry.host?.hasPendingWork() || !!entry.host?.hasActiveJobs()
      || !['idle', 'interrupted'].includes(this.options.store.sessionMetadata(id).run.state);
  }

  private hasWarmChildren(id: string): boolean { return [...this.entries].some(([child, value]) => child !== id && value.binding.rootSessionId === id); }

  private async open(request: RegistryOpenRequest, restored?: DeepReadonly<ControlSessionMetadata>, copySource?: string, reservation?: symbol, moving = false): Promise<SessionBinding> {
    const resources = await this.options.lifecycle.resolveResources({ cwd: request.cwd, ...(request.sessionDir ? { sessionDir: request.sessionDir } : {}) });
    this.assertAdmission();
    if (moving && resources.cwd !== request.cwd) throw registryError('target_mismatch', 'The target folder changed during reopening.');
    if (request.clientRoot) this.assertClientSessionDirectory(resources);
    await this.ownSessionDirectory(resources);
    for (const path of resources.writableRoots) this.options.owner.assertOwnsPath(path);
    const sourcePath = request.target.kind === 'clone' || request.target.kind === 'fork' ? this.options.owner.assertOwnsPath(request.target.sourceSessionFile) : undefined;
    const source = sourcePath ? this.list().find(item => item.piPath === sourcePath) : undefined;
    const initialPolicy = request.parentSessionId ? this.getPolicy(request.rootSessionId!) : source ? profilePolicy(source) : request.policy ?? { mode: 'host-default', generation: 0 };
    const instructions = request.parentSessionId ? undefined : request.instructions;
    let binding: SessionBinding | undefined;
    let claim: string | undefined;
    let borrowed: string | undefined;
    const openingPolicy = () => request.parentSessionId ? this.getPolicy(request.rootSessionId!) : source ? this.getPolicy(source.id) : initialPolicy;
    const externalServices = this.options.services({ request, getExecutionPolicy: () => binding && this.entries.has(binding.sessionId) ? this.getPolicy(binding.sessionId) : openingPolicy() });
    const services: DaemonSessionServices = { ...externalServices,
      currentRun: root => {
        const run = this.options.store.findSessionMetadata(root)?.run;
        if (!run?.id || run.state === 'idle' || run.state === 'interrupted') return undefined;
        // Extensions may retain or mutate their current-run origin.
        return { id: run.id, ...(run.turnId ? { turnId: run.turnId } : {}), ...(run.origin ? { origin: { ...run.origin } } : {}) };
      },
      extensions: {
      configuration: packages => externalServices.extensions.configuration(packages),
      ...(externalServices.extensions.executionPort ? { executionPort: externalServices.extensions.executionPort } : {}),
      bind: async (context, port) => {
        const scope = this.runtimeOpening.getStore()?.scope;
        if (scope) { scope.session = context.sessionManager.getSessionId(); scope.root = context.rootSessionId; }
        const bindings = await externalServices.extensions.bind(context, port);
        return { ...bindings, inlineExtensions: [...(bindings.inlineExtensions ?? []), ...(request.systemPromptAppend ? [{
          name: '@felan-ai/daemon/child-instructions',
          factory: (pi: import('@felan-ai/agent-core').ExtensionAPI) => { pi.on('before_agent_start', event => {
            if (event.systemPromptOptions?.sections) {
              event.systemPromptOptions.sections.child_instructions = request.systemPromptAppend!;
              return;
            }
            return { systemPrompt: `${event.systemPrompt}\n\n${request.systemPromptAppend}` };
          }); },
        }] : [])] };
      },
    } };
    const ownership = { assertOwned: (resolved: SessionResources, target: SessionTargetIdentity) => {
      this.assertAdmission();
      if (request.clientRoot) this.assertClientSessionDirectory({ ...resolved, sessionDir: target.destinationDirectory });
      for (const path of resolved.writableRoots) this.options.owner.assertOwnsPath(path);
      this.options.owner.assertOwnsPath(target.destinationDirectory);
      if (target.sourceSessionFile) {
        const source = this.options.owner.assertOwnsPath(target.sourceSessionFile);
        if (claim === source || borrowed === source) return;
        const held = this.reservations.get(source);
        if (held) {
          if (held.token !== reservation) throw registryError('busy', 'Source has a lifecycle reservation.');
          claim = source; this.pathClaims.add(source); return;
        }
        if (source === copySource && this.copyClaims.has(source) && (target.kind === 'fork' || target.kind === 'clone')) { borrowed = source; return; }
        if (this.pathClaims.has(source)) throw new Error('Session transcript already has a live writer.');
        this.pathClaims.add(source); claim = source;
      }
    } };
    try {
      const { execution = restored?.execution, ...sessionRequest } = request;
      // Session-runtime providers own mutable copies of stored profile arrays and config values.
      binding = await this.runtimeOpening.run(request.worker ? { workerSession: request.worker.sessionManager.getSessionId() } : {}, () => this.options.lifecycle.openSession({ ...sessionRequest, resources, ownership, policy: initialPolicy, services,
        ...(sessionRequest.extensionPaths ? { extensionPaths: [...sessionRequest.extensionPaths] } : {}),
        ...(sessionRequest.allowedTools ? { allowedTools: [...sessionRequest.allowedTools] } : {}),
        ...(sessionRequest.extensionConfigOverrides ? { extensionConfigOverrides: structuredClone(sessionRequest.extensionConfigOverrides) as NonNullable<SessionOpenRequest['extensionConfigOverrides']> } : {}),
        ...(execution ? { execution: { ...(execution.request.label === undefined ? {} : { label: execution.request.label }) } } : {}),
      }));
      this.assertAdmission();
      if (restored && this.closing.has(restored.id) || request.parentSessionId && (this.closing.has(request.parentSessionId) || this.closing.has(request.rootSessionId!))) throw new RegistryOpeningCancelled('Session is closing.');
      const manager = binding.runtime.session.sessionManager;
      // An untitled child takes its parent's description; naming it before the first transcript write persists it and stops auto-titling.
      const childTitle = !restored && request.execution && !manager.getSessionName()?.trim() ? request.execution.request.description.replace(/\s+/gu, ' ').trim() : '';
      if (childTitle) manager.appendSessionInfo(childTitle);
      const initialPath = manager.getSessionFile();
      if (initialPath && !existsSync(this.options.owner.assertOwnsPath(initialPath))) {
        const path = this.options.owner.assertOwnsPath(initialPath);
        const header = manager.getHeader();
        if (!header || header.id !== binding.sessionId) throw new Error('Missing Pi session header.');
        this.assertAdmission();
        const directory = dirname(path);
        // Pi creates the directory with its first write, but the daemon persists the header earlier.
        withSessionDirectory(this.options.owner, directory, () => {
          if (!existsSync(this.options.owner.assertOwnsPath(path))) {
            const rows = [header, ...manager.getEntries()];
            if (manager.getEntries().some(row => row.type === 'message' && ['user', 'assistant'].includes(row.message.role))) throw new Error('Conversation transcript was not persisted.');
            const bytes = rows.map(row => JSON.stringify(row)).join('\n') + '\n';
            const fd = openSync(this.options.owner.assertOwnsPath(path), constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o600);
            try {
              if (process.platform === 'win32') assertOwnedFile(path, fstatSync(fd, { bigint: true }), this.options.owner.target.principal);
              this.options.owner.assertCurrent(); writeFileSync(fd, bytes); syncDescriptor(fd);
            } finally { closeSync(fd); }
            syncOwnedDirectory(this.options.owner, directory);
          }
          if (claim && claim !== path) this.pathClaims.delete(claim);
          claim = path; this.pathClaims.add(path);
          // Reload the same manager so Pi appends to the header instead of creating it again on the first message.
          manager.setSessionFile(this.options.owner.assertOwnsPath(path));
        });
      }
      const actualPath = manager.getSessionFile();
      if (!actualPath || manager.getSessionId() !== binding.sessionId || manager.getCwd() !== resources.cwd) throw new Error('Lifecycle returned inconsistent session identity.');
      const path = this.options.owner.assertOwnsPath(actualPath);
      if (restored && (binding.sessionId !== restored.id || path !== restored.piPath || binding.rootSessionId !== restored.root)) throw new Error('Restored session identity changed.');
      if (this.entries.has(binding.sessionId) || this.hostWorkers.owns(binding.sessionId) || (this.pathClaims.has(path) && claim !== path)) throw new Error('Session already has a live writer.');
      if (claim && claim !== path) this.pathClaims.delete(claim);
      claim = path; this.pathClaims.add(path);
      const effectivePolicy = openingPolicy();
      if (!restored) this.options.store.createSession({ id: binding.sessionId, root: binding.rootSessionId, ...(binding.parentSessionId ? { parent: binding.parentSessionId } : {}),
        ...(request.execution ? { execution: request.execution } : {}),
        cwd: resources.cwd, piPath: path, title: manager.getSessionName() ?? '', state: 'open', residency: 'warm', run: { state: 'idle' },
        ...(request.clientRoot === true && request.target.kind === 'new' ? { draft: true } : {}),
        policy: { effective: effectivePolicy.mode, generation: effectivePolicy.generation },
        branch: manager.getLeafId() ?? binding.sessionId, observedTip: sessionTip(manager),
        ...(binding.runtime.session.model ? { model: { provider: binding.runtime.session.model.provider, id: binding.runtime.session.model.id } } : {}), thinking: binding.runtime.session.thinkingLevel,
        ...(request.extensionPaths?.length || request.allowedTools?.length || request.extensionConfigOverrides?.length || instructions ? { profile: parseSchema(SessionProfileSchema, {
          ...(request.extensionPaths?.length ? { extensionPaths: request.extensionPaths } : {}),
          ...(request.allowedTools ? { allowedTools: request.allowedTools } : {}),
          ...(request.extensionConfigOverrides?.length ? { extensionConfigOverrides: request.extensionConfigOverrides } : {}),
          ...(instructions ? { instructions } : {}),
        }) } : {}),
      });
      else if (moving) this.updateReopenMetadata(binding.sessionId, { residency: 'warm' });
      else this.options.store.updateSession(binding.sessionId, { residency: 'warm' });
      const projection = new SessionProjection({ binding, store: this.options.store, extras: () => this.extras(binding!.sessionId), publish: event => this.publish(event), onError: error => { this.projectionFailed(binding!.sessionId, error); },
        ...(moving ? { reconciled: value => this.publishReopenMetadata(value) } : {}),
        pendingCwd: () => this.entries.get(binding!.sessionId)?.move?.cwd ?? this.relocations.get(binding!.sessionId)?.pendingCwd,
        commandAvailable: name => this.options.commandAvailable?.(binding!.sessionId, name) === false ? false
          : this.commandDispatcher?.(binding!.sessionId, name) ?? this.options.commandAvailable?.(binding!.sessionId, name) ?? false,
        canSettle: () => { const id = binding!.sessionId; const current = this.entries.get(id); return !current?.dispatches.size && !current?.cancelling && !current?.projectionFailed && !this.isHeld(id); },
        onSettled: () => {
          if (entry.move) queueMicrotask(() => this.moveWhenIdle(binding!.sessionId, entry));
        },
        onRefresh: () => {
          const current = this.entries.get(binding!.sessionId);
          if (current) this.updateCommandState(current);
        },
      });
      if (this.relocations.get(binding.sessionId)?.held && restored?.run.origin) projection.setOrigin(restored.run.origin);
      const attachments = (moving ? this.reloadAttachments.get(binding.sessionId) : undefined) ?? new Map();
      const entry: Entry = { binding, projection, attachments, dispatches: new Set(), writers: new Set(), services: this.retainedServices.get(binding.sessionId) ?? new Set(), lastDetached: this.now() };
      this.retainedServices.delete(binding.sessionId); this.entries.set(binding.sessionId, entry);
      installStepHold(binding.runtime.session, {
        active: () => !this.relocations.has(binding!.sessionId) && (this.stepHold !== undefined || entry.move !== undefined),
        parked: step => this.parked(binding!.sessionId, entry, step),
        released: step => { if (entry.parked === step) delete entry.parked; this.stepHold?.changed(); },
      });
      const host = this.executionHost(binding.sessionId);
      host.activate();
      entry.host = host;
      const activation = { binding, active: true };
      try { await this.bindingActivation.run(activation, () => binding!.activate?.()); }
      finally { activation.active = false; }
      const excludedTools = execution?.request.excludedTools;
      if (excludedTools?.length) {
        const session = binding.runtime.session;
        session.setActiveToolsByName(session.getActiveToolNames().filter(name => !excludedTools.includes(name)));
      }
      this.assertAdmission();
      if (this.closing.has(binding.sessionId) || request.parentSessionId && this.closing.has(request.parentSessionId)) throw new RegistryOpeningCancelled('Session closed during activation.');
      // A restored root rediscovers jobs that outlived its previous runtime or daemon.
      if (restored && !binding.parentSessionId) await this.processes.refresh(binding.rootSessionId).catch(error => { this.fence(error); throw error; });
      if (!binding.parentSessionId) {
        const { cwd } = this.options.store.sessionMetadata(binding.sessionId);
        void this.sessionGit.bind(binding.sessionId, cwd, binding.agentRuntime);
      }
      projection.refresh();
      for (const resident of this.observers.values()) { try { resident?.(binding.sessionId); } catch {} }
      if (borrowed) this.copyClaims.delete(borrowed); return binding;
    } catch (error) {
      if (binding) {
        const installed = this.entries.get(binding.sessionId);
        const alreadyClosing = this.closing.has(binding.sessionId);
        if (installed && installed.binding === binding) {
          this.closing.add(binding.sessionId); installed.projection.dispose();
        }
        try {
          await this.processes.withCleanup(binding.sessionId, async () => {
            if (installed && installed.binding === binding) {
              await this.releaseWorkspace(binding!.sessionId);
              this.settleInteractions(binding!.sessionId, 'cancel');
              if (!moving) await installed.host?.shutdown();
              await installed.cancelling;
            }
            await binding!.runtime.session.abort();
            if (installed && installed.binding === binding) {
              await this.join([...installed.writers]);
              await this.processes.settle(binding!.rootSessionId, false, new Set([binding!.sessionId]), moving);
              for (const service of installed.services) { await service.settle(); await service.dispose(); }
            }
            await binding!.runtime.dispose();
          });
          this.processes.revokeRuntime(binding.agentRuntime);
          if (installed && installed.binding === binding) {
            if (moving) {
              if (this.relocations.get(binding.sessionId)?.held) {
                const commit = this.options.store.evictHeldSession(binding.sessionId);
                if (commit.revisions[binding.sessionId] !== undefined) this.publishReopenMetadata(commit.value);
              } else {
                if (!['idle', 'interrupted'].includes(this.options.store.sessionMetadata(binding.sessionId).run.state)) installed.projection.transitionForSafety('idle');
                installed.projection.transitionForSafety('evicted');
              }
            } else {
              this.options.store.transitionSessionForSafety(binding.sessionId, 'idle');
              this.options.store.transitionSessionForSafety(binding.sessionId, 'evicted');
            }
            this.entries.delete(binding.sessionId);
            if (!moving || !alreadyClosing) this.closing.delete(binding.sessionId);
          }
        }
        catch (cleanup) { this.fence(cleanup); throw new AggregateError([error, cleanup], 'Registry opening cleanup failed; ownership remains held.'); }
      }
      if (claim) this.pathClaims.delete(claim);
      if (borrowed) this.copyClaims.delete(borrowed);
      throw error;
    }
  }
  settleInteractions(id: string, reason: 'cancel' | 'close' | 'shutdown'): void {
    for (const interaction of this.options.store.interactions()) {
      if (interaction.scope.kind !== 'session' || interaction.scope.session !== id || !['waiting', 'deferred'].includes(interaction.state)) continue;
      const commit = reason === 'shutdown' && interaction.deferrable
        ? this.options.store.deferInteraction(interaction.id)
        : this.options.store.cancelInteraction(interaction.id, reason === 'shutdown' ? 'drain' : 'abort');
      this.publish({ v: 1, session: id, rev: commit.revisions[id]!, change: { type: commit.value.state === 'deferred' ? 'interaction.requested' : 'interaction.resolved', interaction: commit.value } });
    }
  }

  private cancelViews(id: string): Promise<void> {
    const entry = this.require(id);
    if (entry.projectionFailed) return Promise.resolve();
    if (entry.cancellingViews) return entry.cancellingViews;
    for (const controller of entry.viewActions ?? []) controller.abort();
    const cancellation = entry.viewCancellation ??= { attempted: new Set(), rounds: 0 };
    const work = Promise.resolve().then(async () => {
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), 250);
      let aborted!: () => void;
      const deadline = new Promise<void>(resolve => { aborted = resolve; });
      controller.signal.addEventListener('abort', aborted, { once: true });
      try {
        for (;;) {
          const actions = entry.projection.presentations().flatMap(element => {
            if (element.kind !== 'view' && element.kind !== 'document' && element.kind !== 'progress') return [];
            const action = element.actions.find(action => action.target === 'element' && action.outcome === 'cancel');
            const key = JSON.stringify([element.id, element.revision]);
            if (!action || cancellation.attempted.has(key)) return [];
            cancellation.attempted.add(key);
            return [{ elementId: element.id, revision: element.revision, actionId: action.id, outcome: action.outcome, values: {} }];
          });
          if (!actions.length) return;
          if (cancellation.rounds++ >= 8 || controller.signal.aborted) {
            for (const action of actions) this.viewCancellationDiagnostic(id, action.elementId, controller.signal.aborted ? 'timeout' : 'limit');
            return;
          }
          await Promise.all(actions.map(async action => {
            try {
              const execute = this.prepareUiAction(id, action);
              await Promise.race([execute({ requestId: randomUUID(), signal: controller.signal }), deadline]);
              if (controller.signal.aborted) this.viewCancellationDiagnostic(id, action.elementId, 'timeout');
            } catch (error) {
              if ((error as { code?: string } | null)?.code !== 'stale_request') this.viewCancellationDiagnostic(id, action.elementId, controller.signal.aborted ? 'timeout' : 'failed');
            }
          }));
        }
      } finally {
        clearTimeout(timer);
        controller.signal.removeEventListener('abort', aborted);
        controller.abort();
        delete entry.cancellingViews;
        entry.writers.delete(work);
      }
    });
    entry.cancellingViews = work;
    entry.writers.add(work);
    return work;
  }

  private viewCancellationDiagnostic(session: string, elementId: string, reason: 'failed' | 'timeout' | 'limit'): void {
    try { this.options.onViewCancellationDiagnostic?.({ session, elementId, reason }); } catch { /* Diagnostics cannot block best-effort cancellation. */ }
  }

  private updateCommandState(entry: Entry): void {
    if (entry.projectionFailed || !entry.command) return;
    const run = this.options.store.sessionMetadata(entry.binding.sessionId).run;
    if (run.id !== entry.command.runId || run.state !== 'running' && run.state !== 'waiting') return;
    const state = entry.command.views.size && entry.binding.runtime.session.isIdle ? 'waiting' : 'running';
    if (state !== run.state) entry.projection.publish({ type: 'run.updated', run: { ...run, state } }, { run: { ...run, state } });
  }

  private extras(id: string): Pick<SessionSnapshot, 'children' | 'processes' | 'interactions' | 'git'> {
    const sessions = this.options.store.sessionMetadatas(); const session = this.options.store.sessionMetadata(id);
    const git = this.gitForView(id, session.cwd);
    return { children: sessions.filter(item => item.parent === id && item.deletedAt === undefined).map(item => ({ session: item.id, parent: id, root: item.root, title: item.title, state: item.state, run: item.run })),
      processes: this.processes.list(session.root), interactions: this.options.store.interactions()
        .filter(item => item.scope.kind === 'session' && item.scope.session === id && (item.state === 'waiting' || item.state === 'deferred')).map(interactionForProtocol),
      ...(git ? { git } : {}) };
  }
  private publish(event: ProjectionOutput): void {
    if ('change' in event && 'interaction' in event.change && (event.change.type === 'interaction.requested' || event.change.type === 'interaction.resolved')) {
      const interaction = parseInteraction(event.change.interaction);
      for (const listener of this.interactionListeners) listener(structuredClone(interaction));
    }
    const listeners = this.listeners.get(event.session);
    if (listeners?.size || this.observers.size) {
      const shared = structuredClone(event);
      for (const listener of listeners ?? []) { try { listener(shared); } catch { /* A client observer does not own runtime lifetime. */ } }
      for (const observer of this.observers.keys()) { try { observer(shared); } catch {} }
    }
    const entry = this.entries.get(event.session);
    if (!entry || !('change' in event)) return;
    const change = event.change;
    if (change.type === 'tool.updated' && 'tool' in change && change.tool.state !== 'running') void this.sessionGit.refresh(event.session);
    if (change.type === 'run.updated') { this.updateCommandState(entry); return; }
    if (change.type !== 'presentation.updated' && change.type !== 'presentation.removed') return;
    if (entry.command) {
      if (change.type === 'presentation.removed' && 'id' in change) entry.command.views.delete(change.id);
      else if ('presentation' in change) {
        const element = change.presentation;
        if ((element.kind === 'view' || element.kind === 'document') && element.actions.some(action => action.target === 'element' && action.outcome === 'cancel')) entry.command.views.add(element.id);
        else entry.command.views.delete(element.id);
      }
      this.updateCommandState(entry);
    }
    if (change.type === 'presentation.updated' && 'presentation' in change && (this.draining || this.stopping || this.closing.has(event.session) || entry.cancelling)) {
      void Promise.resolve().then(() => {
        if (this.entries.get(event.session) === entry) return this.cancelViews(event.session);
      }).catch(() => this.viewCancellationDiagnostic(event.session, change.presentation.id, 'failed'));
    }
  }
  private policyUpdate(id: string, policy: Policy): void {
    const projection = this.entries.get(id)?.projection;
    if (projection) projection.publish({ type: 'policy.updated', policy }, { policy });
    else this.options.store.updateSession(id, { policy });
  }
  private require(id: string): Entry { const entry = this.entries.get(id); if (!entry) throw new Error('Session runtime is not resident.'); return entry; }
  private async releaseWorkspace(id: string): Promise<void> {
    const runtime = this.entries.get(id)?.binding.agentRuntime;
    await Promise.all([
      this.sessionGit.unbind(id),
      ...(runtime ? [...this.workspaceDisposal].map(dispose => dispose(id, runtime)) : []),
    ]);
  }
  private async releaseWorkspaces(): Promise<void> {
    await Promise.all([this.sessionGit.close(), ...[...this.entries.keys()].map(id => this.releaseWorkspace(id))]);
  }
  /** Reload keeps the root's PTYs running (its next runtime reattaches them by ID) and keeps the root's executions running. */
  private async disposeEntry(id: string, close: boolean, { preserveView = false, keepTerminals = false, keepExecutions = false } = {}): Promise<void> {
    const entry = this.require(id);
    if (entry.disposing) return entry.disposing;
    entry.disposing = (async () => {
      await this.releaseWorkspace(id);
      if (entry.projectionCancellation) await entry.projectionCancellation;
      this.clearPendingMove(id);
      if (!entry.projectionFailed) entry.projection.refresh();
      if (close) this.processes.seal(id);
      for (const service of [...entry.services]) if (service.disposeWhenIdle) {
        await this.processes.withCleanup(id, async () => { await service.settle(close ? 'force' : 'drain'); await service.dispose(); });
        entry.services.delete(service);
      }
      if (!close) this.processes.seal(id);
      if (close) for (const service of entry.services) await this.processes.withCleanup(id, () => service.dispose());
      if (!keepExecutions) await entry.host?.shutdown();
      await this.processes.settle(entry.binding.rootSessionId, false, new Set([id]), keepTerminals);
      if (!entry.runtimeDisposed) await this.processes.withCleanup(id, () => entry.binding.runtime.dispose());
      this.processes.revoke(id);
      this.options.owner.assertCurrent();
      const stored = this.options.store.sessionMetadata(id);
      const closed = close || !this.relocations.has(id) && this.closes.has(id);
      if (entry.projectionFailed) {
        this.interruptRun(id);
        const commit = this.options.store.transitionSessionForSafety(id, closed ? 'closed' : 'evicted');
        if (commit.revisions[id] !== undefined) this.publish({ v: 1, session: id, rev: commit.value.revision,
          change: { type: 'metadata.updated', title: commit.value.title, state: commit.value.state, residency: commit.value.residency } });
      }
      else if (entry.held && !closed) {
        this.settleHeldLeaf(id, entry);
        const commit = this.options.store.evictHeldSession(id);
        if (commit.revisions[id] !== undefined) this.publish({ v: 1, session: id, rev: commit.value.revision,
          change: { type: 'metadata.updated', title: commit.value.title, state: commit.value.state, residency: commit.value.residency } });
      } else entry.projection.transitionForSafety(closed ? 'closed' : 'evicted');
      entry.projection.dispose(); this.entries.delete(id);
      if (!preserveView) { this.listeners.delete(id); this.deliveredGit.delete(id); }
      if (!this.lateWriters.has(id)) this.pathClaims.delete(stored.piPath);
      if (!close && entry.services.size) this.retainedServices.set(id, entry.services);
    })();
    try { await entry.disposing; } catch (error) { delete entry.disposing; this.fence(error); throw error; }
  }
  /**
   * Ending a held run makes Pi append what it kept for the step's end, such as context-only custom messages and user bash
   * output. When the transcript gained only such entries after the parked leaf, the record moves to the final leaf, so the next
   * daemon still continues the run. Anything else keeps the parked leaf, and the next daemon interrupts the run.
   */
  private settleHeldLeaf(id: string, entry: Entry): void {
    const record = entry.held!;
    const manager = entry.binding.runtime.session.sessionManager;
    const leaf = manager.getLeafId();
    if (!leaf || leaf === record.leaf) return;
    const branch = manager.getBranch();
    const parked = branch.findIndex(item => item.id === record.leaf);
    if (parked < 0 || !branch.slice(parked + 1).every(contextOnly)) return;
    try {
      const moved = { ...record, leaf };
      this.options.store.putHeldRuns([moved]);
      entry.held = moved;
    } catch (error) { this.diagnostic({ scope: 'registry', session: id, error }); }
  }
  private interruptRun(id: string): void {
    this.dropHeld(id);
    const run = this.options.store.sessionMetadata(id).run;
    if (!run.id || !['running', 'waiting', 'cancelling'].includes(run.state)) return;
    const commit = this.options.store.interruptSessionRun(id, run.id);
    if (commit.revisions[id] !== undefined) this.publish({ v: 1, session: id, rev: commit.value.revision, change: { type: 'run.updated', run: commit.value.run } });
  }
  private projectionFailed(session: string, error: unknown): void {
    this.diagnostic({ scope: 'projection', session, error });
    if (!this.projectionIntegrityIntact(error)) return;
    const entry = this.entries.get(session);
    if (!entry || entry.projectionFailed) return;
    const path = this.options.store.sessionMetadata(session).piPath;
    entry.projectionFailed = true;
    this.processes.seal(session);
    let expired = false;
    const failed = (cleanup: unknown) => {
      this.diagnostic({ scope: 'registry', session, error: cleanup });
      this.cancellationFailures.add(cleanup);
      this.projectionIntegrityIntact(cleanup);
    };
    const attempt = async (operation: () => unknown): Promise<void> => {
      if (expired || this.entries.get(session) !== entry) return;
      try { await operation(); }
      catch (cleanup) { try { failed(cleanup); } catch {} }
    };
    const cancellation = Promise.resolve().then(async () => {
      await attempt(() => entry.projection.dispose());
      await attempt(() => entry.runAbort?.abort());
      for (const controller of entry.viewActions ?? []) await attempt(() => controller.abort());
      await attempt(() => entry.binding.runtime.session.clearQueue());
      const transitionRun = (state: 'cancelling' | 'idle') => {
        const commit = this.options.store.transitionSessionForSafety(session, state);
        if (commit.revisions[session] !== undefined) this.publish({ v: 1, session, rev: commit.value.revision, change: { type: 'run.updated', run: commit.value.run } });
      };
      await attempt(() => {
        const run = this.options.store.sessionMetadata(session).run;
        if (['running', 'waiting', 'cancelling'].includes(run.state)) transitionRun('cancelling');
      });
      await attempt(() => this.settleInteractions(session, 'cancel'));
      // Abort and foreground termination must run together: a tool may be waiting for its process to exit.
      await Promise.all([
        attempt(() => entry.binding.runtime.session.abort()),
        attempt(() => this.processes.cancelForeground(session)),
      ]);
      await attempt(() => this.join([...entry.writers]));
      await attempt(() => {
        if (this.failure) return;
        if (!entry.binding.runtime.session.isIdle) throw new Error('Projection-failed session has not settled.');
        transitionRun('idle');
      });
    }).catch(cleanup => { try { failed(cleanup); } catch {} });
    let timer: ReturnType<typeof setTimeout>;
    const timeout = new Error(`Projection-failure cleanup timed out after ${PROJECTION_CLEANUP_LIMIT_MS} milliseconds.`);
    const deadline = new Promise<void>(resolve => {
      timer = setTimeout(() => {
        expired = true;
        const failures: unknown[] = [];
        const late = this.join([cancellation, ...(entry.cancelling ? [entry.cancelling] : [])], failures).then(async () => {
          do { await this.join([...entry.writers], failures); } while (entry.writers.size);
          await this.join([eviction, ...(this.closes.has(session) ? [this.closes.get(session)!] : []), ...(entry.disposing ? [entry.disposing] : [])], failures);
          for (const failure of failures) { try { failed(failure); } catch {} }
        }).finally(() => {
          this.lateWriters.delete(session); this.cancellationFailures.delete(timeout);
          if (!this.entries.has(session)) this.pathClaims.delete(path);
        });
        this.lateWriters.set(session, late);
        try { failed(timeout); } catch {} finally { resolve(); }
      }, PROJECTION_CLEANUP_LIMIT_MS);
    });
    entry.projectionCancellation = Promise.race([cancellation, deadline]).then(() => {
      if (!this.failure) try { this.interruptRun(session); } catch (cleanup) { this.fence(cleanup); throw cleanup; }
    }).finally(() => { clearTimeout(timer); delete entry.projectionCancellation; });
    const eviction = entry.projectionCancellation.then(async () => {
      if (!this.failure && !this.stopping && !this.closing.has(session) && this.entries.get(session) === entry) await this.disposeEntry(session, false);
    });
    this.lifecycleWriters.add(eviction);
    void eviction.catch(cleanup => this.diagnostic({ scope: 'registry', session, error: cleanup })).finally(() => this.lifecycleWriters.delete(eviction));
  }
  private projectionIntegrityIntact(error: unknown): boolean {
    if (error instanceof AggregateError) {
      for (const nested of error.errors) if (!this.projectionIntegrityIntact(nested)) return false;
    }
    if (error instanceof DaemonSecurityError || error instanceof ControlStoreError && ['storage_failure', 'ownership_lost'].includes(error.code)) {
      this.fence(error); return false;
    }
    try { this.options.owner.assertCurrent(); this.options.store.assertCurrent(); }
    catch (integrityError) { this.fence(integrityError); return false; }
    return true;
  }
  private diagnostic(event: Parameters<NonNullable<RegistryOptions['onDiagnostic']>>[0]): void {
    try { this.options.onDiagnostic?.(event); } catch {}
  }
  private fence(error: unknown): void {
    this.diagnostic({ scope: 'registry', error });
    this.failure = error;
    const workspace = this.releaseWorkspaces();
    this.processes.sealAll();
    this.hostWorkers.interrupt();
    for (const entry of this.entries.values()) { entry.runAbort?.abort(); entry.projection.dispose(); }
    this.failureSettlement ??= Promise.resolve().then(() => this.settleAfterLoss(workspace));
    void this.failureSettlement.catch(() => {});
  }
  async settleWriters(): Promise<void> {
    if (this.failureSettlement) await this.failureSettlement;
    else {
      const failures: unknown[] = [];
      await this.join([this.hostWorkers.settle(), executionSummaryCache(this).settle()], failures);
      do { await this.join(this.pendingWriters(), failures); }
      while (this.hasPendingWriters());
      for (const error of this.cancellationFailures) if (!failures.includes(error)) failures.push(error);
      if (failures.length) throw new AggregateError(failures, 'Registry writers did not settle cleanly; ownership must remain held.');
    }
  }
  private async settleAfterLoss(workspace: Promise<void>): Promise<void> {
    const failures: unknown[] = [];
    const roots = new Set([...this.entries.values()].map(entry => entry.binding.rootSessionId).concat(this.hostWorkers.roots(), [...this.processes.liveRoots()]));
    const pending: Promise<unknown>[] = [workspace, this.hostWorkers.settle(), ...this.opening.values(), ...this.closes.values(), ...[...roots].map(root => this.processes.settle(root, true))];
    for (const entry of this.entries.values()) {
      pending.push(entry.binding.runtime.session.abort(), ...(entry.disposing ? [entry.disposing] : []), ...(entry.cancelling ? [entry.cancelling] : []), ...(entry.projectionCancellation ? [entry.projectionCancellation] : []));
      if (entry.host) pending.push((async () => {
        try { await entry.host!.shutdown(); } finally { await entry.host!.settle(); }
      })());
      for (const service of entry.services) pending.push(service.settle());
    }
    for (const services of this.retainedServices.values()) for (const service of services) pending.push(service.settle());
    await this.join(pending, failures);
    do { await this.join(this.pendingWriters(), failures); }
    while (this.hasPendingWriters());
    for (const error of this.cancellationFailures) if (!failures.includes(error)) failures.push(error);
    if (failures.length) throw new AggregateError(failures, 'Registry writers did not settle cleanly; ownership must remain held.');
  }

  private pendingWriters(): Promise<unknown>[] {
    return [...this.opening.values(), ...this.lifecycleWriters, ...this.lateWriters.values(), ...[...this.entries.values()].flatMap(entry => [...entry.writers, ...(entry.cancelling ? [entry.cancelling] : []), ...(entry.projectionCancellation ? [entry.projectionCancellation] : [])])];
  }

  private hasPendingWriters(): boolean {
    return this.opening.size > 0 || this.lifecycleWriters.size > 0 || this.lateWriters.size > 0 || [...this.entries.values()].some(entry => entry.writers.size > 0 || entry.cancelling !== undefined || entry.projectionCancellation !== undefined);
  }

  private async join(operations: readonly Promise<unknown>[], failures?: unknown[], allowCancelled = false): Promise<void> {
    const errors = failures ?? [];
    for (const result of await Promise.allSettled(operations)) if (result.status === 'rejected' && !(allowCancelled && result.reason instanceof RegistryOpeningCancelled)) errors.push(result.reason);
    if (!failures && errors.length) throw new AggregateError(errors, 'Registry operation failed to settle.');
  }
}
export async function canonicalWorkingDirectory(path: string): Promise<string> {
  try {
    const cwd = await canonicalPath(parseSchema(AbsolutePathSchema, path));
    if (!(await stat(cwd)).isDirectory()) throw registryError('invalid_request', `Not a directory: ${path}`);
    return cwd;
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code === 'ENOENT') throw registryError('not_found', `Folder does not exist: ${path}`);
    if (code === 'ENOTDIR') throw registryError('invalid_request', `Not a directory: ${path}`);
    throw error;
  }
}

function moveMessage(by: MoveAuthor, fromCwd: string, toCwd: string,
  from: Awaited<ReturnType<typeof describeFolder>>, to: Awaited<ReturnType<typeof describeFolder>>, continuing: boolean): RunTrigger {
  const place = (cwd: string, branch?: string) => branch ? `${cwd} on branch ${branch}` : cwd;
  const target = place(toCwd, to.branch);
  const notice = by === 'user' ? `Notice from the session host: the user moved this session to ${target}.`
    : `Notice from the session host, not from the user: this session now runs in ${target}, as you asked.`;
  const changes = from.uncommitted ? `, which has ${from.uncommitted} uncommitted ${from.uncommitted === 1 ? 'change' : 'changes'}` : '';
  return { customType: 'felan.session-moved.v1', display: true,
    content: `${notice} Your tools now run there. The session was in ${place(fromCwd, from.branch)}${changes}.${continuing ? ' Continue the task.' : ''}`,
    details: { by, from: { cwd: fromCwd, ...(from.branch ? { branch: from.branch } : {}) },
      to: { cwd: toCwd, ...(to.branch ? { branch: to.branch } : {}), worktree: to.worktree } } };
}

function moveFailedMessage(cwd: string, oldCwd: string, error: unknown): RunTrigger {
  const reason = diagnosticMessage(error);
  return { customType: 'felan.session-move-failed.v1', display: false,
    content: `Notice from the session host, not from the user: the move to ${cwd} failed: ${reason}${/[.!?]$/u.test(reason) ? '' : '.'} This session still runs in ${oldCwd}. Continue the task.` };
}

function profileOptions(profile: DeepReadonly<SessionProfile> | undefined): Pick<RegistryOpenRequest, 'extensionPaths' | 'allowedTools' | 'extensionConfigOverrides' | 'instructions'> {
  return { ...(profile?.extensionPaths ? { extensionPaths: profile.extensionPaths } : {}), ...(profile?.allowedTools ? { allowedTools: profile.allowedTools } : {}),
    ...(profile?.extensionConfigOverrides ? { extensionConfigOverrides: profile.extensionConfigOverrides } : {}),
    ...(profile?.instructions ? { instructions: profile.instructions } : {}) };
}
function directoryOf(path: string): string { return path.slice(0, path.lastIndexOf('/')) || '/'; }
function registryError(code: string, message: string): Error & { code: string } { return Object.assign(new Error(message), { code }); }

/** Entries that add context or metadata without a model turn, so a continued run may follow them. */
function contextOnly(entry: SessionEntry): boolean {
  if (entry.type === 'message') return entry.message.role === 'bashExecution';
  return entry.type === 'custom_message' || entry.type === 'custom' || entry.type === 'label' || entry.type === 'session_info';
}

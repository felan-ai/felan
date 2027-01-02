import type { HostConfiguration, HostModel, HostSetup, HostSubscriptions, HostVoice } from './host-services.js';
import { randomUUID } from 'node:crypto';
import type { Socket } from 'node:net';
import type { ModelRuntime } from '@felan-ai/agent-core';
import { BootstrapHelloSchema, OriginSchema, ERROR_CODES, IdSchema, JsonLineDecoder, LIMITS, OPERATION_CATALOG, PresentationEventSchema, UI_CAPABILITIES, WORKSPACE_REPOSITORIES_FEATURE, canonicalRequestPayload, isRemoteWorkspaceOperation, parseClientEnvelope, parseControlRequest, parseControlResponse, parseRemoteCommand,
  parseSchema, type ClientEnvelope, type HostBlocked, type HostHeld, type Interaction, type Operation, type OperationParams, type OperationResult, type Origin, type Response } from '@felan-ai/session-protocol';
import { AdmissionWithdrawn, OrderedAdmission, SAFETY_BYTES, deferredResponse, diagnosticMessage, type AdmittedCommand, type AdmissionHandler, type AdmissionOutcome } from './admission.js';
import { accepted, commandError, SessionCommands, type RemoteControl, type RemoteWorkspaceAccess, type RootPreparation } from './commands.js';
import { SessionFanout } from './fanout.js';
import { listenLocalIpc, type LocalIpcListener } from './ipc.js';
import type { SessionRegistry } from './registry.js';
import { assertTargetIdentity, protocolTarget } from './target.js';
import type { BrokerClient } from './broker.js';
import type { DeepReadonly } from './control-store.js';
import type { HostLifecycle, HostMode } from './lifecycle.js';
import type { HostCompositionInfo } from './host-config.js';
import { headlessJsonEvent } from './headless-json.js';
import type { WorkspaceService } from '../workspace/index.js';
import type { createRegistryWorkspace } from '../workspace/registry.js';
import type { WorkspaceLog } from './operational-log.js';
import type { WorkspaceSocketChannel } from './workspace-socket.js';

type Kind = OperationParams<'hello'>['kind'];
const workspaceOperations = ['workspace.open', 'workspace.send', 'workspace.close'] as const;
type WorkspaceCommand = Extract<ClientEnvelope, { op: typeof workspaceOperations[number] }>;
export interface RemoteSubmission {
  user?: string; command: string; requireRetained?: boolean; channel?: { provider: string }; automation?: { source: string }; sessionId?: string;
  interactionKinds?: OperationParams<'hello'>['interactionKinds'];
  workspace?: RemoteWorkspaceAccess;
}
/** @internal */
export interface BrokerDispatchPort {
  interactionKinds: OperationParams<'hello'>['interactionKinds'];
  dispatch(command: AdmittedCommand, client: { principal: string; kind: Kind; attachment: string;
    interactionKinds: OperationParams<'hello'>['interactionKinds'];
    capabilities?: OperationParams<'hello'>['capabilities'] }): AdmissionOutcome | Promise<AdmissionOutcome>;
  dispatchRemote?(command: AdmittedCommand, requester: { user?: string; command: string;
    interactionKinds: OperationParams<'hello'>['interactionKinds'] }): AdmissionOutcome | Promise<AdmissionOutcome>;
  connected?(client: BrokerClient): void;
  attached?(attachment: string, session: string): void;
  detached?(attachment: string, session: string): void;
  disconnected?(attachment: string): void;
  observe?(interaction: DeepReadonly<Interaction>): void;
  pending?(): DeepReadonly<Interaction[]>;
  canReceive?(attachment: string, interaction: DeepReadonly<Interaction>): boolean;
}
export interface SessionServerOptions {
  registry: SessionRegistry;
  configuration: HostConfiguration;
  models: Pick<ModelRuntime, 'getAvailable'>;
  version: string;
  composition?: HostCompositionInfo;
  setup?: HostSetup;
  subscriptions?: HostSubscriptions;
  voice?: HostVoice;
  model?: HostModel;
  prepareOpenInteraction?(id: string, client: string, signal: AbortSignal): () => Promise<void>;
  broker?: BrokerDispatchPort;
  management?: { lifecycle: HostLifecycle; logs(params: OperationParams<'host.logs'>): OperationResult<'host.logs'> };
  setupNeeds?(): OperationResult<'host.status'>['setupNeeds'] | Promise<OperationResult<'host.status'>['setupNeeds']>;
  workspaceLog?: WorkspaceLog;
  providersBusy?(): boolean;
  currentComposition?(): Promise<HostCompositionInfo>;
  prepareRoot?(request: { cwd: string; extensions?: readonly string[] }, caller: { recipient?: string; signal: AbortSignal }): Promise<RootPreparation>;
}
interface RootPreparationWork { payload: string; work: Promise<RootPreparation> }
interface Attachment { id: string; detach(): void }
interface Connection {
  id: string;
  socket: Socket;
  out: SessionFanout;
  kind?: Kind;
  closed: boolean;
  pending: number;
  /** Control requests still waiting for their answer; a hold can wait minutes for a step to end. */
  controls: number;
  /** The wait for a hello has passed. */
  overdue?: boolean;
  bytes: number;
  attachments: Map<string, Attachment>;
  workspaceChannels: Map<string, WorkspaceSocketChannel>;
  interactionKinds: OperationParams<'hello'>['interactionKinds'];
  capabilities: NonNullable<OperationParams<'hello'>['capabilities']>;
  lifetime: AbortController;
}

export class SessionServer {
  private readonly connections = new Set<Connection>();
  private readonly admission: OrderedAdmission;
  private readonly commands: SessionCommands;
  private listener?: LocalIpcListener;
  private stopped = false;
  private starting = false;
  private sealed = false;
  private readonly pendingReceives = new Set<Promise<unknown>>();
  private readonly rootPreparations = new Map<string, RootPreparationWork>();
  private readonly lifetime = new AbortController();
  private receiveFailure: unknown;
  private unwatch = () => {};
  private unbindCommands = () => {};
  private unbindInvalidation = () => {};
  private unbindBroker = () => {};
  private remote: RemoteControl | undefined;
  setRemote(remote: RemoteControl): void { this.remote = remote; this.commands.setRemote(remote); }
  readonly principal: string;
  private workspace?: Promise<ReturnType<typeof createRegistryWorkspace>>;
  private closing: Promise<void> | undefined;

  constructor(private readonly options: SessionServerOptions) {
    const { registry } = options; registry.assertAdmission();
    this.principal = parseSchema(IdSchema, `local:${registry.options.owner.target.principal}:${registry.options.owner.target.namespaceId}`);
    this.commands = new SessionCommands({ ...options, invalidated: revisions => this.invalidate(revisions) });
    this.admission = new OrderedAdmission(registry.options.store, { committed: revisions => this.invalidateConnections(revisions), dispatched: revisions => registry.publishCommitted(revisions) });
    this.unbindCommands = registry.bindCommandDispatcher(() => true);
    this.unbindInvalidation = registry.subscribeInvalidation(revisions => this.invalidate(revisions));
    this.unbindBroker = registry.subscribeInteractions(interaction => {
      options.broker?.observe?.(interaction);
      if (interaction.scope.kind === 'host') {
        for (const connection of this.connections) this.sendInteraction(connection, interaction);
      }
    });
  }

  async start(): Promise<void> {
    if (this.listener || this.stopped || this.starting) throw new Error('Session server is already started or closed.');
    this.starting = true;
    try {
      this.listener = await listenLocalIpc(this.options.registry.options.owner, socket => this.acceptLocalConsole(socket));
      if (this.stopped) { this.listener.close(); throw new Error('Session server closed during startup.'); }
      this.options.registry.options.owner.assertCurrent();
      this.unwatch = this.options.registry.options.owner.onLost(() => { void this.close().catch(() => {}); });
    } catch (error) { await this.close(); throw error; }
    finally { this.starting = false; }
  }

  close(): Promise<void> {
    if (this.closing) return this.closing;
    this.stopped = true; this.lifetime.abort(); this.unwatch(); this.listener?.close();
    for (const connection of [...this.connections]) connection.out.close();
    this.unbindCommands(); this.unbindInvalidation(); this.unbindBroker();
    return this.closing = this.workspace?.then(binding => binding.close(), () => {}) ?? Promise.resolve();
  }

  async getWorkspace(): Promise<WorkspaceService> {
    if (this.stopped) throw commandError('unavailable', 'The workspace service is closed.');
    const binding = await (this.workspace ??= import('../workspace/registry.js').then(({ createRegistryWorkspace }) =>
      createRegistryWorkspace(this.options.registry, this.options.model, this.lifetime.signal)));
    if (this.stopped) throw commandError('unavailable', 'The workspace service is closed.');
    return binding.workspace;
  }

  sealCommands(): void { this.sealed = true; }

  async settleCommands(): Promise<void> {
    while (this.pendingReceives.size) {
      await Promise.allSettled([...this.pendingReceives]);
    }
    if (this.receiveFailure) throw new Error('Server commands did not settle cleanly.');
  }

  private trackReceive<T>(work: Promise<T>): Promise<T> {
    this.pendingReceives.add(work);
    void work.then(() => this.pendingReceives.delete(work), error => { this.pendingReceives.delete(work); this.receiveFailure ??= error; });
    return work;
  }

  hasRemoteRequest(id: string): boolean {
    return this.options.registry.options.store.request(id) !== undefined;
  }

  submitRemote(request: ClientEnvelope, remote: RemoteSubmission): Promise<Response> {
    return this.trackReceive(this.receiveRemote(request, remote));
  }

  private async receiveRemote(value: ClientEnvelope, remote: RemoteSubmission): Promise<Response> {
    let admissionAttempt = false; let refused = false;
    let preparing: RootPreparationWork | undefined; let ownsPreparation = false;
    try {
      const request = parseClientEnvelope(value);
      if (request.op === 'workspace.open') throw commandError('unsupported_operation');
      const workspace = isRemoteWorkspaceOperation(request.op) ? remote.workspace : undefined;
      if (!workspace && !['sessions.create', 'prompt', 'steer', 'follow_up', 'cancel', 'interaction.answer', 'set_model', 'set_thinking', 'command.invoke', 'compact'].includes(request.op)) {
        throw commandError('forbidden');
      }
      if (workspace) workspace.authorize();
      const user = remote.user === undefined ? undefined : parseSchema(IdSchema, remote.user); const commandId = parseSchema(IdSchema, remote.command);
      const origin: Origin = parseSchema(OriginSchema, remote.automation ? { kind: 'automation', source: remote.automation.source }
        : remote.channel ? { kind: 'channel', provider: remote.channel.provider, ...(user ? { user } : {}), command: commandId }
        : { kind: 'web', user, command: commandId });
      if (remote.sessionId !== undefined) {
        if (request.op !== 'sessions.create') throw commandError('invalid_request');
        parseRemoteCommand({ op: 'sessions.create', params: { project: 'remote', sessionId: remote.sessionId } });
      }
      const retained = this.hasRemoteRequest(request.id);
      if (remote.requireRetained && !retained) throw commandError('indeterminate');
      if (this.admissionClosed() && !retained) { refused = true; throw commandError('busy'); }
      if (request.op === 'sessions.create' && request.params.extensions !== undefined) throw commandError('forbidden');
      if (request.op === 'host.worktrees.list') return await this.commands.read(request, undefined, this.lifetime.signal, workspace);
      if (request.session && !retained) {
        if (this.options.registry.options.store.findSessionMetadata(request.session)?.deletedAt !== undefined) throw commandError('not_found');
        await this.options.registry.restore(request.session);
      }
      let rootPreparation: RootPreparation | undefined;
      if (request.op === 'sessions.create' && !retained && this.options.prepareRoot) {
        ({ preparing, ownsPreparation } = this.startRootPreparation(request, { signal: this.lifetime.signal }));
        rootPreparation = await preparing.work;
      }
      if (remote.requireRetained && !this.hasRemoteRequest(request.id)) throw commandError('indeterminate');
      admissionAttempt = true;
      // Retries retain their identity across reconnects and token rotation, unlike a connection or host token.
      const response = await this.admission.submit(value, user ? `web:${user}` : `remote:${commandId}`, async admitted => {
        try {
          if (this.admissionClosed()) throw commandError('busy');
          if (request.op === 'interaction.answer') {
            if (!this.options.broker?.dispatchRemote) throw commandError('unavailable');
            return await this.options.broker.dispatchRemote(admitted, { ...(user ? { user } : {}), command: commandId, interactionKinds: remote.interactionKinds ?? [] });
          }
          return await this.commands.prepare(admitted, { origin, remote: { ...(remote.sessionId ? { sessionId: remote.sessionId } : {}), ...(workspace ? { workspace } : {}) },
            ...(rootPreparation ? { rootPreparation } : {}),
            ...(request.op === 'session.move' && this.options.prepareRoot ? { prepareMoveRoot: cwd => this.options.prepareRoot!({ cwd }, { signal: this.lifetime.signal }) } : {}),
          });
        } catch (error) {
          // The remote command stays claimed, so the request must not keep a final outcome that a later claim would replay.
          if (this.admissionClosed() && error !== null && typeof error === 'object' && 'code' in error && error.code === 'busy') {
            refused = true; throw new AdmissionWithdrawn(error);
          }
          throw error;
        }
      });
      return refused && response.outcome === 'rejected' && !this.hasRemoteRequest(request.id) ? deferredResponse(response) : response;
    } catch (error) {
      const dispatched = admissionAttempt && this.options.registry.options.store.request(value.id)?.phase === 'dispatch_intent';
      if (error && typeof error === 'object' && 'code' in error && error.code === 'indeterminate') {
        return { v: 1, re: value.id, outcome: 'indeterminate', error: { code: 'indeterminate', message: 'The retained remote request is unavailable. Inspect the session before retrying.', retryable: false } };
      }
      const response = rejected(value.id, error, dispatched);
      return refused && response.outcome === 'rejected' ? deferredResponse(response) : response;
    } finally {
      if (ownsPreparation && this.rootPreparations.get(value.id) === preparing) this.rootPreparations.delete(value.id);
    }
  }

  private startRootPreparation(request: Extract<ClientEnvelope, { op: 'sessions.create' | 'session.import' }>,
    caller: { recipient?: string; signal: AbortSignal }): { preparing: RootPreparationWork; ownsPreparation: boolean } {
    const payload = canonicalRequestPayload(request);
    const pending = this.rootPreparations.get(request.id);
    if (pending) {
      if (pending.payload !== payload) throw commandError('request_conflict');
      return { preparing: pending, ownsPreparation: false };
    }
    if (this.rootPreparations.size >= LIMITS.inflightRequests) throw commandError('request_capacity');
    const params = { cwd: request.params.cwd, ...(request.op === 'sessions.create' && request.params.extensions !== undefined ? { extensions: request.params.extensions } : {}) };
    const preparing = { payload, work: this.options.prepareRoot!(params, caller) };
    this.rootPreparations.set(request.id, preparing);
    return { preparing, ownsPreparation: true };
  }

  async requestManagement(request: Extract<ClientEnvelope, { op: 'host.stop' | 'host.restart' }>): Promise<Response> {
    if (!this.options.management || this.sealed) throw commandError('unavailable');
    const response = await this.trackReceive(this.admission.submit(request, this.principal, command => this.options.management!.lifecycle.prepare(command)));
    this.options.management.lifecycle.afterResponse(request.id, response.outcome === 'accepted');
    return response;
  }

  invalidate(revisions: Readonly<Record<string, number>>): void {
    this.invalidateConnections(revisions);
  }

  private invalidateConnections(revisions: Readonly<Record<string, number>>): void {
    const store = this.options.registry.options.store;
    for (const [id, revision] of Object.entries(revisions)) {
      if (!Number.isSafeInteger(revision) || revision < 0 || store.sessionMetadata(id).revision < revision) throw new Error('Invalidation must name an actual committed revision.');
    }
    const close: Connection[] = [];
    for (const connection of this.connections) {
      const affected = Object.keys(revisions).flatMap(id => connection.attachments.get(id) ?? []);
      if (!affected.length) continue;
      close.push(connection);
    }
    for (const connection of close) connection.out.close('resync_required');
  }

  private acceptLocalConsole(socket: Socket): void {
    if (this.stopped) { socket.destroy(); return; }
    const connection: Connection = { id: randomUUID(), socket, closed: false, pending: 0, controls: 0, bytes: 0, attachments: new Map(), workspaceChannels: new Map(),
      interactionKinds: [], capabilities: [], lifetime: new AbortController(),
      out: new SessionFanout({ write: (data, done) => socket.write(data, done), close: reason => {
        if (connection.closed) return;
        connection.closed = true;
        connection.lifetime.abort();
        for (const channel of connection.workspaceChannels.values()) channel.close(reason === 'closed' ? 'socket_closed' : reason);
        connection.workspaceChannels.clear();
        this.options.setup?.disconnected(connection.id);
        for (const attachment of connection.attachments.values()) attachment.detach();
        this.options.broker?.disconnected?.(connection.id);
        connection.attachments.clear(); this.connections.delete(connection);
        if (reason === 'transport_error') socket.destroy();
        else {
          const timeout = setTimeout(() => socket.destroy(), 1_000);
          timeout.unref(); socket.once('close', () => clearTimeout(timeout));
          socket.end();
        }
      } }) };
    this.connections.add(connection);
    const decoder = new JsonLineDecoder();
    const deadline = setTimeout(() => { connection.overdue = true; this.closeUnidentified(connection); }, 2_000);
    deadline.unref();
    socket.on('drain', () => connection.out.drain());
    socket.on('error', () => connection.out.close('transport_error'));
    socket.on('close', () => { clearTimeout(deadline); connection.out.close(); });
    socket.on('end', () => {
      try { decoder.finish(); } catch { connection.out.close('resync_required'); }
    });
    socket.on('data', (bytes: Buffer) => {
      try {
        this.options.registry.options.owner.assertCurrent();
        for (const frame of decoder.push(bytes)) {
          if (connection.closed) break;
          this.trackReceive(this.receive(connection, frame));
        }
      } catch { connection.out.close('resync_required'); }
    });
  }

  /** A socket that sent no hello closes once the wait for one has passed and no control request on it awaits an answer. */
  private closeUnidentified(connection: Connection): void {
    if (connection.overdue && !connection.kind && !connection.controls) connection.out.close();
  }

  private async receive(connection: Connection, frame: unknown): Promise<void> {
    let id: string | undefined; let size = 0; let counted = false; let admissionAttempt = false;
    let rootPreparation: RootPreparation | undefined;
    let preparing: RootPreparationWork | undefined;
    let ownsPreparation = false;
    const deferred: Array<Readonly<Record<string, number>>> = [];
    const invalidateAfterSend = () => { for (const revisions of deferred.splice(0)) this.invalidate(revisions); };
    const submit = (request: unknown, handler?: AdmissionHandler) => {
      return this.admission.submit(request, this.principal, handler, revisions => {
        this.invalidateConnections(revisions);
        if (connection.closed) throw commandError('resync_required');
      });
    };
    try {
      if (frame === null || typeof frame !== 'object') throw commandError('invalid_request');
      id = parseSchema(IdSchema, 'id' in frame ? frame.id : undefined);
      if (connection.closed) return;
      if (this.sealed && this.options.management?.lifecycle.state !== 'blocked'
        && !('control' in frame && 'op' in frame && frame.op === 'host.status')) throw commandError('busy');
      if ('control' in frame) {
        const request = parseControlRequest(frame);
        assertTargetIdentity(this.options.registry.options.owner.target, request.params.expected, this.options.registry.options.owner.identity);
        let result: Response | undefined;
        if (request.op !== 'host.status' && this.options.management) {
          const command = parseClientEnvelope({ v: 1, id: request.id, op: request.op, params: request.params });
          connection.controls++;
          try { result = await submit(command, admitted => this.options.management!.lifecycle.prepare(admitted)); }
          catch (error) { result = this.options.management.lifecycle.state === 'blocked'
            ? rejected(id, this.options.management.lifecycle.blockedError()) : rejected(id, error, true); }
          finally { connection.controls--; }
        }
        const response = { control: 1, re: id, identity: this.options.registry.options.owner.identity, daemonVersion: this.options.version, supportedProtocol: 1,
          state: this.options.management?.lifecycle.state ?? 'ready',
          ...this.lifecycleDetail(),
          ...(request.op === 'host.status' || result?.outcome === 'accepted' ? { outcome: 'accepted' }
            : { outcome: 'rejected', error: result ? result.error : { code: 'unavailable', message: 'Host management is unavailable.', retryable: false } }) };
        connection.out.send(parseControlResponse(response), () => {
          invalidateAfterSend(); this.options.management?.lifecycle.afterResponse(request.id, result?.outcome === 'accepted');
          this.closeUnidentified(connection);
        }); return;
      }
      if ('op' in frame && frame.op === 'hello') {
        const bootstrap = parseSchema(BootstrapHelloSchema, frame);
        if (bootstrap.v !== 1 || bootstrap.params.protocol !== 1) {
          connection.out.send(parseControlResponse({ control: 1, re: id, identity: this.options.registry.options.owner.identity, daemonVersion: this.options.version,
            supportedProtocol: 1, state: 'ready', outcome: 'mismatch' })); return;
        }
      }
      const request = parseClientEnvelope(frame);
      if (request.op === 'hello') { await this.hello(connection, request); return; }
      if (!connection.kind) throw commandError('forbidden');
      if (request.op === 'ui.action' && !connection.capabilities.includes('ui.action')) throw commandError('unavailable');
      const workspaceCleanup = request.op === 'workspace.close' || (request.op === 'workspace.send' && request.params.message.type === 'ack');
      const safety = workspaceCleanup || ['cancel', 'executions.cancel', 'close', 'session.move.cancel', 'interaction.answer', 'processes.stop', 'host.stop', 'host.restart', 'host.setup.cancel'].includes(request.op);
      size = Buffer.byteLength(JSON.stringify(request));
      if (connection.pending >= LIMITS.inflightRequests - (safety ? 0 : 1) || connection.bytes + size > LIMITS.unsentBytes - (safety ? 0 : SAFETY_BYTES)) throw commandError('request_capacity');
      connection.pending++; connection.bytes += size; counted = true;
      const durable = OPERATION_CATALOG[request.op].storage === 'durable';
      const retained = durable && this.options.registry.options.store.request(request.id) !== undefined;
      if (this.stopping() && !retained && !workspaceCleanup
        && !['host.status', 'remote.status', 'host.logs', 'host.stop', 'host.restart', 'cancel', 'close', 'session.move.cancel', 'executions.cancel', 'processes.stop', 'interaction.answer', 'detach', 'host.setup.read', 'host.setup.cancel'].includes(request.op)) throw this.stoppingError();
      if (request.op === 'workspace.open' || request.op === 'workspace.send' || request.op === 'workspace.close') {
        await this.workspaceRequest(connection, request); return;
      }
      if (request.op === 'attach') {
        await this.attach(connection, request); return;
      }
      if (request.op === 'detach') {
        const attachment = connection.attachments.get(request.session);
        if (!attachment || attachment.id !== request.params.attachmentId) throw commandError('forbidden');
        attachment.detach(); connection.attachments.delete(request.session);
        this.options.broker?.detached?.(connection.id, request.session);
        connection.out.send(accepted(request, {})); return;
      }
      const recipient = connection.kind === 'tui' && connection.interactionKinds.includes('select') ? connection.id : undefined;
      const rootCaller = { ...(recipient ? { recipient } : {}), signal: connection.lifetime.signal };
      if ((request.op === 'sessions.create' || request.op === 'session.import') && !retained && this.options.prepareRoot) {
        ({ preparing, ownsPreparation } = this.startRootPreparation(request, rootCaller));
        rootPreparation = await preparing.work;
        if (connection.closed) return;
      }
      if (request.session && !retained && this.options.registry.options.store.findSessionMetadata(request.session)?.deletedAt !== undefined
        && request.op !== 'session.delete') throw commandError('not_found');
      const unattached = request.op === 'session.delete' || request.op === 'session.reload' || request.op === 'session.move' || request.op === 'session.move.cancel';
      if (request.session && !retained && !unattached && !connection.attachments.has(request.session)) throw commandError('forbidden');
      // A close during a move must not wait for the reopening that the close itself cancels.
      if (request.session && !retained && !unattached && !(request.op === 'close' && this.options.registry.isMoving(request.session))) await this.options.registry.restore(request.session);
      if (request.op === 'host.status') { connection.out.send(await this.status(request)); return; }
      if (request.op === 'host.logs' && this.options.management) { connection.out.send(accepted(request, this.options.management.logs(request.params))); return; }
      if (request.op === 'host.setup.answer' || request.op === 'host.setup.cancel') {
        if (!this.options.setup) throw commandError('unavailable');
        if (request.op === 'host.setup.answer') await this.options.setup.answer(request.params.jobId, request.params.promptId, request.params.text, connection.id);
        else this.options.setup.cancel(request.params.jobId, connection.id);
        connection.out.send(accepted(request, {})); return;
      }
      if (!durable) { connection.out.send(await this.commands.read(request, connection.id, connection.lifetime.signal)); return; }
      const attachment = request.session && connection.attachments.get(request.session);
      const origin = { kind: connection.kind, attachment: attachment ? attachment.id : connection.id };
      admissionAttempt = true;
      const response = await submit(frame, !this.available(connection.capabilities).includes(request.op) ? undefined : command => {
        if ((request.op === 'host.stop' || request.op === 'host.restart') && this.options.management) return this.options.management.lifecycle.prepare(command);
        if (this.stopping() && !safety) throw this.stoppingError();
        if (request.op === 'interaction.answer') return this.options.broker!.dispatch(command, { principal: this.principal, kind: connection.kind!, attachment: connection.id,
          interactionKinds: [...connection.interactionKinds], capabilities: [...connection.capabilities] });
        return this.commands.prepare(command, { origin, signal: connection.lifetime.signal, ...(rootPreparation ? { rootPreparation } : {}),
          ...(request.op === 'session.move' && this.options.prepareRoot ? { prepareMoveRoot: cwd => this.options.prepareRoot!({ cwd }, rootCaller) } : {}),
          invalidateAfterResponse: revisions => deferred.push(revisions) });
      });
      connection.out.send(response, () => { invalidateAfterSend(); this.options.management?.lifecycle.afterResponse(request.id, response.outcome === 'accepted'); });
    } catch (error) {
      let ambiguous = admissionAttempt;
      if (admissionAttempt && id) {
        try { ambiguous = this.options.registry.options.store.request(id)?.phase === 'dispatch_intent'; }
        catch {}
      }
      if (id) connection.out.send(rejected(id, error, ambiguous), invalidateAfterSend);
      else connection.out.close('resync_required');
    } finally {
      if (ownsPreparation && id && this.rootPreparations.get(id) === preparing) this.rootPreparations.delete(id);
      if (counted) { connection.pending--; connection.bytes -= size; }
    }
  }

  private async workspaceRequest(connection: Connection, request: WorkspaceCommand): Promise<void> {
    const channels = connection.workspaceChannels;
    if (request.op === 'workspace.open') {
      const [workspace, { WorkspaceSocketChannel }] = await Promise.all([this.getWorkspace(), import('./workspace-socket.js')]);
      if (connection.closed) return;
      if (this.admissionClosed()) throw this.stoppingError();
      if (channels.size >= LIMITS.inflightRequests) throw commandError('request_capacity');
      const channel = randomUUID();
      channels.set(channel, new WorkspaceSocketChannel(channel, connection.out, workspace, request.session, this.options.workspaceLog));
      connection.out.send(accepted(request, { channel })); return;
    }
    const { channel } = request.params;
    const stream = channels.get(channel);
    if (!stream) throw commandError('forbidden');
    if (request.op === 'workspace.close') {
      channels.delete(channel); stream.close('client_closed');
      connection.out.send(accepted(request, {})); return;
    }
    let frame;
    try { frame = stream.receive(request.params.message); }
    catch (error) {
      channels.delete(channel); stream.close('invalid_message'); throw error;
    }
    if (connection.out.send(accepted(request, {})) && frame) await stream.call(frame);
  }

  /** Safety operations stay available while admission is closed. */
  private stopping(): boolean {
    const state = this.options.management?.lifecycle.state;
    return state === 'draining' || state === 'blocked' || state === 'stopped';
  }

  private stoppingError(): Error {
    const lifecycle = this.options.management?.lifecycle;
    return lifecycle?.state === 'blocked' ? lifecycle.blockedError(true) : commandError('busy');
  }

  private available(capabilities: readonly string[] = []): Operation[] {
    const operations: Operation[] = ['hello', 'host.status', 'attach', 'detach', ...workspaceOperations, ...this.commands.operations];
    if (this.remote) operations.push('remote.status', 'remote.configure');
    if (this.options.management) operations.push('host.stop', 'host.restart', 'host.logs');
    if (this.options.broker) operations.push('interaction.answer');
    return operations.filter(op => op !== 'ui.action' || capabilities.includes('ui.action'));
  }

  private async hello(connection: Connection, request: Extract<ClientEnvelope, { op: 'hello' }>): Promise<void> {
    if (connection.kind) throw commandError('invalid_request');
    if (JSON.stringify(request.params.target) !== JSON.stringify(protocolTarget(this.options.registry.options.owner.target))) throw commandError('target_mismatch');
    connection.kind = request.params.kind;
    connection.capabilities = UI_CAPABILITIES.filter(capability => request.params.capabilities?.includes(capability));
    connection.interactionKinds = this.options.broker?.interactionKinds.filter(kind => request.params.interactionKinds.includes(kind)) ?? [];
    this.options.broker?.connected?.({ principal: this.principal, kind: connection.kind, attachment: connection.id, sessions: [],
      interactionKinds: [...connection.interactionKinds] });
    const composition = await this.currentComposition();
    connection.out.send(accepted(request, { attachmentId: connection.id, principal: this.principal, daemonVersion: this.options.version, protocol: 1,
      identity: this.options.registry.options.owner.identity, ...(composition ? { composition } : {}), operations: this.available(connection.capabilities),
      interactionKinds: connection.interactionKinds, capabilities: connection.capabilities, features: [WORKSPACE_REPOSITORIES_FEATURE] }));
    for (const interaction of this.options.broker?.pending?.() ?? []) this.sendInteraction(connection, interaction);
  }

  private sendInteraction(connection: Connection, interaction: DeepReadonly<Interaction>): void {
    if (connection.closed || !connection.kind
      || !connection.interactionKinds.includes(interaction.request.kind)) return;
    // Session questions reach attached clients through their session projection.
    if (interaction.scope.kind === 'session') return;
    if (this.options.broker?.canReceive) {
      if (!this.options.broker.canReceive(connection.id, interaction)) return;
    } else if (interaction.scope.kind === 'host' || interaction.authority !== undefined) return;
    connection.out.send({ v: 1, interaction });
  }

  private async status(request: ClientEnvelope): Promise<Response> {
    const rows = this.options.registry.listed();
    const composition = await this.currentComposition();
    const activity = await this.activity();
    return accepted(request, { state: this.options.management?.lifecycle.state ?? 'ready', identity: this.options.registry.options.owner.identity, daemonVersion: this.options.version, protocol: 1,
      ...this.lifecycleDetail(),
      ...(composition ? { composition } : {}),
      active: { sessions: rows.filter(row => row.state === 'open').length, runs: activity.runs, work: activity.work,
        attachments: [...this.connections].reduce((sum, connection) => sum + connection.attachments.size, 0), workByKind: activity.workByKind },
      setupNeeds: await this.options.setupNeeds?.() ?? [] });
  }

  /**
   * Runs plus everything a restart would interrupt: busy sessions (including child executions), in-flight runtime operations and
   * live processes, unanswered host questions and busy providers.
   */
  async activity(): Promise<{ runs: number; work: number; workByKind: { sessions: number; processes: number; interactions: number; providers: number };
    blocking: { questions: number; processes: number } }> {
    const { registry } = this.options;
    // A draft gets listed only once its first message is projected, but a run in it is already active.
    const runs = registry.list().filter(row => ['running', 'waiting', 'cancelling'].includes(row.run.state)).length;
    const waiting = (this.options.broker?.pending?.() ?? registry.options.store.interactions()).filter(item => item.state === 'waiting');
    const interactions = waiting.filter(item => item.scope.kind === 'host').length;
    const { sessions, processes } = await registry.activeWorkByKind();
    const providers = Number(this.options.providersBusy?.() ?? false);
    return { runs, work: sessions + processes + interactions + providers, workByKind: { sessions, processes, interactions, providers },
      blocking: { questions: waiting.length, processes: await registry.processes.liveCount() } };
  }

  /** True once a stop, restart or hold closed admission; remote commands rejected then are retried by the next claim. */
  admissionClosed(): boolean { return this.stopped || this.sealed || this.stopping(); }

  private lifecycleDetail(): { blocked?: HostBlocked; held?: HostHeld; stopModes?: HostMode[]; holdsRuns?: true } {
    const lifecycle = this.options.management?.lifecycle;
    return { ...(lifecycle?.blocked ? { blocked: lifecycle.blocked } : {}), ...(lifecycle?.held ? { held: lifecycle.held } : {}),
      ...(lifecycle ? { stopModes: lifecycle.modes } : {}), ...(lifecycle?.holdsRuns ? { holdsRuns: true as const } : {}) };
  }

  private async currentComposition(): Promise<HostCompositionInfo | undefined> {
    if (!this.options.composition) return undefined;
    try {
      const current = await this.options.currentComposition?.();
      if (!current) return this.options.composition;
      return { ...this.options.composition, configDigest: current.configDigest,
        ...(current.providerDigest !== this.options.composition.providerDigest ? { restartRequired: true } : {}) };
    } catch { return { ...this.options.composition, restartRequired: true }; }
  }

  private async attach(connection: Connection, request: Extract<ClientEnvelope, { op: 'attach' }>): Promise<void> {
    const { registry } = this.options;
    assertTargetIdentity(registry.options.owner.target, request.params.expected, registry.options.owner.identity);
    if (!registry.options.store.findSessionMetadata(request.session)) {
      await registry.adopt(request.session, {
        ...(request.params.requirePolicy === 'acp-strict' ? { policy: { mode: 'acp-strict', generation: 0 } } : {}) }, request.params.sessionDir);
      if (connection.closed) return;
    }
    await registry.restore(request.session);
    if (connection.closed) return;
    if (request.params.requirePolicy === 'acp-strict') registry.tightenPolicy(registry.options.store.sessionMetadata(request.session).root);
    const binding = await registry.attach(request.session, { principal: this.principal, kind: connection.kind! });
    if (connection.closed) { registry.detach(request.session, binding.attachment); return; }
    connection.attachments.get(request.session)?.detach();
    let unsubscribe = () => {};
    let unsubscribeJson = () => {};
    let unsubscribeResident = () => {};
    const attachment: Attachment = { id: binding.attachment, detach: () => { unsubscribe(); unsubscribeJson(); unsubscribeResident(); registry.detach(request.session, binding.attachment); } };
    connection.attachments.set(request.session, attachment);
    this.options.broker?.attached?.(connection.id, request.session);
    try {
      unsubscribe = connection.out.attach({ subscribe: listener => registry.subscribe(request.session, listener), snapshot: () => registry.projection(request.session).snapshot() },
        snapshot => {
          try { return accepted(request, { attachmentId: binding.attachment, snapshot }); }
          catch (error) { throw commandError('unavailable', `Invalid attach snapshot: ${diagnosticMessage(error)}`); }
        });
      if (!connection.closed && connection.capabilities.includes('native.events')) {
        const session = registry.binding(request.session)!.runtime.session; let sequence = 0;
        const publish = (value: unknown) => {
          try {
            const json = JSON.stringify(value);
            connection.out.send(parseSchema(PresentationEventSchema, { v: 1, session: request.session,
              presentationEvent: { sequence: sequence++, data: JSON.parse(json) } }));
          } catch { connection.out.close('resync_required'); }
        };
        const header = session.sessionManager.getHeader(); if (header) publish(header);
        const bind = () => {
          unsubscribeJson();
          if (!connection.closed) unsubscribeJson = registry.binding(request.session)!.runtime.session.subscribe(event => {
            try { publish(headlessJsonEvent(event)); } catch { connection.out.close('resync_required'); }
          });
        };
        if (!connection.closed) {
          bind();
          unsubscribeResident = registry.observe(() => {}, id => { if (id === request.session) bind(); });
        }
      }
    } catch (error) {
      attachment.detach(); connection.attachments.delete(request.session);
      this.options.broker?.detached?.(connection.id, request.session);
      throw error;
    }
  }
}

function rejected(id: string, error: unknown, admissionAttempt = false): Response {
  const candidate: unknown = error !== null && typeof error === 'object' && 'code' in error ? error.code : undefined;
  const code = typeof candidate === 'string' && (candidate === 'host_blocked' || (ERROR_CODES as readonly string[]).includes(candidate)) ? candidate : 'unavailable';
  return { v: 1, re: id, outcome: admissionAttempt && !['request_conflict', 'stale_request'].includes(code) ? 'indeterminate' : 'rejected',
    error: { code, message: diagnosticMessage(error), retryable: false } };
}

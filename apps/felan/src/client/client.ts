import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { setTimeout as wait } from 'node:timers/promises';
import { WorkspaceClient } from '@felan-ai/session-client';
import {
  CONTROL_VERSION, LIMITS, OPERATION_CATALOG, PROTOCOL_VERSION, canonicalRequestPayload, encodeFrame,
  parseClientEnvelope, parseControlRequest, parseControlResponse, parseServerEnvelope,
  type ClientEnvelope, type ControlRequest, type ControlResponse, type DaemonIdentity, type Interaction,
  type Operation, type OperationParams, type OperationResult, type PresentationEvent, type Response, type ResponseFor, type WorkspaceMessage,
} from '@felan-ai/session-protocol';
import { spawnDetachedDaemon, windowsProcessElevated } from '@felan-ai/daemon/client';
import { assertTargetIdentity, protocolTarget, resolveDaemonTarget, type DaemonTarget, type ResolvedDaemonTarget } from '@felan-ai/daemon/client';
import { waitForDaemonStop } from './daemon-stop.js';
import { createSessionState, reduceSession, type SessionState } from './reducer.js';
import { ELEVATED_DAEMON_WARNING, diagnosticText, type AttachTrigger, type BlockedReason, type ClientDiagnostic } from './diagnostics.js';
import type { AttachmentState, Sessions } from './sessions.js';
import { localConnector, type ClientTransport, type TransportConnector } from './transport.js';
import { WorkspaceSocketTransport } from './workspace-socket.js';

export { WorkspaceClient, WorkspaceError, type WorkspaceState } from '@felan-ai/session-client';
export type { WorkspaceAccess, WorkspaceAccessSetting, WorkspaceCapabilities } from '@felan-ai/session-protocol';
export type { AttachmentState } from './sessions.js';

interface LocalAttachmentState extends AttachmentState {
  readonly state: SessionState;
}

export function newRequestId(now = Date.now()): string {
  if (!Number.isSafeInteger(now) || now < 0 || now > 0xffffffffffff) throw new Error('Invalid request timestamp');
  const bytes = randomBytes(16);
  bytes.writeUIntBE(now, 0, 6);
  bytes[6] = (bytes[6]! & 15) | 0x70;
  bytes[8] = (bytes[8]! & 63) | 0x80;
  const hex = bytes.toString('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export type RequestState =
  | { status: 'pending'; id: string; op: Operation; attempts: number }
  | { status: 'accepted' | 'rejected' | 'indeterminate'; id: string; op: Operation; attempts: number; response: Response };
export interface SessionClientOptions {
  target: DaemonTarget;
  clientVersion: string;
  expectedDaemonVersion?: string;
  expectedComposition?: Pick<NonNullable<OperationResult<'hello'>['composition']>, 'managerPackage' | 'managerVersion' | 'providerDigest'>;
  kind: OperationParams<'hello'>['kind'];
  interactionKinds?: OperationParams<'hello'>['interactionKinds'];
  capabilities?: OperationParams<'hello'>['capabilities'];
  expected?: DaemonIdentity;
  connector?: TransportConnector;
  launch?: { entrypoint: string; timeoutMs?: number; replacing?: DaemonIdentity; hostConfigPath?: string };
  windowsProcessElevated?: () => boolean;
  requestTimeoutMs?: number;
  retries?: number;
  /** Automatic reconnect attempts after an established connection drops; unlimited by default, 0 disables. */
  reconnectAttempts?: number;
  /** First automatic reconnect delay; later attempts double it up to `reconnectMaxDelayMs`. */
  reconnectDelayMs?: number;
  reconnectMaxDelayMs?: number;
  /** Receives launch warnings and connection and attachment transitions for troubleshooting; must not throw. */
  diagnostics?: (event: ClientDiagnostic) => void;
}
export interface DaemonBuildMismatch {
  readonly daemonVersion: string;
  readonly expectedDaemonVersion?: string;
  readonly composition?: Readonly<NonNullable<OperationResult<'hello'>['composition']>>;
  readonly expectedComposition?: Readonly<NonNullable<SessionClientOptions['expectedComposition']>>;
  readonly activeWork?: number;
}
interface Pending {
  envelope: ClientEnvelope;
  payload: string;
  bytes: number;
  attempts: number;
  response?: Response;
  timer?: ReturnType<typeof setTimeout> | undefined;
  resolve: (response: Response) => void;
  promise: Promise<Response>;
  internal: boolean;
  localAttachmentId: string | undefined;
  liveAttachGeneration?: number;
  workspaceOpened?: (channel: string) => void;
}
const workspaceOperations = ['workspace.open', 'workspace.send', 'workspace.close'] as const;
const isWorkspaceOperation = (op: Operation): op is typeof workspaceOperations[number] => workspaceOperations.some(candidate => candidate === op);
const LIVENESS_OPERATIONS = new Set<Operation>(['hello', 'host.status']);
const KINDS_BEFORE_OPEN_ENUM: readonly SessionClientOptions['kind'][] = ['tui', 'acp', 'headless'];
const failure = (id: string, outcome: 'rejected' | 'indeterminate', code: string, message: string): Response =>
  ({ v: 1, re: id, outcome, error: { code, message, retryable: false } });

export class SessionClient implements Sessions {
  readonly target: ResolvedDaemonTarget;
  private readonly connector: TransportConnector;
  private readonly timeout: number;
  private readonly retries: number;
  private readonly reconnectLimit: number;
  private readonly delay: number;
  private readonly maxDelay: number;
  private transport: ClientTransport | undefined;
  private connecting: Promise<OperationResult<'hello'>> | undefined;
  private connectingLaunches = false;
  private epoch = 0;
  private closed = false;
  private readonly lifetime = new AbortController();
  private reconnectCount = 0;
  private reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  private reconnectAt: number | undefined;
  private established = false;
  private readyAt = 0;
  private records = new Map<string, Pending>();
  private attachments = new Map<string, LocalAttachmentState>();
  private readonly workspaceChannels = new Map<string, (message: WorkspaceMessage) => void>();
  private readonly interactionNotifications = new Map<string, Interaction>();
  private queuedInteractions: Interaction[] = [];
  private queuedInteractionBytes = 0;
  private recovering = new Set<string>();
  private listeners = new Set<() => void>();
  private readonly presentationListeners = new Set<(event: PresentationEvent) => void>();
  private readonly presentationSequences = new Map<string, number>();
  private pinned: DaemonIdentity | undefined;
  private verifying: DaemonIdentity | undefined;
  private replacing: DaemonIdentity | undefined;
  private mismatchedWork: number | undefined;
  private mismatchedBuild: DaemonBuildMismatch | undefined;
  private terminalConnectionError: Error | undefined;
  private negotiated: OperationResult<'hello'> | undefined;
  private acceptedKind: SessionClientOptions['kind'] | undefined;
  private connectionState: 'disconnected' | 'connecting' | 'ready' | 'incompatible' | 'blocked' | 'closed' = 'disconnected';

  constructor(private readonly options: SessionClientOptions) {
    this.options = { ...options, target: structuredClone(options.target),
      ...(options.launch ? { launch: structuredClone(options.launch) } : {}),
      ...(options.expectedComposition ? { expectedComposition: structuredClone(options.expectedComposition) } : {}),
      interactionKinds: [...(options.interactionKinds ?? [])], capabilities: [...(options.capabilities ?? [])] };
    this.target = resolveDaemonTarget(options.target);
    if (options.expectedDaemonVersion !== undefined && (!options.expectedDaemonVersion || Buffer.byteLength(options.expectedDaemonVersion) > 128)) throw new Error('Invalid expected daemon version.');
    this.connector = options.connector ?? localConnector(this.target);
    this.pinned = options.expected && structuredClone(options.expected);
    if (this.pinned) assertTargetIdentity(this.target, this.pinned, this.pinned);
    this.timeout = bounded(options.requestTimeoutMs ?? 5_000, 1, 60_000);
    this.retries = bounded(options.retries ?? 2, 0, 5);
    this.reconnectLimit = options.reconnectAttempts === undefined ? Infinity : bounded(options.reconnectAttempts, 0, Number.MAX_SAFE_INTEGER);
    this.delay = bounded(options.reconnectDelayMs ?? 250, 0, 10_000);
    this.maxDelay = Math.max(this.delay, bounded(options.reconnectMaxDelayMs ?? 10_000, 0, 300_000));
  }

  get status() { return this.connectionState; }
  get connectionError(): Error | undefined { return this.connectionState === 'blocked' ? this.terminalConnectionError : undefined; }
  /** The scheduled automatic reconnect after an established connection dropped; automatic attempts never launch a daemon. */
  get reconnection(): { attempt: number; retryAt: number } | undefined {
    return this.reconnectAt === undefined ? undefined : { attempt: this.reconnectCount + 1, retryAt: this.reconnectAt };
  }
  get identity() { return this.pinned && structuredClone(this.pinned); }
  get capabilities() { return this.negotiated && structuredClone(this.negotiated); }
  /** The client kind the daemon took this client as. It is `headless` when a daemon before 0.13 rejected a kind it did not know. */
  get kind() { return this.negotiated && this.acceptedKind; }
  operations(_session: string): readonly Operation[] {
    if (this.connectionState !== 'ready') return [];
    return this.negotiated!.operations.filter((op): op is Operation => Object.hasOwn(OPERATION_CATALOG, op));
  }
  /** Active work on an incompatible daemon, when it could report it; restarting it would interrupt that work. */
  get incompatibleActiveWork(): number | undefined { return this.connectionState === 'incompatible' ? this.mismatchedWork : undefined; }
  get buildMismatch(): DaemonBuildMismatch | undefined { return this.connectionState === 'ready' ? structuredClone(this.mismatchedBuild) : undefined; }
  getInteractions(options: { includeSessions?: boolean } = {}): readonly Interaction[] {
    const items = new Map(this.interactionNotifications);
    if (options.includeSessions) for (const attachment of this.attachments.values()) {
      if (attachment.state.status !== 'live') continue;
      for (const item of attachment.state.snapshot?.interactions ?? []) {
        if (item.state === 'waiting' || item.state === 'deferred') items.set(item.id, item);
      }
    }
    return structuredClone([...items.values()]);
  }
  /** An independent, mutable copy of the attachment; use {@link readAttachment} for frequent reads. */
  getAttachment(session: string): LocalAttachmentState | undefined { return structuredClone(this.attachments.get(session)); }
  /** The current attachment itself, deeply frozen and shared with every reader; it never changes, later updates replace it. */
  readAttachment(session: string): LocalAttachmentState | undefined {
    const attachment = this.attachments.get(session);
    if (attachment) deepFreeze(attachment);
    return attachment;
  }
  getRequest(id: string): RequestState | undefined {
    const record = this.records.get(id) ?? this.records.get(id.toLowerCase());
    return record && (record.response ? { status: record.response.outcome, id: record.envelope.id, op: record.envelope.op, attempts: record.attempts, response: structuredClone(record.response) }
      : { status: 'pending', id: record.envelope.id, op: record.envelope.op, attempts: record.attempts });
  }
  subscribe(listener: () => void): () => void { this.listeners.add(listener); return () => this.listeners.delete(listener); }
  subscribePresentation(listener: (event: PresentationEvent) => void): () => void {
    this.presentationListeners.add(listener); return () => this.presentationListeners.delete(listener);
  }
  private emit() { for (const listener of this.listeners) { try { listener(); } catch { /* Observers cannot interrupt protocol processing. */ } } }

  private connectTransport(receiver: Parameters<TransportConnector>[0]): Promise<ClientTransport> {
    if (this.closed) return Promise.reject(new Error('Client is closed'));
    return new Promise((resolve, reject) => {
      let settled = false;
      const finish = (error?: unknown, transport?: ClientTransport) => {
        if (settled) { transport?.close(); return; }
        settled = true; clearTimeout(timer); this.lifetime.signal.removeEventListener('abort', onClose);
        if (transport) resolve(transport); else reject(error);
      };
      const onClose = () => finish(new Error('Client is closed'));
      const timer = setTimeout(() => finish(new Error('Connection deadline exceeded')), this.timeout);
      this.lifetime.signal.addEventListener('abort', onClose, { once: true });
      try { void this.connector(receiver).then(transport => finish(undefined, transport), error => finish(error)); }
      catch (error) { finish(error); }
    });
  }

  private whileOpen<T>(operation: Promise<T>): Promise<T> {
    return new Promise((resolve, reject) => {
      const onClose = () => reject(new Error('Client is closed'));
      if (this.closed) onClose();
      else this.lifetime.signal.addEventListener('abort', onClose, { once: true });
      void operation.then(resolve, reject).finally(() => this.lifetime.signal.removeEventListener('abort', onClose));
    });
  }

  /** Connects now, resetting automatic backoff; unlike automatic reconnects this starts an absent daemon when `launch` is configured. */
  async connect(options: { replacing?: DaemonIdentity } = {}): Promise<OperationResult<'hello'>> {
    if (options.replacing) { assertTargetIdentity(this.target, options.replacing, options.replacing); this.replacing = structuredClone(options.replacing); }
    if (this.connecting && !this.connectingLaunches) await this.connecting.catch(() => {});
    // Control shutdown can finish before the session socket reports its closure.
    if (options.replacing && this.connectionState === 'ready' && this.pinned?.instanceId === options.replacing.instanceId) this.lost('transport_lost');
    this.cancelReconnect(); this.reconnectCount = 0;
    try { return await this.connectShared(true); }
    catch (error) { this.retryLater(); throw error; }
  }

  private connectShared(launch: boolean): Promise<OperationResult<'hello'>> {
    if (this.closed) return Promise.reject(new Error('Client is closed'));
    if (this.connecting) return this.connecting;
    if (this.connectionState === 'ready') return Promise.resolve(structuredClone(this.negotiated!));
    this.connectingLaunches = launch;
    this.connecting = this.open(launch).finally(() => { this.connecting = undefined; });
    return this.connecting;
  }

  /** Established clients never replace an idle daemon on reconnect. */
  private async open(launch: boolean): Promise<OperationResult<'hello'>> {
    const replaceIdleBuild = !this.established && launch && !!this.options.launch && !this.options.expected;
    try { return await this.openOnce(launch, replaceIdleBuild); }
    catch (error) {
      if (!launch || this.closed || this.connectionState !== 'incompatible' || this.mismatchedWork !== 0 || !this.options.launch || this.options.expected) throw error;
      const identity = this.pinned!;
      const response = await this.control('host.restart', 'drain');
      if (response.outcome !== 'accepted') throw new Error('The running daemon did not accept a restart.');
      await waitForDaemonStop(this, this.lifetime.signal);
      this.pinned = undefined; this.replacing = identity;
      return this.openOnce(launch, false);
    }
  }

  private async openOnce(launch: boolean, replaceIdleBuild: boolean): Promise<OperationResult<'hello'>> {
    this.queuedInteractions = []; this.queuedInteractionBytes = 0; this.mismatchedWork = undefined; this.mismatchedBuild = undefined;
    this.terminalConnectionError = undefined;
    // Only an explicit expected identity or this attempt's launch receipt pins the instance; an unpinned client follows daemon restarts.
    this.verifying = this.options.expected && structuredClone(this.options.expected);
    this.connectionState = 'connecting'; this.negotiated = undefined; this.emit();
    const epoch = ++this.epoch;
    const receiver = { frame: (value: unknown) => { if (epoch === this.epoch) this.receive(value); },
      closed: (reason: string) => { if (epoch === this.epoch) this.lost(reason); } };
    try {
      try { this.transport = await this.connectTransport(receiver); }
      catch (error) {
        if (this.closed) throw new Error('Client is closed');
        const code = (error as { code?: string }).code;
        if (!launch || this.options.expected || !this.options.launch || !['ENOENT', 'stale_endpoint', 'unavailable'].includes(code ?? '')) throw error;
        try {
          if (process.platform === 'win32' && (this.options.windowsProcessElevated ?? windowsProcessElevated)()) {
            this.diagnose({ event: 'daemon.launch.elevated', message: ELEVATED_DAEMON_WARNING });
          }
          const receipt = await this.whileOpen(spawnDetachedDaemon({ target: this.options.target, ...this.options.launch, ...(this.replacing ? { replacing: this.replacing } : {}) }));
          if (this.closed) throw new Error('Client is closed');
          assertTargetIdentity(this.target, receipt.identity, receipt.identity);
          this.pinned = receipt.identity; this.verifying = receipt.identity;
        } catch (launchError) {
          if ((launchError as { code?: string }).code !== 'launch_failed') throw launchError;
          // A concurrent starter can win ownership while this launch exits.
          for (let attempt = 0; attempt < 3; attempt++) {
            if (attempt) await wait(this.delay, undefined, { signal: this.lifetime.signal });
            try { this.transport = await this.connectTransport(receiver); break; }
            catch (error) { if ((error as { code?: string }).code === 'elevation_mismatch') throw error; }
          }
          if (!this.transport) throw launchError;
        }
        this.transport ??= await this.connectTransport(receiver);
      }
      if (this.closed || epoch !== this.epoch) { this.transport?.close(); throw new Error('Connection was superseded'); }
      const greet = (kind: SessionClientOptions['kind']) => this.exchange('hello', { clientVersion: this.options.clientVersion, protocol: PROTOCOL_VERSION,
        kind, interactionKinds: this.options.interactionKinds ?? [],
        capabilities: this.options.capabilities ?? [],
        target: protocolTarget(this.target) }, undefined, undefined, true);
      let kind = this.options.kind;
      let hello = await greet(kind);
      // A daemon before 0.13 rejects a client kind it does not know and keeps the connection open for another hello.
      if (hello.outcome === 'rejected' && hello.error.code === 'invalid_request' && !KINDS_BEFORE_OPEN_ENUM.includes(kind)
        && !this.closed && epoch === this.epoch) hello = await greet(kind = 'headless');
      if (this.closed || epoch !== this.epoch) throw new Error('Connection was superseded');
      if (hello.outcome !== 'accepted') throw new Error('Daemon handshake rejected');
      const result = hello.result;
      assertTargetIdentity(this.target, this.verifying ?? result.identity, result.identity);
      this.pinned = structuredClone(result.identity);
      const expectedComposition = this.options.expectedComposition;
      const expectedVersion = this.options.expectedDaemonVersion;
      const versionDiffers = !!expectedVersion && result.daemonVersion !== expectedVersion;
      const buildDiffers = versionDiffers || expectedComposition && (expectedComposition.managerPackage !== result.composition?.managerPackage
        || expectedComposition.managerVersion !== result.composition?.managerVersion
        || expectedComposition.providerDigest !== result.composition?.providerDigest);
      if (buildDiffers) {
        const work = await this.activeWork(result.operations);
        if (this.closed || epoch !== this.epoch) throw new Error('Connection was superseded');
        const newerComposition = expectedComposition && (!result.composition || expectedComposition.managerPackage === result.composition.managerPackage
          && isNewerManagerVersion(expectedComposition.managerVersion, result.composition.managerVersion));
        const upgrade = versionDiffers ? isNewerVersion(expectedVersion, result.daemonVersion) : newerComposition;
        if (replaceIdleBuild && work === 0 && upgrade) {
          this.mismatchedWork = work;
          this.connectionState = 'incompatible';
          throw new Error('Daemon build differs from the installed package; restart it to continue.');
        }
        this.mismatchedBuild = { daemonVersion: result.daemonVersion,
          ...(this.options.expectedDaemonVersion ? { expectedDaemonVersion: this.options.expectedDaemonVersion } : {}),
          ...(result.composition ? { composition: structuredClone(result.composition) } : {}),
          ...(expectedComposition ? { expectedComposition: structuredClone(expectedComposition) } : {}),
          ...(work === undefined ? {} : { activeWork: work }) };
      }
      this.negotiated = structuredClone(result); this.acceptedKind = kind;
      for (const interaction of this.queuedInteractions) this.acceptInteraction(interaction);
      this.queuedInteractions = []; this.queuedInteractionBytes = 0;
      for (const attachment of this.attachments.values()) {
        if (this.closed || epoch !== this.epoch) throw new Error('Connection was superseded');
        await this.restore(attachment.session, 'reconnect');
      }
      if (epoch !== this.epoch || this.closed) throw new Error('Connection was superseded');
      this.connectionState = 'ready'; this.established = true; this.readyAt = Date.now(); this.replacing = undefined;
      this.diagnose({ event: 'connection.ready', daemonVersion: result.daemonVersion, instanceId: result.identity.instanceId });
      for (const record of this.records.values()) if (!record.internal && !record.response) this.transmit(record);
      this.emit();
      return structuredClone(result);
    } catch (error) {
      this.mismatchedBuild = undefined;
      if ((error as { code?: string }).code === 'elevation_mismatch') this.terminalConnectionError = error instanceof Error ? error : new Error(diagnosticText(error));
      this.diagnose({ event: 'connection.failed', error: diagnosticText(error) });
      const status = this.connectionState as string;
      // An established client that will retry stays disconnected so observers do not treat a daemon restart as fatal.
      if (status !== 'incompatible' && !this.closed) this.connectionState = this.established && !this.terminalConnectionError && this.reconnectCount < this.reconnectLimit ? 'disconnected' : 'blocked';
      this.interactionNotifications.clear(); this.queuedInteractions = []; this.queuedInteractionBytes = 0;
      ++this.epoch; this.transport?.close(); this.transport = undefined;
      this.settleOutstanding(this.terminalConnectionError?.message ?? 'Daemon connection could not be established; execution may still be running');
      this.emit(); throw error;
    }
  }

  private async activeWork(operations: readonly string[]): Promise<number | undefined> {
    if (!operations.includes('host.status')) return undefined;
    const response = await this.exchange('host.status', {}, undefined, undefined, true);
    return response.outcome === 'accepted' ? response.result.active.work : undefined;
  }

  request<O extends Operation>(op: O, params: OperationParams<O>, options: { session?: string; id?: string } = {}): Promise<ResponseFor<O>> {
    if (op === 'hello' || op === 'attach' || op === 'detach') throw new Error('Use connect, attach or detach for connection bindings');
    return this.exchange(op, params, options.session, options.id, false);
  }

  openWorkspace(session: string): WorkspaceClient {
    const features = () => this.negotiated?.features;
    return new WorkspaceClient(new WorkspaceSocketTransport({
      get features() { return features(); },
      ready: () => this.connectionState === 'ready',
      subscribe: listener => this.subscribe(listener),
      open: (bind, receive) => {
        if (!workspaceOperations.every(op => this.negotiated?.operations.includes(op))) {
          return Promise.resolve(failure(newRequestId(), 'rejected', 'unsupported_operation', 'The daemon does not support workspace sockets.') as ResponseFor<'workspace.open'>);
        }
        const epoch = this.epoch;
        return this.exchange('workspace.open', { access: 'control' }, session, undefined, true, undefined, channel => {
          if (epoch !== this.epoch) return;
          if (this.workspaceChannels.has(channel)) throw new Error('Duplicate workspace channel');
          this.workspaceChannels.set(channel, receive);
          bind({
            send: async message => this.workspaceChannels.get(channel) === receive
              && (await this.exchange('workspace.send', { channel, message }, undefined, undefined, true)).outcome === 'accepted',
            close: () => {
              if (this.workspaceChannels.get(channel) !== receive) return;
              this.workspaceChannels.delete(channel);
              void this.exchange('workspace.close', { channel }, undefined, undefined, true);
            },
          });
        });
      },
    }));
  }

  private exchange<O extends Operation>(op: O, params: OperationParams<O>, session?: string, suppliedId?: string, internal = false,
    liveAttachGeneration?: number, workspaceOpened?: (channel: string) => void): Promise<ResponseFor<O>> {
    const id = OPERATION_CATALOG[op].mutation ? (suppliedId ?? newRequestId()).toLowerCase() : suppliedId ?? randomUUID();
    const previous = this.records.get(id);
    const envelope = parseClientEnvelope({ v: 1, id, op, params, ...(session === undefined ? {} : { session }) });
    const canonical = canonicalRequestPayload(envelope);
    const sensitive = envelope.op === 'host.setup.answer' || envelope.op === 'remote.configure' && envelope.params.action === 'login';
    const payload = sensitive ? createHash('sha256').update(canonical).digest('hex') : canonical;
    if (previous) {
      if (previous.payload !== payload) return Promise.resolve(failure(id, 'rejected', 'request_conflict', 'Request ID already names a different command') as ResponseFor<O>);
      return previous.promise as Promise<ResponseFor<O>>;
    }
    const bytes = encodeFrame(envelope).byteLength;
    if (!internal && (this.connectionState !== 'ready' || !this.negotiated?.operations.includes(op))) {
      return Promise.resolve(failure(id, 'rejected', this.connectionState === 'ready' ? 'unsupported_operation' : 'unavailable', this.connectionState === 'ready' ? 'Operation is not available on this connection' : 'Daemon is not connected') as ResponseFor<O>);
    }
    const pending = [...this.records.values()].filter(record => !record.response);
    if (pending.length >= LIMITS.inflightRequests || pending.reduce((sum, record) => sum + record.bytes, 0) + bytes > LIMITS.unsentBytes) {
      return Promise.resolve(failure(id, 'rejected', 'request_capacity', 'Client in-flight request limit reached') as ResponseFor<O>);
    }
    let resolve!: (response: Response) => void;
    const promise = new Promise<Response>(done => { resolve = done; });
    const record: Pending = { envelope, payload, bytes, attempts: 0, resolve, promise, internal,
      localAttachmentId: session === undefined ? undefined : this.attachments.get(session)?.id,
      ...(liveAttachGeneration === undefined ? {} : { liveAttachGeneration }), ...(workspaceOpened ? { workspaceOpened } : {}) };
    this.records.set(id, record); this.transmit(record); this.emit();
    return promise as Promise<ResponseFor<O>>;
  }

  private transmit(record: Pending) {
    if (record.response || record.timer) return;
    if (this.closed) { this.finish(record, failure(record.envelope.id, 'indeterminate', 'unavailable', 'Client is closed')); return; }
    if (record.attempts && record.envelope.op === 'remote.configure' && record.envelope.params.action === 'login') {
      this.finish(record, failure(record.envelope.id, 'indeterminate', 'unavailable', 'Remote login reply was lost. Check /remote status or run /remote login again.')); return;
    }
    if (record.attempts > this.retries) { this.finish(record, failure(record.envelope.id, 'indeterminate', 'indeterminate', 'No authoritative reply before retry limit')); return; }
    try {
      if (!this.transport) throw new Error('No transport');
      ++record.attempts;
      // Interactive operations wait for their authoritative reply; only liveness probes are bounded.
      if (LIVENESS_OPERATIONS.has(record.envelope.op)) record.timer = setTimeout(() => {
        record.timer = undefined;
        if (this.transport) this.transmit(record);
        else this.finish(record, failure(record.envelope.id, 'indeterminate', 'indeterminate', 'Connection lost before authoritative reply'));
      }, this.timeout);
      this.transport.send(record.envelope);
    } catch {
      this.finish(record, failure(record.envelope.id, record.attempts ? 'indeterminate' : 'rejected', 'unavailable', 'Request could not be delivered'));
    }
  }

  private finish(record: Pending, response: Response) {
    clearTimeout(record.timer); record.timer = undefined;
    if (record.response) return;
    if (record.envelope.op === 'host.setup.answer') {
      record.envelope = { ...record.envelope, params: { ...record.envelope.params, text: '' } };
      record.bytes = encodeFrame(record.envelope).byteLength;
    } else if (record.envelope.op === 'remote.configure' && record.envelope.params.action === 'login') {
      record.envelope = { ...record.envelope, params: { ...record.envelope.params, credential: '' } };
      record.bytes = encodeFrame(record.envelope).byteLength;
      response = JSON.parse(JSON.stringify(response, (_key, value: unknown) => typeof value === 'string'
        ? value.replace(/fln_pat_[A-Za-z0-9_-]+/gu, '[redacted]') : value)) as Response;
    }
    record.response = structuredClone(response); record.resolve(structuredClone(response));
    if (record.internal && isWorkspaceOperation(record.envelope.op)) {
      this.records.delete(record.envelope.id);
      if (response.outcome === 'accepted' && record.workspaceOpened) {
        // The socket can deliver the first workspace frame in the same read as the open reply.
        record.workspaceOpened((response.result as OperationResult<'workspace.open'>).channel);
      }
      return;
    }
    record.bytes += encodeFrame(response).byteLength;
    const completed = [...this.records].filter(([, item]) => item.response);
    let retainedBytes = [...this.records.values()].reduce((sum, item) => sum + item.bytes, 0);
    for (const [index, [id, item]] of completed.entries()) {
      if (completed.length - index <= 256 && retainedBytes <= LIMITS.unsentBytes) break;
      this.records.delete(id); retainedBytes -= item.bytes;
    }
    this.emit();
  }

  private receive(value: unknown) {
    let update: { session: string; discardedRevision: number } | undefined;
    try {
      if (value !== null && typeof value === 'object' && 'control' in value) {
        const reply = parseControlResponse(value);
        const record = this.records.get(reply.re);
        if (!record || record.envelope.op !== 'hello' || reply.outcome !== 'mismatch') throw new Error('Unexpected control reply');
        assertTargetIdentity(this.target, this.verifying ?? reply.identity, reply.identity);
        if (record.response) return;
        this.pinned = reply.identity; this.connectionState = 'incompatible';
        this.finish(record, failure(reply.re, 'rejected', 'protocol_mismatch', 'Daemon uses an incompatible protocol'));
        return;
      }
      const re = value !== null && typeof value === 'object' && 're' in value ? value.re : undefined;
      const record = typeof re === 'string' ? this.records.get(re) : undefined;
      // Replies are decoded against the operation that produced them, never a union of result shapes.
      if (re !== undefined && !record) throw new Error('Uncorrelated response');
      if (this.negotiated && value !== null && typeof value === 'object' && !Array.isArray(value)
        && 'v' in value && value.v === PROTOCOL_VERSION && 'session' in value && typeof value.session === 'string'
        && this.attachments.has(value.session) && !('re' in value) && !('interaction' in value) && !('presentationEvent' in value)
        && ('rev' in value || 'change' in value || 'stream' in value)) {
        update = { session: value.session,
          discardedRevision: 'rev' in value && typeof value.rev === 'number' && Number.isSafeInteger(value.rev) && value.rev > 0 ? value.rev : 0 };
      }
      const message = parseServerEnvelope(value, record?.envelope.op);
      if ('re' in message) {
        if (!record) throw new Error('Uncorrelated response');
        if (message.outcome === 'accepted' && record.envelope.op === 'attach') {
          const result = message.result as OperationResult<'attach'>;
          if (result.snapshot.session !== record.envelope.session) throw new Error('Attachment session mismatch');
          if (!record.response && record.liveAttachGeneration !== undefined) {
            const current = this.attachments.get(record.envelope.session);
            if (current && current.id === record.localAttachmentId) {
              // Updates for the new binding can arrive in the same batch as the reply.
              this.presentationSequences.delete(current.session);
              this.installAttachment(current, result, record.liveAttachGeneration);
            }
          }
        }
        if (record.response) return;
        if (message.outcome !== 'accepted' && message.error.code === 'resync_required' && record.envelope.session &&
            record.localAttachmentId === this.attachments.get(record.envelope.session)?.id) this.resync(record.envelope.session, record.envelope.op);
        this.finish(record, message); return;
      }
      if ('interaction' in message) {
        const interaction = message.interaction;
        if (!this.negotiated) {
          const bytes = Buffer.byteLength(JSON.stringify(interaction));
          if (this.connectionState !== 'connecting' || this.queuedInteractions.length >= LIMITS.pageEntries
            || this.queuedInteractionBytes + bytes > LIMITS.unsentBytes) throw new Error('Interaction notification before handshake');
          this.queuedInteractions.push(interaction); this.queuedInteractionBytes += bytes;
          return;
        }
        this.acceptInteraction(interaction);
        this.emit(); return;
      }
      if ('presentationEvent' in message) {
        if (!this.negotiated || !this.attachments.has(message.session)) throw new Error('Unbound presentation event.');
        const event = message.presentationEvent;
        if (!this.negotiated.capabilities?.includes('native.events')) throw new Error('Unnegotiated native event.');
        if (event.sequence !== (this.presentationSequences.get(message.session) ?? -1) + 1) throw new Error('Native event sequence gap.');
        this.presentationSequences.set(message.session, event.sequence);
        for (const listener of [...this.presentationListeners]) listener(structuredClone(message));
        return;
      }
      if ('workspace' in message) {
        if (!this.negotiated?.operations.includes('workspace.open')) throw new Error('Unexpected workspace message');
        this.workspaceChannels.get(message.workspace)?.(message.message);
        return;
      }
      if (!this.negotiated) throw new Error('Session update before handshake');
      const attachment = this.attachments.get(message.session);
      if (!attachment) return;
      const current = this.renewRecoveryBudget(attachment);
      this.store({ ...current, state: reduceSession(current.state, { type: 'update', update: message }) });
      this.recover(message.session); this.emit();
    } catch (error) {
      const attachment = update && this.attachments.get(update.session);
      if (attachment && update) {
        if (attachment.state.status === 'blocked' || attachment.state.status === 'disconnected') return;
        const current = this.renewRecoveryBudget(attachment);
        this.store({ ...current, state: reduceSession(current.state, { type: 'resync', cause: 'invalid_update', discardedRevision: update.discardedRevision }) },
          { error: diagnosticText(error) });
        this.recover(update.session); this.emit();
      } else this.lost('invalid_frame', error);
    }
  }

  private acceptInteraction(interaction: Interaction): void {
    if (!this.negotiated?.interactionKinds.includes(interaction.request.kind)) throw new Error('Ineligible interaction notification');
    if (interaction.scope.kind === 'session' && !this.attachments.has(interaction.scope.session)) throw new Error('Unbound interaction notification');
    if (interaction.scope.kind === 'host' && interaction.scope.recipient !== undefined
      && interaction.scope.recipient !== this.negotiated.attachmentId) throw new Error('Host interaction targets another client');
    if (interaction.state === 'waiting' || interaction.state === 'deferred') this.interactionNotifications.set(interaction.id, interaction);
    else this.interactionNotifications.delete(interaction.id);
    if (this.interactionNotifications.size > LIMITS.pageEntries) throw new Error('Interaction notification limit exceeded');
  }

  async attach(session: string, options: { requirePolicy?: 'acp-strict'; sessionDir?: string } = {}): Promise<ResponseFor<'attach'>> {
    if (this.connectionState !== 'ready') throw new Error('Connect before attaching');
    if (this.attachments.has(session)) throw new Error('Session already attached');
    const attachment = { id: randomUUID(), session, ...options, state: createSessionState(session) };
    this.attachments.set(session, attachment);
    const response = await this.restore(session, 'attach');
    if (response.outcome === 'rejected' && this.attachments.get(session)?.id === attachment.id) this.attachments.delete(session);
    this.emit(); return response;
  }

  async tightenPolicy(session: string): Promise<ResponseFor<'attach'>> {
    if (this.connectionState !== 'ready') throw new Error('Connect before tightening policy');
    const attachment = this.attachments.get(session);
    if (!attachment || attachment.state.status !== 'live') throw new Error('No live attachment to tighten policy');
    this.attachments.set(session, { ...attachment, requirePolicy: 'acp-strict' });
    return this.restore(session, 'attach', { liveRefresh: true });
  }

  async retryAttach(session: string): Promise<ResponseFor<'attach'>> {
    if (this.connectionState !== 'ready') throw new Error('Connect before retrying an attachment');
    const attachment = this.attachments.get(session);
    if (!attachment || attachment.state.status !== 'blocked') throw new Error('No blocked attachment to retry');
    if (attachment.state.recoveryAttempts >= 3) throw new Error('Attachment recovery limit reached; restart this client to attach again');
    this.store({ ...attachment, state: reduceSession({ ...attachment.state, status: 'awaiting_snapshot' }, { type: 'recovery_started' }) });
    this.emit();
    return this.restore(session, 'retry');
  }

  private async restore(session: string, trigger: AttachTrigger, { liveRefresh = false } = {}): Promise<ResponseFor<'attach'>> {
    if (!liveRefresh) this.presentationSequences.delete(session);
    const attachment = this.attachments.get(session)!;
    const epoch = this.epoch;
    const bufferGeneration = attachment.state.bufferGeneration;
    if (attachment.state.status === 'disconnected') this.attachments.set(session, { ...attachment, state: { ...attachment.state, status: 'awaiting_snapshot' } });
    const started = Date.now();
    const response = await this.exchange('attach', { expected: this.pinned!,
      ...(attachment.requirePolicy ? { requirePolicy: attachment.requirePolicy } : {}),
      ...(attachment.sessionDir !== undefined ? { sessionDir: attachment.sessionDir } : {}) }, session, undefined, true, liveRefresh ? bufferGeneration : undefined);
    this.diagnoseAttach(session, trigger, response, Date.now() - started);
    const current = this.attachments.get(session);
    if (this.closed || epoch !== this.epoch || current?.id !== attachment.id) return response;
    if (response.outcome === 'accepted') {
      if (!liveRefresh) this.installAttachment(current, response.result, bufferGeneration);
      this.recover(session);
    } else if (!liveRefresh) {
      this.store({ ...current, state: { ...current.state, status: 'blocked' } },
        { failure: { kind: 'attach_failed', outcome: response.outcome, code: response.error.code, message: diagnosticText(response.error.message) } });
    }
    return response;
  }

  private installAttachment(current: LocalAttachmentState, { snapshot, attachmentId }: OperationResult<'attach'>, bufferGeneration: number): void {
    const state = reduceSession(current.state, { type: 'snapshot', snapshot, bufferGeneration });
    this.store({ ...current, binding: attachmentId, state, ...(state.status === 'live' ? { liveSince: Date.now() } : {}) }, { snapshot: true });
  }

  async detach(session: string): Promise<ResponseFor<'detach'>> {
    const attachment = this.attachments.get(session);
    if (!attachment) throw new Error('No attachment');
    this.attachments.delete(session);
    this.presentationSequences.delete(session);
    for (const [id, interaction] of this.interactionNotifications) {
      if (interaction.scope.kind === 'session' && interaction.scope.session === session) this.interactionNotifications.delete(id);
    }
    if (!attachment.binding || this.connectionState !== 'ready') {
      this.emit();
      return failure(newRequestId(), 'indeterminate', 'indeterminate', 'Local attachment removed; server binding outcome is unknown') as ResponseFor<'detach'>;
    }
    const response = await this.exchange('detach', { attachmentId: attachment.binding }, session, undefined, true);
    this.emit(); return response;
  }

  private resync(session: string, op: Operation) {
    const attachment = this.attachments.get(session);
    if (!attachment || attachment.state.status === 'blocked' || attachment.state.status === 'disconnected') return;
    const current = this.renewRecoveryBudget(attachment);
    this.store({ ...current, state: reduceSession(current.state, { type: 'resync', cause: 'daemon_resync' }) }, { op });
    this.recover(session);
  }

  /** Updates an attachment and reports transitions into recovery or a blocked state, keeping why it blocked. A snapshot that cannot go live is a new recovery. */
  private store(next: LocalAttachmentState, detail: { op?: Operation; failure?: BlockedReason; snapshot?: boolean; error?: string } = {}): void {
    const previous = this.attachments.get(next.session)?.state.status;
    const { state } = next;
    if (state.status === 'recovering' && (previous !== 'recovering' || detail.snapshot || detail.error !== undefined) && state.recoveryCause) {
      this.diagnose({ event: 'attachment.recovering', session: next.session, cause: state.recoveryCause, attempts: state.recoveryAttempts,
        ...(detail.op ? { op: detail.op } : {}), ...(detail.error === undefined ? {} : { error: detail.error }) });
    }
    if (state.status === 'blocked' && previous !== 'blocked') {
      const reason: BlockedReason = detail.failure ?? { kind: 'recovery_limit', ...(state.recoveryCause ? { cause: state.recoveryCause } : {}) };
      this.diagnose({ event: 'attachment.blocked', session: next.session, attempts: state.recoveryAttempts, reason,
        ...(detail.error === undefined ? {} : { error: detail.error }) });
      this.attachments.set(next.session, { ...next, blocked: reason });
      return;
    }
    this.attachments.set(next.session, next);
  }

  private diagnoseAttach(session: string, trigger: AttachTrigger, response: ResponseFor<'attach'>, durationMs: number): void {
    if (!this.options.diagnostics) return;
    if (response.outcome !== 'accepted') {
      this.diagnose({ event: 'attachment.attached', session, trigger, outcome: response.outcome, durationMs, code: response.error.code, message: diagnosticText(response.error.message) });
      return;
    }
    const { snapshot } = response.result;
    this.diagnose({ event: 'attachment.attached', session, trigger, outcome: 'accepted', durationMs, revision: snapshot.revision,
      snapshotBytes: Buffer.byteLength(JSON.stringify(snapshot)),
      counts: { history: snapshot.history.entries.length, tools: snapshot.tools.length, processes: snapshot.processes.length, children: snapshot.children.length,
        interactions: snapshot.interactions.length, presentation: snapshot.presentation.length, activeStreams: snapshot.activeStreams.length } });
  }

  private diagnose(event: ClientDiagnostic): void {
    try {
      if (this.options.diagnostics) this.options.diagnostics(event);
      else if (event.event === 'daemon.launch.elevated') process.stderr.write(`${event.message}\n`);
    } catch { /* Diagnostics never affect the protocol. */ }
  }

  /** Like connection backoff, the recovery budget renews only after the attachment stayed live longer than the longest reconnect delay, so a flapping session cannot resnapshot forever. */
  private renewRecoveryBudget(attachment: LocalAttachmentState): LocalAttachmentState {
    const { state, liveSince } = attachment;
    if (state.status !== 'live' || state.recoveryAttempts === 0 || liveSince === undefined || Date.now() - liveSince < this.maxDelay) return attachment;
    return { ...attachment, state: { ...state, recoveryAttempts: 0 } };
  }
  private recover(session: string) {
    const attachment = this.attachments.get(session);
    if (!attachment || attachment.state.status !== 'recovering' || this.recovering.has(session) || !this.transport) return;
    const state = reduceSession(attachment.state, { type: 'recovery_started' });
    this.store({ ...attachment, state });
    if (state.status === 'blocked') return;
    this.recovering.add(session);
    const epoch = this.epoch;
    void this.restore(session, 'recovery').catch(error => {
      const current = this.attachments.get(session);
      if (!this.closed && epoch === this.epoch && current?.id === attachment.id) this.store({ ...current, state: { ...current.state, status: 'blocked' } },
        { failure: { kind: 'attach_failed', outcome: 'error', message: diagnosticText(error) } });
    }).finally(() => { this.recovering.delete(session); this.recover(session); this.emit(); });
  }

  private lost(reason: string, error?: unknown) {
    if (this.closed) return;
    this.diagnose({ event: 'connection.lost', reason, ...(error === undefined ? {} : { error: diagnosticText(error) }) });
    const wasReady = this.connectionState === 'ready';
    this.mismatchedBuild = undefined;
    ++this.epoch; const transport = this.transport; this.transport = undefined; transport?.close();
    this.connectionState = reason === 'invalid_frame' ? 'blocked' : 'disconnected';
    this.workspaceChannels.clear();
    this.interactionNotifications.clear();
    this.queuedInteractions = []; this.queuedInteractionBytes = 0;
    for (const [session, attachment] of this.attachments) this.attachments.set(session, { ...attachment, state: reduceSession(attachment.state, { type: 'disconnected' }) });
    for (const record of this.records.values()) {
      clearTimeout(record.timer); record.timer = undefined;
      if (!record.response && (record.internal || record.envelope.op === 'remote.configure' && record.envelope.params.action === 'login')) {
        this.finish(record, failure(record.envelope.id, 'indeterminate', 'unavailable', record.internal ? 'Connection lost'
          : 'Remote login reply was lost. Check /remote status or run /remote login again.'));
      }
    }
    // Backoff restarts only after a connection that stayed up longer than the longest delay, so a flapping daemon is not hammered.
    if (wasReady && Date.now() - this.readyAt >= this.maxDelay) this.reconnectCount = 0;
    if (!wasReady || reason === 'invalid_frame' || !this.retryLater()) this.settleOutstanding('Daemon connection lost; execution may still be running');
    this.emit();
  }
  /** Schedules the next automatic attempt; outstanding requests stay pending only until an attempt fails. */
  private retryLater(): boolean {
    if (this.closed || !this.established || this.terminalConnectionError || this.connectionState === 'incompatible' || this.reconnectCount >= this.reconnectLimit) return false;
    if (this.reconnectTimer) return true;
    this.connectionState = 'disconnected';
    const delay = Math.min(this.maxDelay, this.delay * 2 ** Math.min(this.reconnectCount, 30) * (0.9 + Math.random() * 0.2));
    this.reconnectAt = Date.now() + delay;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = undefined; this.reconnectAt = undefined; ++this.reconnectCount;
      void this.connectShared(false).catch(() => { this.retryLater(); this.emit(); });
    }, delay);
    this.reconnectTimer.unref?.();
    this.emit();
    return true;
  }
  private cancelReconnect() { clearTimeout(this.reconnectTimer); this.reconnectTimer = undefined; this.reconnectAt = undefined; }
  private settleOutstanding(message: string) {
    for (const record of this.records.values()) if (!record.response) this.finish(record, failure(record.envelope.id, record.attempts ? 'indeterminate' : 'rejected', 'indeterminate', message));
  }

  async control(op: ControlRequest['op'], mode?: Extract<ControlRequest, { op: 'host.stop' | 'host.restart' }>['params']['mode'], timeoutMs = this.timeout): Promise<ControlResponse> {
    if (this.closed) throw new Error('Client is closed');
    if (!this.pinned) throw new Error('Control requires a verified daemon identity');
    const id = op === 'host.status' ? randomUUID() : newRequestId();
    const request = parseControlRequest({ control: CONTROL_VERSION, id, op, params: { expected: this.pinned, ...(mode ? { mode } : {}) } });
    let transport: ClientTransport | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let onClose = () => {};
    try {
      return await new Promise<ControlResponse>((resolve, reject) => {
        let settled = false;
        const fail = (error?: unknown) => {
          if (!settled) { settled = true; clearTimeout(timer); transport?.close();
            reject((error as { code?: string } | undefined)?.code === 'elevation_mismatch' ? error : new Error('Control outcome is indeterminate')); }
        };
        onClose = fail;
        this.lifetime.signal.addEventListener('abort', onClose, { once: true });
        timer = setTimeout(fail, timeoutMs);
        void this.connectTransport({ frame: raw => {
          if (settled) return;
          try {
            const response = parseControlResponse(raw);
            assertTargetIdentity(this.target, this.pinned!, response.identity);
            if (response.re !== id) throw new Error('Control correlation mismatch');
            settled = true; clearTimeout(timer); resolve(response);
          } catch { fail(); }
        }, closed: fail }).then(connection => {
          transport = connection;
          if (settled) connection.close(); else { try { connection.send(request); } catch { fail(); } }
        }, fail);
      });
    } finally { this.lifetime.signal.removeEventListener('abort', onClose); clearTimeout(timer); transport?.close(); }
  }

  close(): void {
    this.closed = true; this.connectionState = 'closed'; ++this.epoch;
    this.mismatchedBuild = undefined;
    this.lifetime.abort();
    this.workspaceChannels.clear();
    this.interactionNotifications.clear();
    this.presentationSequences.clear(); this.presentationListeners.clear();
    this.queuedInteractions = []; this.queuedInteractionBytes = 0;
    this.cancelReconnect(); this.transport?.close(); this.transport = undefined;
    this.settleOutstanding('Client detached; execution may still be running');
    for (const [session, attachment] of this.attachments) this.attachments.set(session, { ...attachment, state: reduceSession(attachment.state, { type: 'disconnected' }) });
    this.emit();
  }
}

/** Freezes children before parents, so a frozen object's descendants are frozen and the unchanged parts shared by successive states are skipped. */
function deepFreeze(value: unknown): void {
  if (value === null || typeof value !== 'object' || Object.isFrozen(value)) return;
  for (const child of Object.values(value)) deepFreeze(child);
  Object.freeze(value);
}

function isNewerManagerVersion(candidate: string, current: string): boolean {
  const stable = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
  return stable.test(candidate) && stable.test(current) && isNewerVersion(candidate, current);
}

function isNewerVersion(candidate: string, current: string): boolean {
  const semver = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([\da-zA-Z-]+(?:\.[\da-zA-Z-]+)*))?(?:\+[\da-zA-Z-]+(?:\.[\da-zA-Z-]+)*)?$/u;
  const next = semver.exec(candidate), previous = semver.exec(current);
  if (!next || next[0] !== candidate || !previous || previous[0] !== current) return false;
  const nextPre = next[4]?.split('.') ?? [], previousPre = previous[4]?.split('.') ?? [];
  if ([...nextPre, ...previousPre].some(part => /^0\d+$/u.test(part))) return false;
  for (let index = 1; index <= 3; index++) {
    if (next[index] !== previous[index]) return BigInt(next[index]!) > BigInt(previous[index]!);
  }
  if (!nextPre.length || !previousPre.length) return nextPre.length < previousPre.length;
  for (let index = 0; index < nextPre.length; index++) {
    const left = nextPre[index]!, right = previousPre[index];
    if (right === undefined) return true;
    if (left === right) continue;
    const leftNumeric = /^\d+$/u.test(left), rightNumeric = /^\d+$/u.test(right);
    if (leftNumeric && rightNumeric) return BigInt(left) > BigInt(right);
    if (leftNumeric !== rightNumeric) return !leftNumeric;
    return left > right;
  }
  return false;
}

function bounded(value: number, min: number, max: number): number {
  if (!Number.isInteger(value) || value < min || value > max) throw new Error('Invalid client limit');
  return value;
}

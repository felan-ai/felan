import {
  encodeWorkspaceFrame, ProtocolValidationError, WORKSPACE_LIMITS, WORKSPACE_REALTIME_EVENTS, WorkspaceFrameDecoder,
  WorkspaceMethods, WorkspaceSendWindow, workspaceTopic, WORKSPACE_STREAM_TOKEN_LIFETIME_MS,
  type WorkspaceAccess, type WorkspaceAck, type WorkspaceDataMessage, type WorkspaceEvent, type WorkspaceFrame, type WorkspaceMessage,
  type WorkspaceMethod, type WorkspaceRequest, type WorkspaceResponse, type WorkspaceStreamConnection, type WorkspaceStreamEndpoint,
} from '@felan-ai/session-protocol';
import { commandError } from '../daemon/commands.js';
import type { WorkspaceCloseReason, WorkspaceLog } from '../daemon/operational-log.js';
import { redact } from '../logger.js';
import { WorkspaceError } from '../workspace/errors.js';
import type { WorkspaceService, WorkspaceSubscription } from '../workspace/index.js';
import { schedule, type RemoteClock, type TimerHandle } from './backoff.js';
import type { BroadcastChannel, RealtimeClientPort } from './realtime.js';

const WORKSPACE_HOST_MESSAGES_PER_SECOND = 100;
const WORKSPACE_HOST_REGULAR_MESSAGES_PER_SECOND = 80;
const WORKSPACE_HOST_REGULAR_BURST = 16;
// One stream can send 20 bulk + 60 terminal messages per rolling second. The host
// still sends at most 100 total, including ACKs. At one delivery per broadcast those
// ceilings cost 160 and 200 events/s respectively, before viewer traffic. A tenant
// rated for 100 events/s cannot sustain either ceiling.
const WORKSPACE_STREAM_MESSAGES_PER_SECOND = 20;
const WORKSPACE_TERMINAL_MESSAGES_PER_SECOND = 60;
const WORKSPACE_STREAM_MESSAGE_BURST = 8;
const WORKSPACE_BROWSER_FRAMES_PER_SECOND = 8;
const WORKSPACE_STREAMS_PER_SESSION = 8;
const WORKSPACE_STREAMS_PER_REQUESTER = 4;
const WORKSPACE_STREAMS_PER_HOST = 32;
const WORKSPACE_CLIENT_MESSAGES_PER_SECOND = 60;
const WORKSPACE_STREAM_BYTES_PER_SECOND = 8 * 1024 * 1024;
const WORKSPACE_VIEWER_IDLE_MS = 30_000;
const WORKSPACE_VIEWER_LEAVE_MS = 1_250;
const WORKSPACE_REPLACEMENT_NOTICE_MS = 1_000;

const hostRefillMs = 1_000 / WORKSPACE_HOST_REGULAR_MESSAGES_PER_SECOND;
const streamRefillMs = 1_000 / WORKSPACE_STREAM_MESSAGES_PER_SECOND;
const browserIntervalMs = 1_000 / WORKSPACE_BROWSER_FRAMES_PER_SECOND;
const terminalEchoPriorityMs = 250;
const terminalOutputIntervalMs = 25;
// Paired shell echoes typically arrive 1 ms after the write completes. Wait briefly
// for that output without adding a full terminal batch interval to silent writes.
const inlineOutputWaitMs = 5;
const ackTimeoutMs = 10_000;
const maxConcurrentReads = 2;
const maxQueuedRequests = 32;
const maxQueuedEvents = 64;
const maxTerminalBatchBytes = 64 * 1024;
const queueBytes = WORKSPACE_LIMITS.unacknowledgedBytes;

type WorkspaceEventSink = Parameters<WorkspaceService['subscribe']>[1];

export interface WorkspaceRealtimeOpen {
  channel: string;
  session: string;
  requester: string;
  access: WorkspaceAccess;
  stream?: WorkspaceStreamEndpoint;
  log?: WorkspaceLog;
  subscribe(sink: WorkspaceEventSink): WorkspaceSubscription;
}

export interface WorkspaceStreamTransport {
  token(channel: string): Promise<WorkspaceStreamConnection>;
  report(channel: string): Promise<void>;
  createClient(endpoint: WorkspaceStreamEndpoint, token: string): Promise<RealtimeClientPort>;
}

class TrafficBudget {
  readonly #messages: { time: number; bytes: number }[] = [];
  #bytes = 0;

  constructor(private readonly maxMessages: number) {}

  availableAt(bytes: number, now: number): number {
    while (this.#messages.length && this.#messages[0]!.time + 1_000 <= now) {
      this.#bytes -= this.#messages.shift()!.bytes;
    }
    let total = this.#bytes;
    if (this.#messages.length < this.maxMessages && total + bytes <= WORKSPACE_STREAM_BYTES_PER_SECOND) return now;
    for (const [index, entry] of this.#messages.entries()) {
      total -= entry.bytes;
      if (this.#messages.length - index - 1 < this.maxMessages && total + bytes <= WORKSPACE_STREAM_BYTES_PER_SECOND) return entry.time + 1_000;
    }
    return now;
  }

  charge(bytes: number, time: number): void {
    this.#messages.push({ bytes, time });
    this.#bytes += bytes;
  }
}

type SendPriority = 'terminal' | 'interactive' | 'regular' | 'browser';

class WorkspaceHostBudget {
  readonly #sends: number[] = [];
  #nextTokenAt = -Infinity;

  availableAt(now: number, priority: SendPriority, ahead = 0): number {
    while (this.#sends.length && this.#sends[0]! <= now - 1_000) this.#sends.shift();
    const interactive = priority === 'interactive' || priority === 'terminal';
    const limit = interactive ? WORKSPACE_HOST_MESSAGES_PER_SECOND : WORKSPACE_HOST_REGULAR_MESSAGES_PER_SECOND;
    const tokens = ahead + (priority === 'browser' ? 2 : 1);
    const oldest = this.#sends[this.#sends.length + tokens - 1 - limit];
    const rollingAt = oldest === undefined ? now : oldest + 1_000;
    if (interactive) return rollingAt;
    // Starting a browser frame needs a spare token so it gives way to other streams under load.
    const tokenAt = Math.max(this.#nextTokenAt, now) + (tokens - WORKSPACE_HOST_REGULAR_BURST) * hostRefillMs;
    return Math.max(rollingAt, Math.ceil(tokenAt));
  }

  charge(now: number): void {
    this.#sends.push(now);
    this.#nextTokenAt = Math.min(now + WORKSPACE_HOST_REGULAR_BURST * hostRefillMs, Math.max(this.#nextTokenAt, now) + hostRefillMs);
  }
}

export class WorkspaceRealtimeHost {
  readonly #streams = new Map<string, WorkspaceRealtimeStream>();
  readonly #budget = new WorkspaceHostBudget();

  constructor(private readonly client: RealtimeClientPort, private readonly clock: RemoteClock, private readonly authorize: () => Promise<void>, private readonly transport?: WorkspaceStreamTransport) {}

  open(options: WorkspaceRealtimeOpen): () => void {
    const existing = this.#streams.get(options.channel);
    if (existing) {
      const { session, requester, access, stream } = existing.options;
      if (session !== options.session || requester !== options.requester || access !== options.access || stream?.url !== options.stream?.url || stream?.key !== options.stream?.key) throw commandError('request_conflict');
      return () => { void existing.close('cancelled'); };
    }
    const streams = [...this.#streams.values()];
    const requester = streams.filter(stream => stream.options.requester === options.requester);
    const replaced = requester.length >= WORKSPACE_STREAMS_PER_REQUESTER
      ? requester.reduce((oldest, stream) => stream.lastActive < oldest.lastActive ? stream : oldest) : undefined;
    if (streams.length - Number(!!replaced) >= WORKSPACE_STREAMS_PER_HOST ||
      streams.filter(stream => stream !== replaced && stream.options.session === options.session).length >= WORKSPACE_STREAMS_PER_SESSION) {
      throw commandError('busy', 'Too many workspace streams are open.');
    }
    const stream = new WorkspaceRealtimeStream(this.client, this.clock, this.#budget, options, () => this.#streams.delete(options.channel), this.transport);
    stream.open();
    if (replaced) void replaced.close('replaced');
    this.#streams.set(options.channel, stream);
    void stream.join(this.authorize);
    return () => { void stream.close('cancelled'); };
  }

  async close(session?: string): Promise<void> {
    await Promise.all([...this.#streams.values()].filter(stream => session === undefined || stream.options.session === session)
      .map(stream => stream.close('host_closed')));
  }
}

type Outgoing = { messages: WorkspaceDataMessage[]; kind: 'read-response' | 'repository-list-response' | 'serial-response' | 'event' | 'browser'; priority: SendPriority; terminalOutput?: true };

type EventEntry = { event: WorkspaceEvent; bytes: number };

function encodedBytes(value: unknown): number { return Buffer.byteLength(JSON.stringify(value)); }

function isConcurrentRead(method: WorkspaceMethod): boolean {
  return method === 'files.list' || method === 'files.read' ||
    method === 'git.repositories' || method === 'git.status' || method === 'git.diff';
}

class WorkspaceRealtimeStream {
  readonly #decoder = new WorkspaceFrameDecoder();
  readonly #window = new WorkspaceSendWindow();
  readonly #inbound = new TrafficBudget(WORKSPACE_CLIENT_MESSAGES_PER_SECOND);
  readonly #outbound = new TrafficBudget(WORKSPACE_STREAM_MESSAGES_PER_SECOND);
  readonly #terminalBudget = new TrafficBudget(WORKSPACE_TERMINAL_MESSAGES_PER_SECOND);
  readonly #requests: { request: WorkspaceRequest; bytes: number }[] = [];
  readonly #responses: WorkspaceResponse[] = [];
  readonly #events: EventEntry[] = [];
  #requestBytes = 0;
  #eventBytes = 0;
  #channel: BroadcastChannel | undefined;
  #subscription: WorkspaceSubscription | undefined;
  #started = false;
  #viewerPresent = false;
  #lastActive: number;
  #closed = false;
  #joined = false;
  #sending = false;
  #serial: 'watch.start' | 'exclusive' | undefined;
  #reads = 0;
  #repositoryReads = 0;
  #nextStreamTokenAt = -Infinity;
  #nextBrowserAt = -Infinity;
  #terminalInput: { id: string; until: number } | undefined;
  #inlineReplyId: string | undefined;
  #inlineOutputUntil = -Infinity;
  #nextTerminalOutputAt = -Infinity;
  #ack: WorkspaceAck | undefined;
  #browser: WorkspaceEvent<'browser.event'> | undefined;
  #outgoing: Outgoing | undefined;
  #idleTimer: TimerHandle | undefined;
  #viewerLeaveTimer: TimerHandle | undefined;
  #sendTimer: TimerHandle | undefined;
  #ackTimer: TimerHandle | undefined;
  #stallTimer: TimerHandle | undefined;
  #renewTimer: TimerHandle | undefined;
  #floodTimer: TimerHandle | undefined;
  #floodCount = 0;
  #floodSeconds = 0;
  #expiresAt = 0;
  #streamClient: RealtimeClientPort | undefined;

  constructor(private readonly client: RealtimeClientPort, private readonly clock: RemoteClock, private readonly hostBudget: WorkspaceHostBudget,
    readonly options: WorkspaceRealtimeOpen, private readonly remove: () => void, private readonly transport?: WorkspaceStreamTransport) {
    this.#lastActive = clock.now();
  }

  get lastActive(): number { return this.#lastActive; }

  open(): void {
    this.#subscription = this.options.subscribe((event, kind) => this.#event(event, kind));
  }

  async join(authorize: () => Promise<void>): Promise<void> {
    this.options.log?.workspaceOpening(this.options.session, this.options.access, 'remote');
    this.#idle();
    try {
      let client = this.client;
      if (this.options.stream) {
        if (!this.transport) throw new Error('Workspace stream transport is unavailable.');
        const connection = await this.transport.token(this.options.channel);
        this.#validateConnection(connection);
        if (this.#closed) return;
        client = await this.transport.createClient(this.options.stream, connection.token);
        this.#streamClient = client;
        if (this.#closed) { client.realtime.disconnect?.(); return; }
        await client.realtime.setAuth(connection.token);
        if (this.#closed) { client.realtime.disconnect?.(); return; }
        this.#scheduleRenewal(connection.expiresAt);
      } else await authorize();
      if (this.#closed) return;
      const channel = client.channel(workspaceTopic(this.options.channel), { config: {
        private: true, broadcast: { self: false, ack: false }, presence: { enabled: true },
      } });
      this.#channel = channel;
      channel.on('broadcast', { event: WORKSPACE_REALTIME_EVENTS.client }, message => this.#receive(message.payload));
      channel.on('presence', { event: 'sync' }, () => this.#presence());
      channel.subscribe(status => {
        if (this.#closed) return;
        if (status === 'SUBSCRIBED' && !this.#joined) {
          this.#joined = true;
          void this.#track(channel);
        } else if (['SUBSCRIBED', 'CLOSED', 'CHANNEL_ERROR', 'TIMED_OUT'].includes(status)) {
          void this.close(this.#joined ? 'channel_lost' : 'join_failed');
        }
      });
    } catch { await this.close('join_failed'); }
  }

  async close(reason: WorkspaceCloseReason): Promise<void> {
    if (this.#closed) return;
    this.#closed = true;
    this.options.log?.workspaceClosed(this.options.session, 'remote', reason);
    this.remove();
    for (const timer of [this.#idleTimer, this.#viewerLeaveTimer, this.#sendTimer, this.#ackTimer, this.#stallTimer, this.#renewTimer, this.#floodTimer]) {
      if (timer) this.clock.clearTimeout(timer);
    }
    this.#subscription?.close();
    this.#subscription = undefined;
    this.#requests.length = 0;
    this.#responses.length = 0;
    this.#events.length = 0;
    this.#outgoing = this.#browser = undefined;
    const channel = this.#channel;
    this.#channel = undefined;
    if (channel) {
      if (reason === 'replaced') await this.#notifyReplacement(channel);
      try { await ((this.#streamClient ?? this.client).removeChannel?.(channel) ?? channel.unsubscribe()); }
      catch { /* The socket can already be disconnected. */ }
    }
    this.#streamClient?.realtime.disconnect?.();
  }

  async #notifyReplacement(channel: BroadcastChannel): Promise<void> {
    if (channel.state !== 'joined' || !channel.socket?.isConnected() || !channel.track) return;
    let timer: TimerHandle | undefined;
    try {
      await Promise.race([channel.track({ role: 'host', reason: 'replaced' }),
        new Promise<void>(resolve => { timer = schedule(this.clock, resolve, WORKSPACE_REPLACEMENT_NOTICE_MS); })]);
    } catch { /* A disconnected viewer cannot receive the retirement notice. */ }
    finally { if (timer) this.clock.clearTimeout(timer); }
  }

  #validateConnection(connection: WorkspaceStreamConnection): void {
    if (connection.url !== this.options.stream?.url || connection.key !== this.options.stream.key || connection.expiresAt <= this.clock.now()) {
      throw new Error('Invalid workspace stream endpoint or expiry.');
    }
  }

  #scheduleRenewal(expiresAt: number): void {
    this.#expiresAt = expiresAt;
    this.#renewTimer = schedule(this.clock, () => { this.#renewTimer = undefined; void this.#renew(); },
      expiresAt - this.clock.now() - WORKSPACE_STREAM_TOKEN_LIFETIME_MS * 0.2);
  }

  async #renew(): Promise<void> {
    if (this.#closed || !this.transport || !this.#streamClient) return;
    try {
      const connection = await this.transport.token(this.options.channel);
      this.#validateConnection(connection);
      if (this.#closed) return;
      await this.#streamClient.realtime.setAuth(connection.token);
      if (!this.#closed) this.#scheduleRenewal(connection.expiresAt);
    } catch (error) {
      if (this.#closed) return;
      const status = typeof error === 'object' && error !== null && 'httpStatus' in error ? error.httpStatus : undefined;
      if (status === 403 || status === 404 || this.clock.now() >= this.#expiresAt) { await this.close('channel_lost'); return; }
      this.#renewTimer = schedule(this.clock, () => { this.#renewTimer = undefined; void this.#renew(); },
        Math.min(5_000, this.#expiresAt - this.clock.now()));
    }
  }

  #checkFlood(): void {
    this.#floodTimer = undefined;
    if (this.#closed) return;
    this.#floodSeconds = this.#floodCount > 30 ? this.#floodSeconds + 1 : 0;
    this.#floodCount = 0;
    if (this.#floodSeconds >= 5) {
      void this.transport?.report(this.options.channel).catch(() => {});
      void this.close('traffic_limit');
      return;
    }
    if (this.#floodSeconds) this.#floodTimer = schedule(this.clock, () => this.#checkFlood(), 1_000);
  }

  async #track(channel: BroadcastChannel): Promise<void> {
    try {
      if (await channel.track?.({ role: 'host' }) !== 'ok') { await this.close('join_failed'); return; }
      this.#presence();
    } catch { await this.close('join_failed'); }
  }

  #hasViewer(): boolean {
    return !!this.#channel && Object.values(this.#channel.presenceState()).some(entries => entries.some(entry => entry.role === 'viewer'));
  }

  #presence(): void {
    if (this.#closed || !this.#joined || !this.#channel) return;
    if (this.#hasViewer()) {
      if (!this.#viewerPresent) this.#lastActive = this.clock.now();
      this.#viewerPresent = true;
      this.#started = true;
      if (this.#viewerLeaveTimer) this.clock.clearTimeout(this.#viewerLeaveTimer);
      this.#viewerLeaveTimer = undefined;
      this.#idle();
    } else if (this.#viewerPresent) {
      this.#viewerPresent = false;
      if (this.#idleTimer) this.clock.clearTimeout(this.#idleTimer);
      this.#idleTimer = undefined;
      this.#viewerLeaveTimer = schedule(this.clock, () => {
        this.#viewerLeaveTimer = undefined;
        if (this.#hasViewer()) this.#presence();
        else void this.close('viewer_left');
      }, WORKSPACE_VIEWER_LEAVE_MS);
    } else if (!this.#viewerLeaveTimer) this.#idle();
  }

  #idle(): void {
    this.#idleTimer ??= schedule(this.clock, () => {
      this.#idleTimer = undefined;
      if (!this.#joined || !this.#viewerPresent && !this.#hasViewer()) { void this.close('viewer_idle'); return; }
      if (this.#channel?.socket && !this.#channel.socket.isConnected()) { void this.close('channel_lost'); return; }
      this.#presence();
    }, WORKSPACE_VIEWER_IDLE_MS);
  }

  #receive(value: unknown): void {
    if (this.#closed || !this.#joined) return;
    const now = this.clock.now();
    this.#floodCount++;
    this.#floodTimer ??= schedule(this.clock, () => this.#checkFlood(), 1_000);
    try {
      const bytes = encodedBytes(value);
      if (bytes > WORKSPACE_LIMITS.messageBytes || this.#inbound.availableAt(bytes, now) > now) { void this.close('traffic_limit'); return; }
      this.#inbound.charge(bytes, now);
      const before = this.#decoder.lostMessages;
      const decoded = this.#decoder.push(value, now);
      if (decoded.type === 'ack') {
        if (this.#window.acknowledge(decoded)) { this.#lastActive = now; this.#watchForStalledWindow(); void this.#flush(); }
        return;
      }
      if (this.#decoder.lostMessages > before) { void this.close('resync_required'); return; }
      if (decoded.acknowledgementDue) this.#acknowledge();
      else this.#ackTimer ??= schedule(this.clock, () => this.#acknowledge(), WORKSPACE_LIMITS.acknowledgementIdleMs);
      if (!decoded.frame) return;
      if (decoded.frame.type !== 'request') { void this.close('invalid_message'); return; }
      this.#started = true;
      this.#lastActive = now;
      this.#enqueue(decoded.frame);
    } catch { void this.close('invalid_message'); }
  }

  #acknowledge(): void {
    if (this.#ackTimer) this.clock.clearTimeout(this.#ackTimer);
    this.#ackTimer = undefined;
    const ack = this.#decoder.takeAcknowledgement(this.clock.now());
    if (ack) { this.#ack = ack; void this.#flush(); }
  }

  #watchForStalledWindow(): void {
    if (this.#stallTimer) this.clock.clearTimeout(this.#stallTimer);
    this.#stallTimer = this.#window.unacknowledgedBytes ? schedule(this.clock, () => { void this.close('acknowledgement_timeout'); }, ackTimeoutMs) : undefined;
  }

  #enqueue(request: WorkspaceRequest): void {
    const bytes = encodedBytes(request);
    if (this.#requests.length >= maxQueuedRequests ||
      (this.#serial || this.#reads || this.#requests.length) && this.#requestBytes + bytes > queueBytes) { void this.close('queue_full'); return; }
    this.#requests.push({ request, bytes });
    this.#requestBytes += bytes;
    this.#process();
  }

  #process(): void {
    const subscription = this.#subscription;
    if (!subscription) return;
    while (!this.#closed && this.#serial !== 'exclusive') {
      const entry = this.#requests[0];
      if (!entry) return;
      const { method } = entry.request;
      if (isConcurrentRead(method)) {
        // Keep the slot until the last send so a stalled viewer cannot queue more large results.
        if (this.#reads >= maxConcurrentReads) return;
        this.#reads++;
        if (method === 'git.repositories') this.#repositoryReads++;
      } else {
        const blockingReads = method === 'terminal.write' ? this.#reads - this.#repositoryReads : this.#reads;
        if (this.#serial || blockingReads && method !== 'watch.start') return;
        this.#serial = method === 'watch.start' ? method : 'exclusive';
      }
      this.#requests.shift();
      this.#requestBytes -= entry.bytes;
      void this.#call(subscription, entry.request);
    }
  }

  async #call(subscription: WorkspaceSubscription, request: WorkspaceRequest): Promise<void> {
    const { id, method, params } = request;
    const header = { type: 'response', re: id, method } as const;
    let response: WorkspaceResponse;
    try {
      if (this.options.access === 'view' && WorkspaceMethods[method].access === 'control') {
        throw new WorkspaceError('forbidden', 'This workspace method requires control access.');
      }
      if (request.method === 'terminal.write' && request.params.data.length) {
        const { id } = request.params;
        const now = this.clock.now();
        this.#terminalInput = { id, until: now + terminalEchoPriorityMs };
        this.#inlineOutputUntil = now + inlineOutputWaitMs;
      }
      const result = await subscription.call(method, params, this.options.access);
      response = { ...header, outcome: 'accepted', result } as WorkspaceResponse;
    } catch (error) {
      if (!(error instanceof WorkspaceError || error instanceof ProtocolValidationError)) this.options.log?.workspaceFailure(method, 'unavailable');
      response = { ...header, outcome: 'rejected', error: error instanceof WorkspaceError
        ? { code: error.code, message: redact(error.message), retryable: error.retryable }
        : error instanceof ProtocolValidationError
          ? { code: 'invalid_request', message: 'Invalid workspace request.', retryable: false }
          : { code: 'unavailable', message: 'The workspace operation could not finish.', retryable: true } } as WorkspaceResponse;
    }
    if (this.#closed) return;
    if (request.method === 'terminal.write') {
      this.#inlineReplyId = response.outcome === 'accepted' && request.params.inlineOutput && request.params.data.length ? request.params.id : undefined;
      this.#inlineOutputUntil = this.#inlineReplyId ? this.clock.now() + inlineOutputWaitMs : -Infinity;
    }
    this.#responses.push(response);
    void this.#flush();
  }

  #event(event: WorkspaceEvent, kind: 'browser-frame' | undefined): void {
    if (this.#closed || !this.#started || this.options.access === 'view' &&
      (event.event === 'terminal.data' || event.event === 'terminal.exit')) return;
    if (kind === 'browser-frame' && event.event === 'browser.event' && event.data.type === 'message') {
      if (Buffer.byteLength(event.data.data) <= WORKSPACE_LIMITS.frameBytes) this.#browser = event;
    } else {
      if (event.event === 'browser.event' && event.data.type === 'close' && this.#browser?.data.id === event.data.id) this.#browser = undefined;
      const tail = this.#events.at(-1);
      let bytes = encodedBytes(event);
      if (event.event === 'terminal.data' && tail?.event.event === 'terminal.data' && event.data.id === tail.event.data.id &&
        event.data.offset === tail.event.data.offset + tail.event.data.data.length && tail.bytes + bytes <= maxTerminalBatchBytes &&
        this.#tailRateLimited(tail)) {
        const combined = { ...tail.event, data: { ...tail.event.data, data: tail.event.data.data + event.data.data } };
        this.#eventBytes -= tail.bytes;
        this.#events.pop();
        event = combined;
        bytes = encodedBytes(event);
      }
      if (this.#events.length >= maxQueuedEvents || this.#eventBytes + bytes > queueBytes) { void this.close('queue_full'); return; }
      this.#events.push({ event, bytes });
      this.#eventBytes += bytes;
    }
    void this.#flush();
  }

  #isTerminalOutput(event: WorkspaceEvent | undefined, now: number): event is WorkspaceEvent<'terminal.data'> {
    const input = this.#terminalInput;
    return event?.event === 'terminal.data' && input !== undefined && event.data.id === input.id && now <= input.until;
  }

  #tailRateLimited(tail: EventEntry): boolean {
    const now = this.clock.now();
    const ahead = this.#events.length - 1 + (this.#outgoing?.messages.length ?? 0) + Number(!!this.#ack) + this.#responses.length;
    if (this.#isTerminalOutput(tail.event, now)) {
      return now < this.#nextTerminalOutputAt || now < this.#inlineOutputUntil ||
        this.#availableAt(WORKSPACE_LIMITS.messageBytes, now, 'terminal', ahead) > now;
    }
    return this.#availableAt(WORKSPACE_LIMITS.messageBytes, now, 'regular', ahead) > now;
  }

  #availableAt(bytes: number, now: number, priority: SendPriority, ahead = 0): number {
    const hostAt = this.hostBudget.availableAt(now, priority, ahead);
    if (priority === 'terminal') return Math.max(hostAt, this.#terminalBudget.availableAt(bytes, now));
    // The bucket refills one token per interval, up to one burst.
    const tokenAt = Math.max(this.#nextStreamTokenAt, now) + (ahead + 1 - WORKSPACE_STREAM_MESSAGE_BURST) * streamRefillMs;
    return Math.max(tokenAt, this.#outbound.availableAt(bytes, now), hostAt);
  }

  #nextPriority(now: number): SendPriority {
    if (this.#ack) return 'interactive';
    if (this.#outgoing) return this.#outgoing.priority;
    const response = this.#responses[0];
    if (response) {
      const { method } = response;
      if (method === 'terminal.write' && this.options.access === 'control') return 'terminal';
      return method === 'terminal.resize' || method === 'browser.send' ? 'interactive' : 'regular';
    }
    if (this.#events.length) return this.#terminalEventIndex(now) >= 0 ? 'terminal' : 'regular';
    return 'browser';
  }

  #terminalEventIndex(now: number): number {
    const input = this.#terminalInput;
    if (!input || now > input.until) return -1;
    const index = this.#events.findIndex(({ event }) => (event.event === 'terminal.data' || event.event === 'terminal.exit') && event.data.id === input.id);
    return this.#events[index]?.event.event === 'terminal.data' ? index : -1;
  }

  #takeEvent(index: number): EventEntry | undefined {
    const [next] = this.#events.splice(index, 1);
    if (next) this.#eventBytes -= next.bytes;
    return next;
  }

  #inlineOutput(now: number) {
    const index = this.#inlineReplyId ? this.#terminalEventIndex(now) : -1;
    const first = this.#events[index];
    if (first?.event.event === 'terminal.data' && first.bytes <= WORKSPACE_LIMITS.messageBytes - 1024) {
      return { index, output: first.event.data };
    }
  }

  #nextFrame(now: number): { frame: WorkspaceFrame; kind: Outgoing['kind']; terminalOutput?: true } | undefined {
    const reply = this.#responses.shift();
    if (reply) {
      if (reply.method === 'terminal.write') {
        const inline = this.#inlineOutput(now);
        this.#inlineReplyId = undefined;
        this.#inlineOutputUntil = -Infinity;
        if (reply.outcome === 'accepted' && inline) {
          this.#takeEvent(inline.index);
          return { frame: { ...reply, output: inline.output }, kind: 'serial-response', terminalOutput: true };
        }
      }
      if (reply.method === 'git.repositories') return { frame: reply, kind: 'repository-list-response' };
      return { frame: reply, kind: isConcurrentRead(reply.method) ? 'read-response' : 'serial-response' };
    }
    const terminalIndex = this.#terminalEventIndex(now);
    const next = this.#takeEvent(Math.max(0, terminalIndex));
    if (next) return { frame: next.event, kind: 'event', ...(terminalIndex >= 0 ? { terminalOutput: true } : {}) };
    if (this.#browser && now >= this.#nextBrowserAt) {
      const frame = this.#browser;
      this.#browser = undefined;
      return { frame, kind: 'browser' };
    }
  }

  #wakeAt(time: number): void {
    this.#sendTimer = schedule(this.clock, () => { this.#sendTimer = undefined; void this.#flush(); }, time - this.clock.now());
  }

  async #flush(): Promise<void> {
    if (this.#sending || this.#closed || !this.#channel || !this.#subscription) return;
    const channel = this.#channel;
    this.#sending = true;
    if (this.#sendTimer) this.clock.clearTimeout(this.#sendTimer);
    this.#sendTimer = undefined;
    try {
      while (!this.#closed && (this.#ack || this.#outgoing || this.#responses.length || this.#events.length || this.#browser)) {
        const now = this.clock.now();
        const priority = this.#nextPriority(now);
        let message: WorkspaceMessage;
        if (this.#ack) message = this.#ack;
        else {
          if (!this.#outgoing) {
            // Wait before encoding so the newest browser image can replace one that has not started sending.
            if (priority !== 'terminal' && this.#window.unacknowledgedBytes + WORKSPACE_LIMITS.messageBytes > WORKSPACE_LIMITS.unacknowledgedBytes) return;
            if (this.#responses[0]?.method === 'terminal.write' && this.#inlineReplyId && now < this.#inlineOutputUntil && !this.#inlineOutput(now)) {
              this.#wakeAt(this.#inlineOutputUntil); return;
            }
            const outputAt = priority === 'terminal' && !this.#responses.length ? Math.max(this.#nextTerminalOutputAt, this.#inlineOutputUntil) : now;
            const available = Math.max(outputAt, this.#availableAt(WORKSPACE_LIMITS.messageBytes, now, priority));
            if (available > now) { this.#wakeAt(available); return; }
            const next = this.#nextFrame(now);
            if (!next) { this.#wakeAt(this.#nextBrowserAt); return; }
            this.#outgoing = { kind: next.kind, priority, ...(next.terminalOutput ? { terminalOutput: true } : {}), messages: encodeWorkspaceFrame(next.frame, this.#window.nextSequence) };
          }
          message = this.#outgoing.messages[0]!;
        }
        const bytes = encodedBytes(message);
        const available = this.#availableAt(bytes, now, priority);
        if (available > now) { this.#wakeAt(available); return; }
        if (message.type === 'ack') this.#ack = undefined;
        else {
          if (!this.#window.trySend(message)) return;
          this.#outgoing!.messages.shift();
          this.#stallTimer ??= schedule(this.clock, () => { void this.close('acknowledgement_timeout'); }, ackTimeoutMs);
        }
        const sentAt = this.clock.now();
        if (priority === 'terminal') {
          this.#terminalBudget.charge(bytes, sentAt);
          if (this.#outgoing?.terminalOutput) this.#nextTerminalOutputAt = sentAt + terminalOutputIntervalMs;
        } else {
          this.#outbound.charge(bytes, sentAt);
          this.#nextStreamTokenAt = Math.max(this.#nextStreamTokenAt, sentAt) + streamRefillMs;
        }
        this.hostBudget.charge(sentAt);
        if (this.#outgoing?.kind === 'browser' && (message.type === 'frame' || message.type === 'part' && message.sequence === message.first)) {
          this.#nextBrowserAt = sentAt + browserIntervalMs;
          this.#outgoing.priority = 'regular';
        }
        // Supabase's send falls back to HTTP if the socket cannot send.
        if (channel.state !== 'joined' || !channel.socket?.isConnected() ||
          await channel.send({ type: 'broadcast', event: WORKSPACE_REALTIME_EVENTS.host, payload: message }) !== 'ok') {
          await this.close('send_failed'); return;
        }
        if (this.#outgoing && !this.#outgoing.messages.length) {
          const { kind } = this.#outgoing;
          this.#outgoing = undefined;
          if (kind === 'read-response' || kind === 'repository-list-response') {
            this.#reads--;
            if (kind === 'repository-list-response') this.#repositoryReads--;
            this.#process();
          } else if (kind === 'serial-response') { this.#serial = undefined; this.#process(); }
        }
      }
    } catch { await this.close('send_failed'); }
    finally { this.#sending = false; }
  }
}

import {
  parseOperationResult, WORKSPACE_STREAM_TOKEN_LIFETIME_MS, workspaceTopic, type HostCapabilities, type WorkspaceAccess,
  type WorkspaceRequest, type WorkspaceStreamConnection, type WorkspaceStreamToken,
} from '@felan-ai/session-protocol';
import { retryDelay, type SessionClock, type SessionRetryOptions } from './clock.js';
import type { DatabaseWireChannel, DatabaseWireRealtime } from './database-channel.js';
import { commandId } from './stored-commands.js';
import { StoredWireError, type StoredWire } from './stored-wire.js';
import { WorkspaceError, type WorkspaceState, type WorkspaceTransport, type WorkspaceTransportHandlers } from './workspace-client.js';
import { WorkspaceRealtimeStream } from './workspace-realtime-stream.js';

export interface DatabaseWorkspaceOptions {
  session: string;
  capabilities: HostCapabilities;
  access: WorkspaceAccess;
}

export interface WorkspaceStreamRealtimeConnection extends DatabaseWireRealtime<DatabaseWireChannel> {
  close(): void;
}

export interface WorkspaceStreamOptions {
  createConnection(stream: WorkspaceStreamConnection, signal: AbortSignal): WorkspaceStreamRealtimeConnection | Promise<WorkspaceStreamRealtimeConnection>;
  /** Report HTTP 403 or 404 as a StoredWireError with code 'forbidden' or 'not_found'. */
  renew(channel: string, signal: AbortSignal): Promise<WorkspaceStreamToken>;
}

export function workspaceChannelConfig() {
  return { config: {
    private: true, presence: { key: crypto.getRandomValues(new Uint32Array(4)).join('-'), enabled: true },
    broadcast: { self: false, ack: false },
  } } as const;
}

type Join = (topic: string, signal: AbortSignal) => Promise<{ channel: DatabaseWireChannel; close(): void }>;
interface Attempt {
  id: string;
  abort: AbortController;
  cancelDeadline: () => void;
  cancelReconnectGrace?: () => void;
  cancelPoll?: () => void;
  outcomeChecks: number;
  pollBackoff: number;
  checking?: true;
  checkOnPresence?: true;
  closeChannel?: () => void;
  cancelRenewal?: () => void;
  cancelExpiry?: () => void;
  stream?: WorkspaceRealtimeStream;
  topicFailure?: { state: WorkspaceState; reconnect: boolean };
  accepted: boolean;
  present: boolean;
}

function refusal(code: string): WorkspaceState {
  switch (code) {
    case 'unsupported': case 'unsupported_operation': case 'unsupported_schema': case 'protocol_mismatch': return 'unsupported';
    case 'access_off': return 'access-off';
    case 'not_shared': return 'not-shared';
    case 'busy': return 'busy';
    case 'host_offline': case 'unavailable': case 'expired': case 'indeterminate': case 'rate_limited': return 'offline';
    default: return 'denied';
  }
}

function wireRefusal(error: unknown): WorkspaceState {
  return error instanceof StoredWireError || error instanceof WorkspaceError ? refusal(error.code) : 'offline';
}

const openTimeoutMs = 30_000;
const reconnectGraceMs = 3_000;
const pollBackoffMs = [100, 200, 400, 800];
// Keep the previous 30-query budget, with one query available for host presence.
const maxOutcomeChecks = 30;
const steadyPollMs = 1_150;
const maxBusyRetries = 3;
const renewalLeadMs = WORKSPACE_STREAM_TOKEN_LIFETIME_MS / 5;

export class WorkspaceRealtimeTransport implements WorkspaceTransport {
  #handlers: WorkspaceTransportHandlers | undefined;
  #attempt: Attempt | undefined;
  #cancelRetry: (() => void) | undefined;
  #retryCount = 0;
  #busyRetryCount = 0;

  constructor(private readonly wire: Pick<StoredWire, 'send' | 'outcomes'>, private readonly join: Join,
    private readonly options: DatabaseWorkspaceOptions, private readonly clock: SessionClock, private readonly retry: SessionRetryOptions,
    private readonly streamOptions?: WorkspaceStreamOptions) {}

  get features(): readonly string[] | undefined { return this.options.capabilities.features; }

  connect(handlers: WorkspaceTransportHandlers, signal: AbortSignal): void {
    if (signal.aborted) return;
    if (this.#handlers) throw new WorkspaceError('busy', 'The workspace transport is already in use.', false);
    this.#handlers = handlers;
    signal.addEventListener('abort', () => {
      this.#handlers = undefined;
      this.#cancelRetry?.();
      this.#cancelRetry = undefined;
      this.#retryCount = 0;
      this.#busyRetryCount = 0;
      this.#retire();
    }, { once: true });
    const { capabilities: { workspace }, access } = this.options;
    if (!workspace) handlers.state('unsupported');
    else if (workspace.access === 'off') handlers.state('access-off');
    else if (workspace.access === 'view' && access === 'control') handlers.state('denied');
    else this.#open();
  }

  send(request: WorkspaceRequest, signal: AbortSignal): Promise<void> {
    const attempt = this.#attempt;
    if (!attempt?.accepted || !attempt.stream || !attempt.present) {
      return Promise.reject(new WorkspaceError('unavailable', 'The workspace stream is not ready.', true));
    }
    return attempt.stream.send(request, signal);
  }

  #open(reconnect?: 'grace' | 'offline'): void {
    const attempt: Attempt = {
      id: commandId(this.clock.now()), abort: new AbortController(), accepted: false, present: false, outcomeChecks: 0, pollBackoff: 0,
      cancelDeadline: this.clock.setTimeout(() => {
        if (this.#applyTopicFailure(attempt)) return;
        // The host may have replaced an accepted stream before the viewer saw its presence.
        this.#fail(attempt, 'offline', !attempt.accepted || attempt.present);
      }, openTimeoutMs),
    };
    this.#attempt = attempt;
    if (reconnect === 'grace') {
      // Report the outage before the open deadline without discarding a slow host reply.
      attempt.cancelReconnectGrace = this.clock.setTimeout(() => {
        if (this.#attempt === attempt) this.#handlers?.state('offline');
      }, reconnectGraceMs);
    }
    if (reconnect !== 'offline') this.#handlers?.state('connecting');
    if (this.#attempt === attempt) void this.#submit(attempt);
  }

  async #submit(attempt: Attempt): Promise<void> {
    const { id, abort: { signal } } = attempt;
    const { session, access } = this.options;
    try {
      const accepted = await this.wire.send({ id, command: { op: 'workspace.open', session, params: { access } } }, { signal });
      if (this.#attempt !== attempt) return;
      if (accepted.id !== id) { this.#fail(attempt, 'denied'); return; }
      // Insertion makes the topic joinable. Only enable calls after the host accepts and tracks presence.
      if (accepted.stream) {
        if (!this.streamOptions) { this.#fail(attempt, 'unsupported'); return; }
        void this.#joinTopic(attempt, { endpoint: accepted.stream, options: this.streamOptions });
      } else void this.#joinTopic(attempt);
      void this.#poll(attempt);
    } catch (error) { this.#fail(attempt, wireRefusal(error)); }
  }

  async #joinTopic(attempt: Attempt, project?: { endpoint: WorkspaceStreamConnection; options: WorkspaceStreamOptions }): Promise<void> {
    const { signal } = attempt.abort;
    try {
      const topic = workspaceTopic(attempt.id);
      let channel: DatabaseWireChannel;
      if (project) {
        const { endpoint, options } = project;
        if (endpoint.expiresAt <= this.clock.now()) throw new StoredWireError('unavailable');
        const connection = await options.createConnection(endpoint, signal);
        if (signal.aborted) { connection.close(); return; }
        attempt.closeChannel = () => connection.close();
        await connection.realtime.setAuth(endpoint.token);
        if (signal.aborted) return;
        if (endpoint.expiresAt <= this.clock.now()) throw new StoredWireError('unavailable');
        channel = connection.channel(topic, workspaceChannelConfig());
        this.#watchToken(attempt, connection, options, endpoint.expiresAt);
      } else {
        const joined = await this.join(topic, signal);
        if (signal.aborted) { joined.close(); return; }
        attempt.closeChannel = joined.close;
        channel = joined.channel;
      }
      const stream = new WorkspaceRealtimeStream(channel, this.clock, {
        hostPresent: () => {
          if (attempt.checking) attempt.checkOnPresence = true;
          else void this.#poll(attempt);
        },
        ready: () => { attempt.present = true; this.#ready(attempt); },
        frame: frame => { if (this.#attempt === attempt && attempt.accepted && attempt.present) this.#handlers?.frame(frame); },
        lost: state => this.#failTopic(attempt, state ?? 'offline', state === undefined),
      });
      attempt.stream = stream;
      stream.subscribe();
    } catch (error) {
      const state = wireRefusal(error);
      this.#failTopic(attempt, state, state === 'offline');
    }
  }

  #watchToken(attempt: Attempt, connection: WorkspaceStreamRealtimeConnection, options: WorkspaceStreamOptions, expiresAt: number): void {
    attempt.cancelExpiry?.();
    const { signal } = attempt.abort;
    const remaining = Math.min(expiresAt - this.clock.now(), WORKSPACE_STREAM_TOKEN_LIFETIME_MS);
    attempt.cancelExpiry = this.clock.setTimeout(() => this.#failTopic(attempt, 'offline', true), remaining);
    const renew = async (retries: number) => {
      if (signal.aborted) return;
      try {
        const token = await options.renew(attempt.id, signal);
        if (signal.aborted) return;
        if (token.expiresAt <= expiresAt || this.clock.now() >= expiresAt) throw new StoredWireError('unavailable');
        await connection.realtime.setAuth(token.token);
        if (!signal.aborted) this.#watchToken(attempt, connection, options, token.expiresAt);
      } catch (error) {
        if (signal.aborted) return;
        if (error instanceof StoredWireError && (error.code === 'forbidden' || error.code === 'not_found')) {
          this.#failTopic(attempt, 'denied', true);
        } else {
          attempt.cancelRenewal = this.clock.setTimeout(() => { void renew(retries + 1); }, retryDelay(retries, this.retry));
        }
      }
    };
    attempt.cancelRenewal = this.clock.setTimeout(() => { void renew(0); }, Math.max(0, remaining - renewalLeadMs));
  }

  async #poll(attempt: Attempt): Promise<void> {
    if (this.#attempt !== attempt || attempt.accepted || attempt.checking || attempt.outcomeChecks >= maxOutcomeChecks) return;
    attempt.checking = true;
    attempt.outcomeChecks++;
    try {
      const { commands } = await this.wire.outcomes([attempt.id], { signal: attempt.abort.signal });
      if (this.#attempt !== attempt) return;
      const outcome = commands.find(row => row.id === attempt.id && row.op === 'workspace.open' &&
        (row.session === undefined || row.session.toLowerCase() === this.options.session.toLowerCase()));
      if (outcome?.state === 'expired') { this.#fail(attempt, 'offline'); return; }
      const reply = outcome?.outcome;
      if (reply?.outcome === 'accepted') {
        let channel: string | undefined;
        try { ({ channel } = parseOperationResult('workspace.open', reply.result)); } catch { /* An unreadable outcome cannot authorize a topic. */ }
        if (reply.re !== attempt.id || channel !== attempt.id) {
          this.#fail(attempt, 'denied'); return;
        }
        attempt.accepted = true;
        attempt.cancelPoll?.();
        delete attempt.cancelPoll;
        if (!this.#applyTopicFailure(attempt)) this.#ready(attempt);
        return;
      }
      if (reply) {
        this.#fail(attempt, refusal(reply.outcome === 'expired' ? 'expired' : reply.error.code));
        return;
      }
    } catch (error) {
      const state = wireRefusal(error);
      if (state !== 'offline') {
        this.#fail(attempt, state);
        return;
      }
    } finally { delete attempt.checking; }
    if (this.#attempt !== attempt || attempt.outcomeChecks >= maxOutcomeChecks) return;
    if (attempt.checkOnPresence) {
      delete attempt.checkOnPresence;
      void this.#poll(attempt);
    } else if (!attempt.cancelPoll) {
      const delay = pollBackoffMs[attempt.pollBackoff++] ?? steadyPollMs;
      attempt.cancelPoll = this.clock.setTimeout(() => {
        delete attempt.cancelPoll;
        void this.#poll(attempt);
      }, delay);
    }
  }

  #ready(attempt: Attempt): void {
    if (this.#attempt !== attempt || !attempt.accepted || !attempt.present) return;
    attempt.cancelDeadline();
    attempt.cancelReconnectGrace?.();
    this.#retryCount = 0;
    this.#busyRetryCount = 0;
    this.#handlers?.state('ready');
  }

  #failTopic(attempt: Attempt, state: WorkspaceState, reconnect: boolean): void {
    if (this.#attempt !== attempt) return;
    // The host can reject the command even if the viewer joined the topic first.
    if (!attempt.accepted && state !== 'replaced') attempt.topicFailure ??= { state, reconnect };
    else this.#fail(attempt, state, reconnect);
  }

  #applyTopicFailure(attempt: Attempt): boolean {
    const failure = attempt.topicFailure;
    if (!failure) return false;
    this.#fail(attempt, failure.state, failure.reconnect);
    return true;
  }

  #fail(attempt: Attempt, state: WorkspaceState, reconnect = false): void {
    if (this.#attempt !== attempt) return;
    this.#retire();
    const retryBusy = state === 'busy' && this.#busyRetryCount < maxBusyRetries;
    const firstOfflineRetry = state === 'offline' && reconnect && this.#retryCount === 0;
    if (retryBusy || reconnect) {
      const retries = retryBusy ? this.#busyRetryCount++ : this.#retryCount++;
      this.#cancelRetry = this.clock.setTimeout(() => {
        this.#cancelRetry = undefined;
        this.#open(firstOfflineRetry ? 'grace' : state === 'offline' ? 'offline' : undefined);
      }, retryDelay(retries, this.retry));
    }
    this.#handlers?.state(retryBusy || firstOfflineRetry ? 'connecting' : state);
  }

  #retire(): void {
    const attempt = this.#attempt;
    if (!attempt) return;
    this.#attempt = undefined;
    attempt.cancelDeadline();
    attempt.cancelReconnectGrace?.();
    attempt.cancelPoll?.();
    attempt.cancelRenewal?.();
    attempt.cancelExpiry?.();
    attempt.abort.abort();
    attempt.stream?.close();
    attempt.closeChannel?.();
  }
}

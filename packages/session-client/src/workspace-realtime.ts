import { parseOperationResult, workspaceTopic, type HostCapabilities, type WorkspaceAccess, type WorkspaceRequest } from '@felan-ai/session-protocol';
import { retryDelay, type SessionClock, type SessionRetryOptions } from './clock.js';
import type { DatabaseWireChannel } from './database-channel.js';
import { commandId } from './stored-commands.js';
import { StoredWireError, type StoredWire } from './stored-wire.js';
import { WorkspaceError, type WorkspaceState, type WorkspaceTransport, type WorkspaceTransportHandlers } from './workspace-client.js';
import { WorkspaceRealtimeStream } from './workspace-realtime-stream.js';

export interface DatabaseWorkspaceOptions {
  session: string;
  capabilities: HostCapabilities;
  access: WorkspaceAccess;
}

type Join = (topic: string, signal: AbortSignal) => Promise<{ channel: DatabaseWireChannel; close(): void }>;
interface Attempt {
  id: string;
  abort: AbortController;
  cancelDeadline: () => void;
  cancelPoll?: () => void;
  closeChannel?: () => void;
  stream?: WorkspaceRealtimeStream;
  accepted: boolean;
  present: boolean;
}

function refusal(code: string): WorkspaceState {
  switch (code) {
    case 'unsupported': case 'unsupported_operation': case 'unsupported_schema': case 'protocol_mismatch': return 'unsupported';
    case 'access_off': return 'access-off';
    case 'not_shared': return 'not-shared';
    case 'host_offline': case 'unavailable': case 'expired': case 'indeterminate': case 'busy': case 'rate_limited': return 'offline';
    default: return 'denied';
  }
}

function wireRefusal(error: unknown): WorkspaceState {
  return error instanceof StoredWireError || error instanceof WorkspaceError ? refusal(error.code) : 'offline';
}

const openTimeoutMs = 30_000;
const pollMs = 1_000;

export class WorkspaceRealtimeTransport implements WorkspaceTransport {
  #handlers: WorkspaceTransportHandlers | undefined;
  #attempt: Attempt | undefined;
  #cancelRetry: (() => void) | undefined;
  #retryCount = 0;

  constructor(private readonly wire: Pick<StoredWire, 'send' | 'outcomes'>, private readonly join: Join,
    private readonly options: DatabaseWorkspaceOptions, private readonly clock: SessionClock, private readonly retry: SessionRetryOptions) {}

  connect(handlers: WorkspaceTransportHandlers, signal: AbortSignal): void {
    if (signal.aborted) return;
    if (this.#handlers) throw new WorkspaceError('busy', 'The workspace transport is already in use.', false);
    this.#handlers = handlers;
    signal.addEventListener('abort', () => {
      this.#handlers = undefined;
      this.#cancelRetry?.();
      this.#cancelRetry = undefined;
      this.#retryCount = 0;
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

  #open(): void {
    const attempt: Attempt = {
      id: commandId(this.clock.now()), abort: new AbortController(), accepted: false, present: false,
      cancelDeadline: this.clock.setTimeout(() => this.#fail(attempt, 'offline', true), openTimeoutMs),
    };
    this.#attempt = attempt;
    this.#handlers?.state('connecting');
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
      void this.#joinTopic(attempt);
      void this.#poll(attempt);
    } catch (error) { this.#fail(attempt, wireRefusal(error)); }
  }

  async #joinTopic(attempt: Attempt): Promise<void> {
    try {
      const { channel, close } = await this.join(workspaceTopic(attempt.id), attempt.abort.signal);
      if (this.#attempt !== attempt) { close(); return; }
      attempt.closeChannel = close;
      const stream = new WorkspaceRealtimeStream(channel, this.clock, {
        ready: () => { attempt.present = true; this.#ready(attempt); },
        frame: frame => { if (this.#attempt === attempt && attempt.accepted && attempt.present) this.#handlers?.frame(frame); },
        lost: denied => this.#fail(attempt, denied ? 'denied' : 'offline', !denied),
      });
      attempt.stream = stream;
      stream.subscribe();
    } catch (error) {
      const state = wireRefusal(error);
      this.#fail(attempt, state, state === 'offline');
    }
  }

  async #poll(attempt: Attempt): Promise<void> {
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
        this.#ready(attempt);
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
    }
    if (this.#attempt === attempt) attempt.cancelPoll = this.clock.setTimeout(() => { void this.#poll(attempt); }, pollMs);
  }

  #ready(attempt: Attempt): void {
    if (this.#attempt !== attempt || !attempt.accepted || !attempt.present) return;
    attempt.cancelDeadline();
    this.#retryCount = 0;
    this.#handlers?.state('ready');
  }

  #fail(attempt: Attempt, state: WorkspaceState, reconnect = false): void {
    if (this.#attempt !== attempt) return;
    this.#retire();
    if (reconnect) {
      this.#cancelRetry = this.clock.setTimeout(() => {
        this.#cancelRetry = undefined;
        this.#open();
      }, retryDelay(this.#retryCount++, this.retry));
    }
    this.#handlers?.state(state);
  }

  #retire(): void {
    const attempt = this.#attempt;
    if (!attempt) return;
    this.#attempt = undefined;
    attempt.cancelDeadline();
    attempt.cancelPoll?.();
    attempt.abort.abort();
    attempt.stream?.close();
    attempt.closeChannel?.();
  }
}

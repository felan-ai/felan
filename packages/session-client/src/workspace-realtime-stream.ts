import {
  encodeWorkspaceFrame, WORKSPACE_LIMITS, WORKSPACE_REALTIME_EVENTS, WorkspaceFrameDecoder, WorkspaceSendWindow,
  type WorkspaceDataMessage, type WorkspaceMessage, type WorkspaceRequest,
} from '@felan-ai/session-protocol';
import type { SessionClock } from './clock.js';
import type { DatabaseWireChannel } from './database-channel.js';
import { WorkspaceError, type WorkspaceTransportHandlers } from './workspace-client.js';

interface WorkspaceChannel extends DatabaseWireChannel {
  on(type: 'broadcast', filter: { event: string }, callback: (message: unknown) => void): unknown;
  on(type: 'presence', filter: { event: 'sync' }, callback: () => void): unknown;
  track(payload: Record<string, unknown>): PromiseLike<unknown>;
  presenceState(): unknown;
  send(args: { type: 'broadcast'; event: string; payload: WorkspaceMessage }): PromiseLike<unknown>;
  state: string;
  socket: { isConnected(): boolean };
}

function isWorkspaceChannel(channel: DatabaseWireChannel): channel is WorkspaceChannel {
  return 'presenceState' in channel && typeof channel.presenceState === 'function' &&
    'send' in channel && typeof channel.send === 'function' && 'state' in channel &&
    'socket' in channel && !!channel.socket && typeof channel.socket === 'object' &&
    'isConnected' in channel.socket && typeof channel.socket.isConnected === 'function';
}

function hostPresence(state: unknown): 'present' | 'replaced' | 'absent' {
  if (!state || typeof state !== 'object') return 'absent';
  let present = false;
  for (const entries of Object.values(state)) {
    if (!Array.isArray(entries)) continue;
    for (const entry of entries) {
      if (!entry || typeof entry !== 'object' || entry.role !== 'host') continue;
      if (entry.reason === 'replaced') return 'replaced';
      present = true;
    }
  }
  return present ? 'present' : 'absent';
}

type Send = {
  request: WorkspaceRequest;
  messages?: WorkspaceDataMessage[];
  index: number;
  finish(error?: WorkspaceError): void;
};

const disconnected = () => new WorkspaceError('unavailable', 'The workspace stream disconnected.', true);

export class WorkspaceRealtimeStream {
  readonly #channel: WorkspaceChannel;
  readonly #decoder = new WorkspaceFrameDecoder();
  readonly #window = new WorkspaceSendWindow();
  readonly #queue: Send[] = [];
  #active = true;
  #joined = false;
  #tracked = false;
  #ready = false;
  #seenHost = false;
  #sending = false;
  #cancelAck: (() => void) | undefined;

  constructor(channel: DatabaseWireChannel, private readonly clock: SessionClock,
    private readonly handlers: Pick<WorkspaceTransportHandlers, 'frame'> & { hostPresent(): void; ready(): void; lost(state?: 'denied' | 'replaced'): void }) {
    if (!isWorkspaceChannel(channel)) throw new WorkspaceError('unsupported', 'This database channel cannot stream workspace views.', false);
    this.#channel = channel;
  }

  subscribe(): void {
    this.#channel.on('broadcast', { event: WORKSPACE_REALTIME_EVENTS.host }, envelope => this.#receive(envelope));
    this.#channel.on('presence', { event: 'sync' }, () => this.#presence());
    this.#channel.subscribe((status, error) => {
      if (!this.#active) return;
      if (status === 'SUBSCRIBED') {
        if (this.#joined) { this.handlers.lost(); return; }
        this.#joined = true;
        void this.#track();
      } else if (status === 'CLOSED' || status === 'CHANNEL_ERROR' || status === 'TIMED_OUT') {
        // The database can refuse a rejoin to a topic whose command is more than 15 minutes old.
        const denied = !this.#joined && status === 'CHANNEL_ERROR' && /\b(?:unauthorized|forbidden|permissions?)\b/i.test(error?.message ?? '');
        this.handlers.lost(denied ? 'denied' : undefined);
      }
    });
  }

  close(): void {
    this.#active = false;
    this.#cancelAck?.();
    for (const entry of this.#queue.splice(0)) entry.finish(disconnected());
  }

  send(request: WorkspaceRequest, signal: AbortSignal): Promise<void> {
    if (!this.#active || !this.#ready || signal.aborted) return Promise.reject(disconnected());
    return new Promise((resolve, reject) => {
      const cancel = () => {
        // If a frame began sending or is waiting for window space, retiring the topic also clears the peer's window.
        if (entry.messages) this.handlers.lost();
        else {
          const index = this.#queue.indexOf(entry);
          if (index >= 0) this.#queue.splice(index, 1);
          entry.finish(disconnected());
        }
      };
      const entry: Send = { request, index: 0, finish: error => {
        signal.removeEventListener('abort', cancel);
        if (error) reject(error);
        else resolve();
      } };
      this.#queue.push(entry);
      signal.addEventListener('abort', cancel, { once: true });
      void this.#flush();
    });
  }

  async #track(): Promise<void> {
    try {
      const result = await this.#channel.track({ role: 'viewer' });
      if (!this.#active) return;
      if (result !== 'ok') { this.handlers.lost(); return; }
      this.#tracked = true;
      this.#presence();
    } catch { if (this.#active) this.handlers.lost(); }
  }

  #presence(): void {
    if (!this.#active) return;
    const presence = hostPresence(this.#channel.presenceState());
    if (presence === 'replaced') { this.handlers.lost('replaced'); return; }
    if (presence === 'present') {
      if (!this.#seenHost) {
        this.#seenHost = true;
        this.handlers.hostPresent();
      }
      if (this.#active && this.#tracked && !this.#ready) {
        this.#ready = true;
        this.handlers.ready();
      }
    } else if (this.#ready) this.handlers.lost();
  }

  #receive(value: unknown): void {
    if (!this.#active || !this.#joined || !value || typeof value !== 'object' || !('payload' in value)) return;
    const before = this.#decoder.lostMessages;
    let decoded;
    try { decoded = this.#decoder.push(value.payload, this.clock.now()); }
    catch { this.handlers.lost(); return; }
    if (decoded.type === 'ack') {
      if (this.#window.acknowledge(decoded)) void this.#flush();
      return;
    }
    if (decoded.acknowledgementDue) this.#acknowledge();
    else this.#cancelAck ??= this.clock.setTimeout(() => this.#acknowledge(), WORKSPACE_LIMITS.acknowledgementIdleMs);
    if (this.#decoder.lostMessages > before) { this.handlers.lost(); return; }
    if (decoded.frame && decoded.frame.type !== 'request') this.handlers.frame(decoded.frame);
  }

  #acknowledge(): void {
    this.#cancelAck?.();
    this.#cancelAck = undefined;
    const ack = this.#decoder.takeAcknowledgement(this.clock.now());
    if (ack) void this.#broadcast(ack).catch(() => { if (this.#active) this.handlers.lost(); });
  }

  async #broadcast(payload: WorkspaceMessage): Promise<void> {
    // Supabase's send would fall back to HTTP if the socket could no longer send.
    if (this.#channel.state !== 'joined' || !this.#channel.socket.isConnected() ||
      await this.#channel.send({ type: 'broadcast', event: WORKSPACE_REALTIME_EVENTS.client, payload }) !== 'ok') throw disconnected();
  }

  async #flush(): Promise<void> {
    if (this.#sending) return;
    this.#sending = true;
    try {
      while (this.#active && this.#queue.length) {
        const entry = this.#queue[0]!;
        try { entry.messages ??= encodeWorkspaceFrame(entry.request, this.#window.nextSequence); }
        catch {
          this.#queue.shift();
          entry.finish(new WorkspaceError('invalid_request', 'Invalid workspace request frame.', false));
          continue;
        }
        while (this.#active && entry.index < entry.messages.length) {
          const message = entry.messages[entry.index]!;
          if (!this.#window.trySend(message)) return;
          await this.#broadcast(message);
          entry.index++;
        }
        if (!this.#active) return;
        this.#queue.shift();
        entry.finish();
      }
    } catch { if (this.#active) this.handlers.lost(); }
    finally { this.#sending = false; }
  }
}

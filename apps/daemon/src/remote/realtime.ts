import {
  LIMITS, PUBLICATION_LIMITS, TextStreamEventSchema, codePointLength, parseRealtimeNotification, parseSchema,
  type RealtimeNotification, type TextStreamEvent,
} from '@felan-ai/session-protocol';
import { retryDelay, schedule, systemClock, type RemoteClock, type RetryOptions, type TimerHandle } from './backoff.js';
import type { WorkspaceRealtimeHost, WorkspaceRealtimeOpen, WorkspaceStreamTransport } from './workspace-realtime.js';
import { commandError } from '../daemon/commands.js';

const STREAM_INTERVAL_MS = 250;
const SESSION_TEXT_BYTES_PER_SECOND = 64 * 1024;

/** @internal */
export interface BroadcastChannel {
  on(type: 'broadcast', filter: { event: string }, listener: (message: { payload?: unknown }) => void): BroadcastChannel;
  on(type: 'presence', filter: { event: 'sync' }, listener: () => void): BroadcastChannel;
  presenceState(): Record<string, { presence_ref: string; role?: string }[]>;
  track?(payload: { role: 'host'; reason?: 'replaced' }): PromiseLike<unknown>;
  readonly state?: string;
  readonly socket?: { isConnected(): boolean };
  subscribe(listener: (status: string) => void): BroadcastChannel;
  send(message: { type: 'broadcast'; event: string; payload: unknown }): PromiseLike<unknown>;
  unsubscribe(): PromiseLike<unknown>;
}
export interface RealtimeClientPort {
  channel(topic: string, options: { config: {
    private: boolean; broadcast?: { self: boolean; ack: boolean }; presence?: { enabled: boolean };
  } }): BroadcastChannel;
  removeChannel?(channel: BroadcastChannel): PromiseLike<unknown>;
  realtime: { setAuth(token: string): PromiseLike<void>; disconnect?(): void };
}
export interface RemoteRealtimeOptions extends RetryOptions {
  authorize: () => Promise<void>;
  workspaceStream?: WorkspaceStreamTransport;
  clock?: RemoteClock;
  idleMs?: number;
  streamIdleMs?: number;
  /** Bounds the text kept for viewers across all sessions. */
  maxBufferBytes?: number;
  maxStreams?: number;
}
export type CommandNotification = Extract<RealtimeNotification, { event: 'command' }>['payload'];
interface ChannelState {
  topic: string;
  channel?: BroadcastChannel | undefined;
  listeners: Map<(notification: CommandNotification) => void, (() => void) | undefined>;
  ready: boolean;
  joining: boolean;
  attempt: number;
  retry?: TimerHandle | undefined;
  idle?: TimerHandle | undefined;
  /** One presence reference for each viewer of a session channel. */
  viewers: Set<string>;
  nextTextAt: number;
  textWaitMs: number;
}
interface StreamState {
  key: string;
  event: TextStreamEvent;
  /** All text since the stream started, so that a viewer who joins later can get it. */
  text: string;
  bytes: number;
  nextOffset: number;
  sent: number;
  sentOffset: number;
  furthestSent: number;
  completed: boolean;
  dropped: boolean;
  flushing: boolean;
  nextSendAt: number;
  timer?: TimerHandle | undefined;
  idle?: TimerHandle | undefined;
}

function takeChunk(text: string, from: number, to: number): string {
  let bytes = 0;
  let end = from;
  while (end < to) {
    const point = text.codePointAt(end)!;
    bytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
    if (bytes > PUBLICATION_LIMITS.textChunkBytes) break;
    end += point < 0x10000 ? 1 : 2;
  }
  return text.slice(from, end);
}
function sessionTopic(session: string): string { return `session:${session}`; }

export class RemoteRealtime {
  #client: RealtimeClientPort;
  #options: RemoteRealtimeOptions;
  #clock: RemoteClock;
  #channels = new Map<string, ChannelState>();
  #streams = new Map<string, StreamState>();
  #bufferBytes = 0;
  #closed = false;
  #workspaces?: WorkspaceRealtimeHost;
  #workspaceLoading?: Promise<WorkspaceRealtimeHost>;

  constructor(client: RealtimeClientPort, options: RemoteRealtimeOptions) {
    this.#client = client;
    this.#options = options;
    this.#clock = options.clock ?? systemClock;
  }

  subscribeCommands(hostId: string, listener: (notification: CommandNotification) => void, onSubscribed?: () => void): () => void {
    if (this.#closed) return () => {};
    if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/iu.test(hostId)) throw new Error('Invalid host ID.');
    const state = this.#channel(`host:${hostId}`);
    state.listeners.set(listener, onSubscribed);
    if (state.idle) this.#clock.clearTimeout(state.idle);
    state.idle = undefined;
    return () => {
      state.listeners.delete(listener);
      if (!state.listeners.size) this.#retireAfterIdle(state);
    };
  }

  /** Keeps the text of an open message and sends it while someone watches the session. */
  sendText(value: TextStreamEvent): void {
    if (this.#closed) return;
    const event = parseSchema(TextStreamEventSchema, value);
    if (!event.text) return;
    const key = JSON.stringify([event.session, event.stream.id, event.stream.message, event.stream.kind]);
    let state = this.#streams.get(key);
    if (!state) {
      while (this.#streams.size >= Math.max(1, this.#options.maxStreams ?? 64)) {
        const now = this.#clock.now();
        const leastRecent = [...this.#streams.values()].find(stream => !stream.flushing && now >= stream.nextSendAt);
        if (!leastRecent) return;
        this.#dropStream(leastRecent);
      }
      state = { key, event: { ...event, stream: { ...event.stream }, text: '' }, text: '', bytes: 0, nextOffset: event.stream.offset,
        sent: 0, sentOffset: event.stream.offset, furthestSent: 0, completed: false, dropped: false, flushing: false, nextSendAt: -Infinity };
    }
    this.#streams.delete(key);
    this.#streams.set(key, state);
    if (state.idle) this.#clock.clearTimeout(state.idle);
    // A message can stay open for minutes without new text, for example while the model writes a tool call.
    state.idle = schedule(this.#clock, () => this.#dropStream(state!), this.#options.streamIdleMs ?? 600_000);
    if (state.dropped) return;
    if (event.stream.offset !== state.nextOffset) {
      // A display stream with missing text cannot safely resume at a fabricated offset.
      this.#discardStream(state);
      return;
    }
    const bytes = Buffer.byteLength(event.text);
    state.text += event.text;
    state.bytes += bytes;
    this.#bufferBytes += bytes;
    state.nextOffset += codePointLength(event.text);
    for (const buffered of this.#streams.values()) {
      if (this.#bufferBytes <= (this.#options.maxBufferBytes ?? LIMITS.activeStreamsBytes)) break;
      this.#discardStream(buffered);
    }
    if (state.dropped) return;
    this.#channel(sessionTopic(event.session));
    this.#queueFlush(state);
  }

  /** The stored message replaces its live text, so only a tail that fits one send still goes out. */
  completeText(session: string, message: string): void {
    const channel = this.#channels.get(sessionTopic(session));
    for (const stream of this.#streamsOf(session)) {
      if (stream.event.stream.message !== message) continue;
      const tail = stream.text.slice(stream.sent);
      if (!tail || !channel?.viewers.size || Buffer.byteLength(tail) > PUBLICATION_LIMITS.textChunkBytes) { this.#dropStream(stream); continue; }
      stream.completed = true;
      this.#queueFlush(stream);
    }
  }

  discardText(session: string): void {
    for (const stream of this.#streamsOf(session)) this.#dropStream(stream);
  }

  async openWorkspace(options: WorkspaceRealtimeOpen): Promise<() => void> {
    if (this.#closed) throw commandError('unavailable', 'Realtime is closed.');
    const host = this.#workspaces ?? await (this.#workspaceLoading ??= import('./workspace-realtime.js').then(({ WorkspaceRealtimeHost }) =>
      this.#workspaces = new WorkspaceRealtimeHost(this.#client, this.#clock, this.#options.authorize, this.#options.workspaceStream)));
    if (this.#closed) throw commandError('unavailable', 'Realtime is closed.');
    return host.open(options);
  }

  closeWorkspaceStreams(session?: string): Promise<void> {
    return this.#workspaces?.close(session) ?? this.#workspaceLoading?.then(host => host.close(session), () => {}) ?? Promise.resolve();
  }

  async close(): Promise<void> {
    this.#closed = true;
    for (const stream of this.#streams.values()) this.#dropStream(stream);
    const channels = [...this.#channels.values()];
    this.#channels.clear();
    await Promise.all([this.closeWorkspaceStreams(), ...channels.map(state => this.#remove(state))]);
  }

  #channel(topic: string): ChannelState {
    let state = this.#channels.get(topic);
    if (!state) {
      state = { topic, listeners: new Map(), ready: false, joining: false, attempt: 0, viewers: new Set(), nextTextAt: -Infinity, textWaitMs: 0 };
      this.#channels.set(topic, state);
      void this.#join(state);
    }
    if (topic.startsWith('session:')) this.#retireAfterIdle(state);
    return state;
  }

  async #join(state: ChannelState): Promise<void> {
    if (this.#closed || state.joining || this.#channels.get(state.topic) !== state) return;
    state.joining = true;
    try {
      await this.#options.authorize();
      if (this.#closed || this.#channels.get(state.topic) !== state) return;
      const channel = this.#client.channel(state.topic, { config: { private: true } });
      state.channel = channel;
      if (state.topic.startsWith('host:')) channel.on('broadcast', { event: 'command' }, message => {
        if (this.#closed || state.channel !== channel) return;
        let notification: RealtimeNotification;
        try { notification = parseRealtimeNotification({ event: 'command', payload: message.payload }); }
        catch { return; }
        if (notification.event !== 'command') return;
        for (const listener of state.listeners.keys()) {
          try { listener(notification.payload); } catch { /* a notification is only a wake-up hint */ }
        }
      });
      else channel.on('presence', { event: 'sync' }, () => {
        if (!this.#closed && state.channel === channel) this.#updateViewers(state, channel);
      });
      channel.subscribe(status => {
        if (this.#closed || state.channel !== channel) return;
        if (status === 'SUBSCRIBED') {
          state.ready = true;
          state.attempt = 0;
          for (const onSubscribed of state.listeners.values()) {
            try { onSubscribed?.(); } catch {}
          }
          for (const stream of this.#streams.values()) {
            if (state.topic === sessionTopic(stream.event.session)) this.#queueFlush(stream);
          }
        } else if (['CLOSED', 'CHANNEL_ERROR', 'TIMED_OUT'].includes(status)) {
          state.ready = false;
          this.#rejoin(state);
        }
      });
    } catch { this.#rejoin(state); }
    finally { state.joining = false; }
  }

  #rejoin(state: ChannelState): void {
    if (this.#closed || state.retry || this.#channels.get(state.topic) !== state) return;
    state.retry = schedule(this.#clock, () => {
      state.retry = undefined;
      void (async () => {
        await this.#removeChannel(state);
        await this.#join(state);
      })();
    }, retryDelay(state.attempt++, this.#options));
  }

  *#streamsOf(session: string): Generator<StreamState> {
    for (const stream of this.#streams.values()) if (stream.event.session === session) yield stream;
  }

  #updateViewers(state: ChannelState, channel: BroadcastChannel): void {
    const present = new Set(Object.values(channel.presenceState()).flat().map(viewer => viewer.presence_ref));
    const joined = [...present].some(viewer => !state.viewers.has(viewer));
    state.viewers = present;
    for (const stream of this.#streams.values()) {
      if (sessionTopic(stream.event.session) !== state.topic) continue;
      if (stream.completed) {
        if (!present.size) this.#dropStream(stream);
      } else if (joined) {
        stream.sent = 0;
        stream.sentOffset = stream.event.stream.offset;
      }
      this.#queueFlush(stream);
    }
  }

  #queueFlush(state: StreamState): void {
    if (state.timer || state.flushing || state.sent === state.text.length || state.dropped || this.#closed) return;
    const channel = this.#channels.get(sessionTopic(state.event.session));
    if (!channel?.ready || !channel.viewers.size) return;
    const now = this.#clock.now();
    // The clock can move backwards. Neither limit may then wait longer than its own interval.
    state.nextSendAt = Math.min(state.nextSendAt, now + STREAM_INTERVAL_MS);
    channel.nextTextAt = Math.min(channel.nextTextAt, now + channel.textWaitMs);
    const delay = Math.max(state.nextSendAt, channel.nextTextAt) - now;
    if (delay <= 0) { void this.#flush(state); return; }
    state.timer = schedule(this.#clock, () => {
      state.timer = undefined;
      this.#queueFlush(state);
    }, delay);
  }

  async #flush(state: StreamState): Promise<void> {
    const channel = this.#channel(sessionTopic(state.event.session));
    if (!channel.channel) return;
    state.flushing = true;
    // A repeat ends where the live text stood, so viewers who already have it can tell that it is a repeat.
    const text = takeChunk(state.text, state.sent, state.sent < state.furthestSent ? state.furthestSent : state.text.length);
    const event = { ...state.event, stream: { ...state.event.stream, offset: state.sentOffset }, text };
    state.sent += text.length;
    state.sentOffset += codePointLength(text);
    state.furthestSent = Math.max(state.furthestSent, state.sent);
    const now = this.#clock.now();
    state.nextSendAt = now + STREAM_INTERVAL_MS;
    channel.textWaitMs = Math.floor(Buffer.byteLength(text) * 1_000 / SESSION_TEXT_BYTES_PER_SECOND);
    channel.nextTextAt = now + channel.textWaitMs;
    try {
      await channel.channel.send({ type: 'broadcast', event: 'text', payload: parseSchema(TextStreamEventSchema, event) });
    } catch { /* live text is display-only; failed chunks are not replayed */ }
    finally {
      state.flushing = false;
      if (state.completed && state.sent === state.text.length) this.#dropStream(state);
      else this.#queueFlush(state);
    }
  }

  #discardStream(state: StreamState): void {
    if (state.timer) this.#clock.clearTimeout(state.timer);
    state.timer = undefined;
    state.dropped = true;
    state.text = '';
    state.sent = 0;
    this.#bufferBytes -= state.bytes;
    state.bytes = 0;
  }

  #dropStream(state: StreamState): void {
    this.#discardStream(state);
    if (state.idle) this.#clock.clearTimeout(state.idle);
    this.#streams.delete(state.key);
  }

  #retireAfterIdle(state: ChannelState): void {
    if (state.idle) this.#clock.clearTimeout(state.idle);
    state.idle = schedule(this.#clock, () => {
      state.idle = undefined;
      if (state.listeners.size || this.#closed) return;
      // Presence is visible only from inside the channel, so the host stays while a message is open.
      if ([...this.#streams.values()].some(stream => !stream.dropped && sessionTopic(stream.event.session) === state.topic)) {
        this.#retireAfterIdle(state);
        return;
      }
      this.#channels.delete(state.topic);
      void this.#remove(state);
    }, this.#options.idleMs ?? 60_000);
  }

  async #removeChannel(state: ChannelState): Promise<void> {
    const channel = state.channel;
    state.channel = undefined;
    state.ready = false;
    state.viewers = new Set();
    if (channel) {
      try { await (this.#client.removeChannel?.(channel) ?? channel.unsubscribe()); }
      catch { /* a closed transport must not prevent local cleanup */ }
    }
  }

  async #remove(state: ChannelState): Promise<void> {
    if (state.idle) this.#clock.clearTimeout(state.idle);
    if (state.retry) this.#clock.clearTimeout(state.retry);
    state.idle = undefined;
    state.retry = undefined;
    await this.#removeChannel(state);
  }
}

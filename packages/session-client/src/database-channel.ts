import { TextStreamEventSchema, parseRealtimeNotification, parseSchema } from '@felan-ai/session-protocol';
import { retryDelay, type SessionClock, type SessionRetryOptions } from './clock.js';
import type { StoredSubscription, StoredWireHandlers } from './stored-wire.js';

export interface DatabaseWireChannel {
  on(type: 'broadcast', filter: { event: string }, callback: (message: unknown) => void): unknown;
  subscribe(callback: (status: string, error?: Error) => void): unknown;
  track(payload: Record<string, never>): PromiseLike<unknown>;
  untrack(): PromiseLike<unknown>;
}

export interface DatabaseWireRealtime<Channel extends DatabaseWireChannel> {
  channel(topic: string, options: { config: {
    private: true; presence: { key: string; enabled: true }; broadcast?: { self: false; ack: false };
  } }): Channel;
  removeChannel(channel: Channel): PromiseLike<unknown>;
  realtime: { setAuth(token: string): PromiseLike<void> };
}

type Broadcast = 'events' | 'outcome' | 'text';
interface Listener { handlers: StoredWireHandlers; watching: boolean }
interface Join<Channel> {
  channel: Channel;
  ready: boolean;
  busy: boolean;
  tracked: boolean;
  trackFailures: number;
}
interface Topic<Channel> {
  session: string;
  name: string;
  listeners: Set<Listener>;
  join?: Join<Channel> | undefined;
  cancelRetry?: (() => void) | undefined;
  attempt: number;
}

function parseBroadcast(event: Broadcast, message: unknown, session: string): ((handlers: StoredWireHandlers) => void) | undefined {
  try {
    if (!message || typeof message !== 'object' || !('payload' in message)) return;
    const { payload } = message;
    if (payload && typeof payload === 'object' && 'session' in payload &&
      (typeof payload.session !== 'string' || payload.session.toLowerCase() !== session)) return;
    if (event === 'text') {
      const text = parseSchema(TextStreamEventSchema, payload);
      return handlers => handlers.text(text);
    }
    const notification = parseRealtimeNotification({ event, payload });
    if (notification.event === 'events') {
      if (notification.payload.rows?.some(row => row.session.toLowerCase() !== session)) return;
      return handlers => handlers.events(notification.payload);
    }
    if (notification.event === 'outcome') return handlers => handlers.outcome(notification.payload);
  } catch { return; }
}

export class DatabaseChannels<Channel extends DatabaseWireChannel> {
  #topics = new Map<string, Topic<Channel>>();
  #retiring = new Map<string, Promise<void>>();

  constructor(
    private readonly client: DatabaseWireRealtime<Channel>,
    private readonly authorize: () => Promise<void>,
    private readonly clock: SessionClock,
    private readonly retry: SessionRetryOptions,
  ) {}

  subscribe(sessionId: string, handlers: StoredWireHandlers): StoredSubscription {
    const session = sessionId.toLowerCase();
    let topic = this.#topics.get(session);
    if (!topic) {
      topic = { session, name: `session:${session}`, listeners: new Set(), attempt: 0 };
      this.#topics.set(session, topic);
      void this.#join(topic);
    }
    const state = topic;
    const listener = { handlers, watching: false };
    state.listeners.add(listener);
    const join = state.join;
    if (join?.ready) queueMicrotask(() => {
      if (state.join === join && state.listeners.has(listener)) this.#notify(listener, h => h.status('joined'));
    });
    return {
      setWatching: watching => {
        if (!state.listeners.has(listener) || listener.watching === watching) return;
        listener.watching = watching;
        if (state.join) void this.#syncPresence(state, state.join);
      },
      close: () => {
        if (!state.listeners.delete(listener)) return;
        if (state.listeners.size) {
          if (state.join) void this.#syncPresence(state, state.join);
        } else {
          this.#topics.delete(session);
          state.cancelRetry?.();
          state.cancelRetry = undefined;
          this.#leave(state);
        }
      },
    };
  }

  async #join(topic: Topic<Channel>): Promise<void> {
    try {
      // Supabase reuses the topic's channel object until removal completes.
      await this.#retiring.get(topic.session);
      if (!topic.listeners.size) return;
      await this.authorize();
      if (!topic.listeners.size) return;
      const key = crypto.getRandomValues(new Uint32Array(4)).join('-');
      const channel = this.client.channel(topic.name, { config: { private: true, presence: { key, enabled: true } } });
      const join = { channel, ready: false, busy: false, tracked: false, trackFailures: 0 };
      topic.join = join;
      for (const event of ['events', 'outcome', 'text'] as const) {
        channel.on('broadcast', { event }, message => {
          if (topic.join !== join) return;
          const deliver = parseBroadcast(event, message, topic.session);
          if (deliver) this.#broadcast(topic, deliver);
        });
      }
      channel.subscribe((status, error) => {
        if (topic.join !== join) return;
        if (status === 'SUBSCRIBED' && !join.ready) {
          join.ready = true;
          topic.attempt = 0;
          this.#broadcast(topic, h => h.status('joined'));
          void this.#syncPresence(topic, join);
        } else if (status === 'CLOSED' || status === 'CHANNEL_ERROR' || status === 'TIMED_OUT') {
          this.#lost(topic, status === 'CHANNEL_ERROR' && error instanceof Error && /\bUnauthorized\b/.test(error.message));
        }
      });
    } catch { this.#lost(topic); }
  }

  #lost(topic: Topic<Channel>, denied = false): void {
    if (!topic.listeners.size || topic.cancelRetry) return;
    this.#leave(topic);
    topic.cancelRetry = this.clock.setTimeout(() => {
      topic.cancelRetry = undefined;
      void this.#join(topic);
    }, retryDelay(topic.attempt++, this.retry));
    this.#broadcast(topic, h => denied ? h.status('lost', { denied: true }) : h.status('lost'));
  }

  #leave(topic: Topic<Channel>): void {
    const join = topic.join;
    if (!join) return;
    topic.join = undefined;
    const retiring = Promise.resolve().then(() => this.client.removeChannel(join.channel))
      .then(() => {}, () => {}).finally(() => { this.#retiring.delete(topic.session); });
    this.#retiring.set(topic.session, retiring);
  }

  async #syncPresence(topic: Topic<Channel>, join: Join<Channel>): Promise<void> {
    if (topic.join !== join || !join.ready || join.busy) return;
    join.busy = true;
    try {
      while (topic.join === join) {
        const watching = [...topic.listeners].some(listener => listener.watching);
        if (!watching && join.tracked) {
          join.tracked = false;
          try { await join.channel.untrack(); } catch { /* a presence failure must not end the join */ }
        } else if (watching && !join.tracked && join.trackFailures < 2) {
          let result;
          try { result = await join.channel.track({}); } catch { /* retry below */ }
          if (result === 'ok') join.tracked = true;
          else if (++join.trackFailures === 2 || ![...topic.listeners].some(listener => listener.watching)) {
            // A timed-out track may have reached the server. Untrack on the next stop.
            join.tracked = true;
          }
        } else break;
      }
    } finally { join.busy = false; }
  }

  #broadcast(topic: Topic<Channel>, deliver: (handlers: StoredWireHandlers) => void): void {
    for (const listener of [...topic.listeners]) {
      if (topic.listeners.has(listener)) this.#notify(listener, deliver);
    }
  }

  #notify(listener: Listener, deliver: (handlers: StoredWireHandlers) => void): void {
    try { deliver(listener.handlers); } catch { /* handlers do not own the channel */ }
  }
}

import { parseSchema, WorkspaceMessageSchema } from '@felan-ai/session-protocol';

type Side = 'host' | 'viewer';
type Broadcast = { type: 'broadcast'; event: string; payload: unknown };
type Presence = { presence_ref: string; role?: string };

class RealtimePeer {
  #broadcasts = new Map<string, (message: Broadcast) => void>();
  #sync?: () => void;
  #status?: (status: string) => void;
  #members: Set<RealtimePeer>;
  #presence: Presence | undefined;
  state = 'closed';
  readonly socket = { isConnected: () => this.state === 'joined' };

  constructor(readonly side: Side, readonly key: string, members: Set<RealtimePeer>,
    private readonly publish: (message: Broadcast, sender: RealtimePeer) => void) {
    this.#members = members;
  }

  on(type: 'broadcast', filter: { event: string }, listener: (message: Broadcast) => void): this;
  on(type: 'presence', filter: { event: 'sync' }, listener: () => void): this;
  on(type: 'broadcast' | 'presence', { event }: { event: string }, listener: ((message: Broadcast) => void) | (() => void)): this {
    if (type === 'broadcast') this.#broadcasts.set(event, listener);
    else this.#sync = listener as () => void;
    return this;
  }

  subscribe(listener: (status: string) => void): this {
    this.#status = listener;
    this.state = 'joining';
    queueMicrotask(() => {
      if (this.state !== 'joining') return;
      this.state = 'joined';
      this.#members.add(this);
      listener('SUBSCRIBED');
    });
    return this;
  }

  async track(payload: { role?: string }): Promise<string> {
    if (this.state !== 'joined') return 'error';
    this.#presence = { ...payload, presence_ref: this.key };
    this.sync();
    return 'ok';
  }

  async untrack(): Promise<string> {
    this.#presence = undefined;
    this.sync();
    return 'ok';
  }

  presenceState(): Record<string, Presence[]> {
    return Object.fromEntries([...this.#members].flatMap(peer => peer.#presence ? [[peer.key, [peer.#presence]]] : []));
  }

  async send(message: Broadcast): Promise<string> {
    if (this.state !== 'joined') return 'error';
    this.publish(message, this);
    return 'ok';
  }

  async unsubscribe(): Promise<string> {
    this.state = 'closed';
    this.#members.delete(this);
    return this.untrack();
  }

  disconnect(): void {
    void this.unsubscribe();
    this.#status?.('CHANNEL_ERROR');
  }

  receive(message: Broadcast): void {
    if (this.state === 'joined') this.#broadcasts.get(message.event)?.(message);
  }

  private sync(): void {
    for (const peer of this.#members) queueMicrotask(() => {
      if (peer.state === 'joined') peer.#sync?.();
    });
  }
}

interface Transmission { topic: string; side: Side; type: 'ack' | 'frame' | 'part'; sequence: number }

export class WorkspaceRealtimeHub {
  #members = new Map<string, Set<RealtimePeer>>();
  #nextKey = 0;
  readonly messages: Transmission[] = [];

  client(side: Side) {
    return {
      channel: (topic: string) => {
        const members = this.#members.get(topic) ?? new Set<RealtimePeer>();
        this.#members.set(topic, members);
        return new RealtimePeer(side, `${++this.#nextKey}`, members, (message, sender) => this.publish(topic, message, sender));
      },
      removeChannel: (peer: RealtimePeer) => peer.unsubscribe(),
      realtime: { setAuth: async () => {} },
    };
  }

  notifyCommand(host: string, id: string): void {
    this.publish(`host:${host}`, { type: 'broadcast', event: 'command', payload: { id, op: 'workspace.open' } });
  }

  roles(topic: string): (string | undefined)[] {
    const peer = this.#members.get(topic)?.values().next().value;
    return peer ? Object.values(peer.presenceState()).flat().map(entry => entry.role).sort() : [];
  }

  disconnectHost(topic: string): void {
    const host = [...this.#members.get(topic) ?? []].find(peer => peer.side === 'host');
    if (!host) throw new Error(`No host on ${topic}.`);
    host.disconnect();
  }

  private publish(topic: string, message: Broadcast, sender?: RealtimePeer): void {
    if (sender && topic.startsWith('workspace:')) {
      const { type, sequence } = parseSchema(WorkspaceMessageSchema, message.payload);
      this.messages.push({ topic, side: sender.side, type, sequence });
    }
    for (const peer of this.#members.get(topic) ?? []) if (peer !== sender) {
      const copy = structuredClone(message);
      queueMicrotask(() => peer.receive(copy));
    }
  }
}

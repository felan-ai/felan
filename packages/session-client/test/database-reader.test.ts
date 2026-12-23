import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  CLIENT_API_PATHS, CLIENT_DATABASE_FUNCTIONS, CLIENT_ROW_LIMITS, ROW_SCHEMA_VERSION, SNAPSHOT_RULES_VERSION, snapshotPart,
  type ClientCommandOutcomes, type ClientStoredRow, type PublishedEvent,
} from '@felan-ai/session-protocol';
import { DatabaseWire, StoredSessionReader, type DatabaseWireChannel } from '../src/index.js';

const session = '00000000-0000-4000-8000-000000000001';
const hostId = '00000000-0000-4000-8000-000000000002';

/** Felan's side of the contract in memory: the log, the snapshot that SNAPSHOT_RULES keep, the channel and the command route. */
class MemoryFelan {
  readonly rows: ClientStoredRow[] = [];
  readonly calls: string[] = [];
  readonly parts = new Map<string, ClientStoredRow>();
  readonly commands: ClientCommandOutcomes['commands'] = [];
  watching = false;
  private readonly listeners = new Map<string, (message: unknown) => void>();
  private status: ((status: string) => void) | undefined;

  add(change: PublishedEvent['change'], notify: 'rows' | 'hint' | 'silent' = 'rows'): void {
    const row = { schemaVersion: ROW_SCHEMA_VERSION, session, seq: this.rows.length + 1, rev: 1, occurredAt: 1, change } as ClientStoredRow;
    this.rows.push(row);
    const part = snapshotPart(change);
    if (part) {
      const key = `${part.part}:${part.key ?? ''}`;
      for (const ended of part.endsParts ?? []) for (const held of [...this.parts.keys()]) if (held.startsWith(`${ended}:`)) this.parts.delete(held);
      if (part.ended) this.parts.delete(key); else this.parts.set(key, row);
    }
    if (notify !== 'silent') this.send('events', { seq: row.seq, ...(notify === 'rows' ? { rows: [row] } : {}) });
  }
  send(event: string, payload: unknown): void { this.listeners.get(event)?.({ event, payload }); }
  drop(): void { this.status?.('CHANNEL_ERROR'); }

  readonly database = {
    rpc: async (name: string, args: Record<string, unknown>) => {
      this.calls.push(name);
      const head = {
        session: { session, title: 'Fix login', directory: 'felan', shared: true, state: 'open', runState: 'idle', lastSeq: this.rows.length, updatedAt: 1 },
        host: { id: hostId, teamId: hostId, name: 'Laptop', kind: 'workstation', status: 'online', capabilities: { operations: ['prompt'], interactionKinds: [] } },
      };
      const limit = args.p_limit as number;
      if (name === CLIENT_DATABASE_FUNCTIONS.open) {
        const rows = this.rows.slice(-limit);
        return { error: null, data: { ...head, page: { rows, more: rows.length < this.rows.length },
          snapshot: { seq: this.rows.length, rulesVersion: SNAPSHOT_RULES_VERSION, rows: [...this.parts.values()].sort((a, b) => a.seq - b.seq) } } };
      }
      if (name === CLIENT_DATABASE_FUNCTIONS.rowsAfter) {
        const rest = this.rows.slice(args.p_after as number);
        return { error: null, data: { ...head, rows: rest.slice(0, limit), more: rest.length > limit } };
      }
      if (name === CLIENT_DATABASE_FUNCTIONS.rowsBefore) {
        const older = this.rows.slice(0, (args.p_before as number) - 1);
        return { error: null, data: { rows: older.slice(-limit), more: older.length > limit, archived: false } };
      }
      return { error: null, data: { commands: this.commands } };
    },
    channel: (): DatabaseWireChannel => ({
      on: (_type, { event }, callback) => { this.listeners.set(event, callback); },
      subscribe: callback => { this.status = callback; queueMicrotask(() => callback('SUBSCRIBED')); },
      track: async () => { this.watching = true; return 'ok'; },
      untrack: async () => { this.watching = false; return 'ok'; },
    }),
    removeChannel: async () => { this.listeners.clear(); this.status = undefined; },
    realtime: { setAuth: async () => {} },
  };
  readonly fetch = vi.fn<typeof globalThis.fetch>(async (_url, init) => {
    const { id, command } = JSON.parse(String(init?.body)) as { id: string; command: { op: 'prompt' } };
    this.commands.push({ id, session, op: command.op, state: 'completed',
      outcome: { v: 1, re: id, outcome: 'accepted', result: { runId: 'run-2' } } } as ClientCommandOutcomes['commands'][number]);
    return Response.json({ id, state: 'pending', expiresAt: 60_000 }, { status: 202 });
  });
}

const message = (id: string): PublishedEvent['change'] => ({ type: 'message.completed',
  message: { id, entryId: `entry-${id}`, role: 'assistant', timestamp: 1, content: [{ type: 'text', text: id }] } });
const running = { type: 'run.updated', run: { state: 'running', id: 'run-1' } } as const;
const tool = { type: 'tool.updated', tool: { id: 'tool-1', name: 'bash', message: 'm-1', state: 'running', output: '', truncated: false } } as const;

function connect(felan: MemoryFelan) {
  const expiresAt = 10_000_000;
  const wire = new DatabaseWire({ database: felan.database, api: { origin: 'https://app.example.test', fetch: felan.fetch },
    tokens: { databaseToken: async () => ({ token: 'database', refreshAt: expiresAt, expiresAt }), accessToken: async () => 'access' } });
  return new StoredSessionReader(wire, session);
}

beforeEach(() => vi.useFakeTimers({ now: 1_000 }));
afterEach(() => vi.useRealTimers());

describe('stored reader on the database adapter', () => {
  it('opens a long session at its current state with one request, then pages back to the start', async () => {
    const felan = new MemoryFelan();
    felan.add({ type: 'model.updated', model: { provider: 'anthropic', id: 'claude' }, thinking: 'high' });
    felan.add(running);
    felan.add(tool);
    for (let i = 1; i <= 1_000; i++) felan.add(message(`m-${i}`));
    const reader = connect(felan);
    let beforeLive: string[] | undefined;
    reader.subscribe(state => { if (state.status === 'live') beforeLive ??= [...felan.calls]; });
    await reader.start();
    expect(beforeLive).toEqual([CLIENT_DATABASE_FUNCTIONS.open]);
    // The channel joined during the open, so one read covers rows that arrived in between.
    expect(felan.calls).toEqual([CLIENT_DATABASE_FUNCTIONS.open, CLIENT_DATABASE_FUNCTIONS.rowsAfter]);
    expect(reader.state).toMatchObject({ status: 'live', partial: false, cursor: 1_003, operations: ['prompt'],
      snapshot: { model: { id: 'claude' }, thinking: 'high', run: { id: 'run-1' }, tools: [{ id: 'tool-1', state: 'running' }] } });
    const ids = reader.state.snapshot!.history.entries.map(item => item.id);
    expect(ids).toHaveLength(CLIENT_ROW_LIMITS.open);
    let cursor = reader.state.snapshot!.history.cursor;
    while (cursor) {
      const page = await reader.history({ cursor });
      ids.unshift(...page.entries.map(item => item.id));
      cursor = page.cursor;
    }
    expect(ids).toEqual(Array.from({ length: 1_000 }, (_, i) => `m-${i + 1}`));
    reader.close();
  });

  it('follows rows, reads after a hint and after a lost channel, and reopens after a long gap', async () => {
    const felan = new MemoryFelan();
    felan.add(running);
    const reader = connect(felan);
    await reader.start();
    felan.calls.length = 0;
    felan.add(message('m-1'));
    expect(reader.state.cursor).toBe(2);
    expect(felan.calls).toEqual([]);
    felan.add(message('m-2'), 'hint');
    await vi.advanceTimersByTimeAsync(0);
    expect(reader.state.cursor).toBe(3);
    felan.drop();
    felan.add(tool, 'silent');
    felan.add({ type: 'run.updated', run: { state: 'interrupted', id: 'run-1' } }, 'silent');
    await vi.advanceTimersByTimeAsync(1_000);
    expect(reader.state).toMatchObject({ cursor: 5, snapshot: { run: { state: 'interrupted' }, tools: [{ state: 'interrupted' }] } });
    felan.drop();
    for (let i = 0; i <= CLIENT_ROW_LIMITS.after; i++) felan.add(message(`late-${i}`), 'silent');
    felan.calls.length = 0;
    await vi.advanceTimersByTimeAsync(1_000);
    expect(felan.calls).toEqual([CLIENT_DATABASE_FUNCTIONS.rowsAfter, CLIENT_DATABASE_FUNCTIONS.open]);
    expect(reader.state.cursor).toBe(felan.rows.length);
    reader.close();
  });

  it('announces the viewer, shows replayed text and resolves a command from its outcome', async () => {
    const felan = new MemoryFelan();
    felan.add(running);
    const reader = connect(felan);
    reader.setWatching(true);
    await reader.start();
    await vi.advanceTimersByTimeAsync(0);
    expect(felan.watching).toBe(true);
    const text = (offset: number, value: string) => felan.send('text', { v: 1, session, text: value,
      stream: { message: 'm-1', id: 's-1', kind: 'assistant', offset } });
    text(6, 'world');
    expect(reader.state.snapshot?.activeStreams).toEqual([]);
    text(0, 'hello ');
    text(6, 'world');
    expect(reader.state.snapshot?.activeStreams).toMatchObject([{ text: 'hello world' }]);
    felan.add(message('m-1'));
    expect(reader.state.snapshot).toMatchObject({ activeStreams: [], history: { entries: [{ id: 'm-1' }] } });

    const reply = reader.send({ op: 'prompt', session, params: { text: 'Continue' } });
    await vi.advanceTimersByTimeAsync(0);
    const { id } = reader.state.pending[0]!;
    expect(felan.fetch).toHaveBeenCalledExactlyOnceWith(`https://app.example.test${CLIENT_API_PATHS.commands}`, expect.anything());
    felan.send('outcome', { id, state: 'completed' });
    await expect(reply).resolves.toMatchObject({ re: id, outcome: 'accepted', result: { runId: 'run-2' } });
    expect(reader.state.pending).toEqual([]);
    reader.close();
    await vi.advanceTimersByTimeAsync(0);
    expect(vi.getTimerCount()).toBe(0);
  });
});

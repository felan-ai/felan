import { readdirSync, readFileSync } from 'node:fs';
import { describe, expect, it, vi } from 'vitest';
import {
  CLIENT_ROW_LIMITS, LIMITS, ROW_SCHEMA_VERSION, SNAPSHOT_RULES_VERSION, requestTimestamp,
  type ClientCommandAccepted, type ClientCommandOutcomes, type ClientCommandRequest, type ClientOpenSession, type ClientRowsAfter,
  type ClientRowsBefore, type ClientSessionArchive, type ClientStoredHost, type ClientStoredRow, type ClientStoredSession,
  type KnownSessionChange, type RemoteCommand, type Response, type SessionSnapshot, type TextStreamEvent,
} from '@felan-ai/session-protocol';
import type { SessionClock } from '../src/clock.js';
import { StoredSessionReader, type StoredReaderOptions } from '../src/stored-reader.js';
import { StoredWireError, type StoredWire, type StoredWireHandlers } from '../src/stored-wire.js';

const session = '00000000-0000-4000-8000-000000000001';
const child = '00000000-0000-4000-8000-000000000002';
const now = 1_798_000_000_000;
const id = '0199e6a4-8c1a-7c3e-9b1d-000000000001';
const host: ClientStoredHost = { id: child, teamId: child, name: 'host', kind: 'workstation', status: 'online',
  capabilities: { operations: ['sessions.create', 'prompt', 'cancel'], interactionKinds: [] } };
const row = (seq: number, change: ClientStoredRow['change'] = { type: 'run.updated', run: { state: 'idle' } }): ClientStoredRow =>
  ({ schemaVersion: ROW_SCHEMA_VERSION, session, seq, rev: 1, occurredAt: seq, change });
const run = (seq: number, state: SessionSnapshot['run']['state'], id = `run-${seq}`) => row(seq, { type: 'run.updated', run: { state, id } });
const message = (seq: number, id = `m-${seq}`, text = id) => row(seq, { type: 'message.completed', message: { id, entryId: `entry-${id}`,
  role: 'assistant', timestamp: seq, content: [{ type: 'text', text }] } });
const tool = (seq: number, id = 'tool', state = 'running') => row(seq, { type: 'tool.updated', tool: { id, state,
  name: 'count', message: 'answer', output: '', truncated: false } });
const meta = (seq: number, title: string, state = 'open') => row(seq, { type: 'metadata.updated', title, state, residency: 'warm' });
const delta = (text: string, offset = 0, message = 'answer', kind: TextStreamEvent['stream']['kind'] = 'assistant'): TextStreamEvent =>
  ({ v: 1, session, stream: { id: `${message}:${kind}`, message, kind, offset }, text });
const stored = (lastSeq = 0): ClientStoredSession => ({ session, lastSeq, title: 'stored title', state: 'open', runState: 'idle',
  directory: 'relative/project', updatedAt: lastSeq, shared: true });
const opened = (page: ClientStoredRow[] = [], snapshot: ClientStoredRow[] = [], lastSeq = page.at(-1)?.seq ?? 0): ClientOpenSession =>
  ({ session: stored(lastSeq), host, snapshot: { seq: lastSeq, rows: snapshot, rulesVersion: SNAPSHOT_RULES_VERSION },
    page: { rows: page, more: (page[0]?.seq ?? 1) > 1 } });
const after = (rows: ClientStoredRow[] = [], lastSeq = rows.at(-1)?.seq ?? 0, more = false): ClientRowsAfter =>
  ({ session: stored(lastSeq), host, rows, more });

class FakeWire implements StoredWire {
  handlers!: StoredWireHandlers;
  open = vi.fn(async (_session: string, _options: { limit: number; signal?: AbortSignal }): Promise<ClientOpenSession> => opened());
  rowsAfter = vi.fn(async (_session: string, position: number, _options: { limit: number; signal?: AbortSignal }): Promise<ClientRowsAfter> => after([], position));
  rowsBefore = vi.fn(async (_session: string, _position: number, _options: { limit: number; signal?: AbortSignal }): Promise<ClientRowsBefore> =>
    ({ rows: [], more: false, archived: false }));
  archive = vi.fn(async (_session: string, _position: number, _options: { limit: number; signal?: AbortSignal }): Promise<ClientSessionArchive> =>
    ({ rows: [], more: false }));
  send = vi.fn(async ({ id }: ClientCommandRequest, _options?: { signal?: AbortSignal }): Promise<ClientCommandAccepted> =>
    ({ id, state: 'pending', expiresAt: now + 60_000 }));
  outcomes = vi.fn(async (_ids: readonly string[], _options?: { signal?: AbortSignal }): Promise<ClientCommandOutcomes> => ({ commands: [] }));
  close = vi.fn();
  setWatching = vi.fn((_watching: boolean) => {});
  subscribe = vi.fn((_session: string, handlers: StoredWireHandlers) => {
    this.handlers = handlers;
    return { close: this.close, setWatching: this.setWatching };
  });
  events(seq: number, ...rows: ClientStoredRow[]): void { this.handlers.events({ seq, ...(rows.length ? { rows } : {}) }); }
  join(): void { this.handlers.status('joined'); }
  text(event: TextStreamEvent): void { this.handlers.text(event); }
}

class FakeClock implements SessionClock {
  private time = now;
  private next = 0;
  private readonly timers = new Map<number, { at: number; callback: () => void }>();
  now(): number { return this.time; }
  get count(): number { return this.timers.size; }
  setTimeout(callback: () => void, delay: number): () => void {
    const timer = ++this.next;
    this.timers.set(timer, { callback, at: this.time + delay });
    return () => { this.timers.delete(timer); };
  }
  async advance(ms: number): Promise<void> {
    const end = this.time + ms;
    for (;;) {
      const next = [...this.timers].sort((a, b) => a[1].at - b[1].at)[0];
      if (!next || next[1].at > end) break;
      this.time = next[1].at;
      this.timers.delete(next[0]);
      next[1].callback();
      await flush();
    }
    this.time = end;
    await flush();
  }
}

async function flush(): Promise<void> { for (let pending = 0; pending < 30; pending++) await Promise.resolve(); }
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}
function fixture(reply = opened(), options: StoredReaderOptions = {}) {
  const wire = new FakeWire();
  const clock = new FakeClock();
  wire.open.mockResolvedValue(reply);
  const reader = new StoredSessionReader(wire, session, { clock, ...options });
  return { wire, clock, reader, async start() { const start = reader.start(); wire.join(); await start; } };
}

const withSignal = (limit: number) => ({ limit, signal: expect.any(AbortSignal) });

describe('StoredSessionReader open and follow', () => {
  it('subscribes before it opens, applies overlapping snapshot and page rows once, then applies arrivals after the open position', async () => {
    const reply = deferred<ClientOpenSession>();
    const { wire, reader } = fixture();
    wire.open.mockReturnValue(reply.promise);
    const observe = vi.fn();
    const unsubscribe = reader.subscribe(observe);
    const initial = reader.state;
    const work = reader.start();
    expect(reader.start()).toBe(work);
    expect(wire.subscribe).toHaveBeenCalledOnce();
    await flush();
    expect(wire.open).toHaveBeenCalledExactlyOnceWith(session, withSignal(CLIENT_ROW_LIMITS.open));
    wire.events(4, run(4, 'interrupted', 'stale'));
    wire.events(6, run(6, 'waiting'));
    wire.text(delta('during open'));
    const model = row(2, { type: 'model.updated', model: { provider: 'p', id: 'm' }, thinking: 'low' });
    reply.resolve(opened([model, meta(3, 'row title'), run(4, 'running'), message(5)], [row(1), model, run(4, 'running')]));
    await work;
    expect(initial).toMatchObject({ status: 'opening', cursor: 0 });
    expect(reader.state).toMatchObject({ cursor: 6, status: 'live', partial: false, unavailable: ['cwd', 'catalog', 'policy', 'branch'],
      snapshot: { revision: 6, title: 'stored title', residency: 'warm', model: { id: 'm' }, thinking: 'low', run: { state: 'waiting' },
        activeStreams: [{ text: 'during open' }], history: { revision: 6, entries: [{ id: 'm-5' }] } } });
    expect(wire.rowsAfter).not.toHaveBeenCalled();
    unsubscribe();
    const count = observe.mock.calls.length;
    reader.close();
    expect(observe).toHaveBeenCalledTimes(count);
  });

  it('opens without waiting for the channel and reads once after each join', async () => {
    const { wire, clock, reader } = fixture(opened([row(1)]));
    await reader.start();
    expect(reader.state.status).toBe('live');
    expect(clock.count).toBe(0);
    expect(wire.rowsAfter).not.toHaveBeenCalled();
    wire.rowsAfter.mockResolvedValueOnce(after([message(2)]));
    wire.join();
    await flush();
    expect(reader.state).toMatchObject({ cursor: 2, snapshot: { history: { entries: [{ id: 'm-2' }] } } });
    wire.handlers.status('lost');
    wire.join();
    await flush();
    expect(wire.subscribe).toHaveBeenCalledOnce();
    expect(wire.open).toHaveBeenCalledOnce();
    expect(wire.rowsAfter.mock.calls.map(([, position]) => position)).toEqual([1, 2]);
    reader.close();
  });

  it('opens from the snapshot alone when every row is in the archive', async () => {
    const { wire, reader, start } = fixture(opened([], [run(10, 'running')], 10));
    await start();
    expect(reader.state).toMatchObject({ cursor: 10, partial: false, snapshot: { revision: 10, run: { id: 'run-10' }, history: { cursor: 'stored:11' } } });
    expect(wire.rowsAfter).not.toHaveBeenCalled();
    reader.close();
  });

  it('ignores a snapshot that ends before the page starts and marks the state partial', async () => {
    const reply = opened([message(8), message(9)], [tool(3)]);
    const { reader, wire, start } = fixture({ ...reply, snapshot: { ...reply.snapshot!, seq: 6 } });
    await start();
    expect(reader.state).toMatchObject({ partial: true, cursor: 9, snapshot: { tools: [] } });
    wire.open.mockResolvedValueOnce({ ...reply, snapshot: { ...reply.snapshot!, seq: 7 } });
    wire.events(9 + CLIENT_ROW_LIMITS.after + 1);
    await flush();
    expect(reader.state).toMatchObject({ partial: false, snapshot: { tools: [{ id: 'tool', state: 'running' }] } });
    reader.close();
  });

  it.each(['missing', 'future', 'current'])('prefers the full snapshot when it is %s and stays partial without a usable full snapshot', async kind => {
    const { snapshot, ...base } = opened([message(9)], [tool(3, 'from full')]);
    const reply = { ...base, partialSnapshot: { ...snapshot!, rows: [tool(4, 'from partial')] }, ...(kind === 'missing' ? {} : {
      snapshot: { ...snapshot!, rulesVersion: kind === 'future' ? SNAPSHOT_RULES_VERSION + 1 : SNAPSHOT_RULES_VERSION },
    }) };
    const { reader, start } = fixture(reply, { timeline: true });
    await start();
    expect(reader.state.partial).toBe(kind !== 'current');
    expect(reader.state.snapshot?.tools.map(item => item.id)).toEqual(kind === 'missing' ? ['from partial'] : kind === 'current' ? ['from full'] : []);
    expect(reader.state.timeline?.rows.map(row => row.seq)).toEqual(kind === 'missing' ? [4, 9] : kind === 'current' ? [3, 9] : [9]);
    reader.close();
  });

  it('ignores a partial snapshot from before the open page', async () => {
    const { snapshot, ...base } = opened([message(9)], [tool(3)]);
    const { reader, start } = fixture({ ...base, partialSnapshot: { ...snapshot!, seq: 7 } }, { timeline: true });
    await start();
    expect(reader.state).toMatchObject({ partial: true, snapshot: { tools: [] }, timeline: { rows: [{ seq: 9 }] } });
    reader.close();
  });

  it('bounds what it holds during an open and reads the events that it dropped', async () => {
    const reply = deferred<ClientOpenSession>();
    const { wire, reader } = fixture();
    wire.open.mockReturnValue(reply.promise);
    const work = reader.start();
    wire.join();
    await flush();
    wire.events(2, message(2));
    for (let i = 0; i < 1_024; i++) wire.text(delta('x', i, 'late'));
    wire.rowsAfter.mockResolvedValueOnce(after([message(2)]));
    reply.resolve(opened([row(1)]));
    await work;
    expect(wire.rowsAfter).toHaveBeenCalledExactlyOnceWith(session, 1, withSignal(CLIENT_ROW_LIMITS.after));
    expect(reader.state).toMatchObject({ cursor: 2, status: 'live', snapshot: { activeStreams: [], history: { entries: [{ id: 'm-2' }] } } });
    reader.close();
  });

  it.each(['missing', 'future'])('opens a %s snapshot as partial and takes placeholder fields and live child/process data from the session row', async kind => {
    const obsoleteChild = { type: 'child.updated', child: { session: child, parent: session, root: session, state: 'closed',
      title: 'obsolete', run: { state: 'idle' } } };
    const base = opened([row(2, obsoleteChild)], [run(1, 'interrupted')]);
    const reply = { ...base, session: { ...base.session, parent: child, runState: 'waiting' as const,
      processes: [{ id: 'p', command: 'count', kind: 'pty' as const, state: 'running' as const, startedAt: 1 }],
      children: [{ session: child, title: 'fresh', state: 'open' as const, runState: 'running' as const, updatedAt: 5 }] } };
    if (kind === 'missing') delete reply.snapshot;
    else reply.snapshot!.rulesVersion = SNAPSHOT_RULES_VERSION + 1;
    const { reader, wire, start } = fixture(reply);
    await start();
    expect(reader.state).toMatchObject({ partial: true, unavailable: ['cwd', 'catalog', 'policy', 'branch', 'model'], snapshot: {
      cwd: '/', root: session, parent: child, branch: 'stored', model: { id: 'unavailable' }, run: { state: 'waiting' },
      policy: { effective: 'host-default' }, catalog: { tools: [], commands: [], models: [] },
      children: [{ session: child, parent: session, root: session, title: 'fresh', state: 'open', run: { state: 'running' } }],
      processes: [{ id: 'p', session, root: session, controllable: false, outputOffset: 0 }],
    } });
    wire.rowsAfter.mockResolvedValueOnce({ ...after([], 2), session: { ...stored(2), title: 'updated', runState: 'cancelling' } });
    wire.events(2);
    await flush();
    expect(reader.state.snapshot).toMatchObject({ title: 'updated', run: { state: 'cancelling' }, children: [], processes: [] });
    reader.close();
  });

  it('applies overlap, ignores duplicate and older rows, then reads a gap and coalesces multiple notifications during that read', async () => {
    const { wire, reader, start } = fixture(opened([row(1), row(2)]));
    await start();
    const unchanged = reader.state;
    wire.events(2, run(2, 'waiting'));
    wire.events(1);
    expect(reader.state).toBe(unchanged);
    wire.events(4, row(2), message(3), run(4, 'waiting'));
    expect(reader.state.cursor).toBe(4);
    expect(unchanged.cursor).toBe(2);
    expect(unchanged.snapshot?.history.entries).toEqual([]);
    expect(wire.rowsAfter).not.toHaveBeenCalled();
    const held = deferred<ClientRowsAfter>();
    wire.rowsAfter.mockReturnValueOnce(held.promise).mockResolvedValueOnce(after([row(7), row(8)]));
    wire.events(6, row(6));
    await flush();
    expect(wire.rowsAfter).toHaveBeenCalledExactlyOnceWith(session, 4, withSignal(CLIENT_ROW_LIMITS.after));
    wire.events(7, row(7));
    wire.events(8);
    expect(wire.rowsAfter).toHaveBeenCalledOnce();
    held.resolve(after([row(5), row(6)]));
    await flush();
    expect(wire.rowsAfter.mock.calls.map(([, position]) => position)).toEqual([4, 6]);
    expect(reader.state.cursor).toBe(8);
    reader.close();
  });

  it.each(['hint', 'refresh'])('reopens more than one page behind after a %s and keeps the previous snapshot until replacement', async source => {
    const { wire, reader, start } = fixture(opened([message(1)]));
    await start();
    const held = deferred<ClientOpenSession>();
    wire.open.mockReturnValueOnce(held.promise);
    const next = CLIENT_ROW_LIMITS.after + 2;
    const previous = reader.state.snapshot;
    if (source === 'hint') wire.events(next);
    else {
      wire.rowsAfter.mockResolvedValueOnce(after([row(2)], next, true));
      void reader.retry();
    }
    await flush();
    expect(wire.open).toHaveBeenCalledTimes(2);
    expect(reader.state.snapshot).toBe(previous);
    expect(wire.rowsAfter).toHaveBeenCalledTimes(source === 'hint' ? 0 : 1);
    held.resolve(opened([message(next)]));
    await flush();
    expect(reader.state).toMatchObject({ cursor: next, snapshot: { history: { entries: [{ id: `m-${next}` }] } } });
    reader.close();
  });

  it('opens again when the rows after its position have been archived', async () => {
    const { wire, clock, reader, start } = fixture(opened([message(10)]));
    await start();
    wire.rowsAfter.mockResolvedValueOnce(after([], 40, true));
    wire.open.mockResolvedValueOnce(opened([message(40)]));
    wire.join();
    await flush();
    expect(wire.open).toHaveBeenCalledTimes(2);
    expect(reader.state).toMatchObject({ status: 'live', cursor: 40, snapshot: { history: { entries: [{ id: 'm-40' }] } } });
    expect(clock.count).toBe(0);
    reader.close();
  });

  it('keeps what it shows and tries again when a replacement open returns an older state', async () => {
    const { wire, clock, reader, start } = fixture(opened([message(10)]));
    await start();
    const next = 10 + CLIENT_ROW_LIMITS.after + 1;
    wire.open.mockResolvedValueOnce(opened([message(9)])).mockResolvedValueOnce(opened([message(next)]));
    wire.events(next);
    await flush();
    expect(reader.state).toMatchObject({ status: 'recovering', cursor: 10, snapshot: { history: { entries: [{ id: 'm-10' }] } } });
    await clock.advance(250);
    expect(reader.state).toMatchObject({ status: 'live', cursor: next });
    reader.close();
  });

  it('recognizes rows it cannot read without stopping or reusing their sequence numbers', async () => {
    const newer = { ...row(1, { type: 'future' }), schemaVersion: ROW_SCHEMA_VERSION + 1 };
    const { reader, wire, start } = fixture(opened([newer]));
    await start();
    expect(reader.state).toMatchObject({ cursor: 1, unreadable: { newer: true, invalid: false } });
    wire.events(2, row(2, { type: 'message.completed' }));
    expect(reader.state).toMatchObject({ cursor: 2, unreadable: { newer: true, invalid: true }, snapshot: { revision: 2 } });
    wire.events(3, message(3));
    expect(reader.state).toMatchObject({ cursor: 3, snapshot: { history: { entries: [{ id: 'm-3' }] } } });
    reader.close();
  });

  it('uses the run rules to interrupt only running tools', async () => {
    const { reader, wire, start } = fixture(opened([run(1, 'running'), tool(2), tool(3, 'done', 'completed')]));
    await start();
    wire.events(5, run(4, 'waiting'), run(5, 'cancelling'));
    expect(reader.state.snapshot?.tools.map(item => item.state)).toEqual(['running', 'completed']);
    wire.events(6, run(6, 'interrupted'));
    expect(reader.state.snapshot?.tools.map(item => item.state)).toEqual(['interrupted', 'completed']);
    reader.close();
  });
});

const recordings = new URL('../../session-protocol/recorded/', import.meta.url);
const recorded = readdirSync(recordings).filter(file => file.endsWith('.json')).map(file =>
  JSON.parse(readFileSync(new URL(file, recordings), 'utf8')) as { name: string; rows: ClientStoredRow[];
    snapshot: { seq: number; rulesVersion: number; rows: number[] } });

it.each(recorded)('loads the same current parts as a complete $name replay', async record => {
  const { rows, snapshot } = record;
  const metadata = rows.filter(row => row.change.type === 'metadata.updated').at(-1)?.change as
    Extract<KnownSessionChange, { type: 'metadata.updated' }> | undefined;
  const full = opened(rows);
  const reply = { ...full, session: { ...full.session, ...(metadata ? { title: metadata.title, state: metadata.state } : {}) },
    page: { rows: rows.slice(-2), more: rows.length > 2 }, snapshot: { ...snapshot, rows: rows.filter(row => snapshot.rows.includes(row.seq)) } };
  const entire = fixture();
  const compact = fixture(reply);
  await entire.start();
  entire.wire.events(snapshot.seq, ...rows);
  await compact.start();
  const parts = ({ run, queue, model, thinking, title, state, interactions, tools }: SessionSnapshot) =>
    ({ run, queue, model, thinking, title, state, interactions, tools: tools.filter(tool => tool.state === 'running') });
  expect(compact.reader.state.unreadable).toEqual({ newer: false, invalid: false });
  expect(parts(compact.reader.state.snapshot!)).toEqual(parts(entire.reader.state.snapshot!));
  entire.reader.close();
  compact.reader.close();
});

describe('StoredSessionReader text', () => {
  it('discards gaps, resumes when the host replays at offset zero, and ignores completed text', async () => {
    const { reader, wire, start } = fixture();
    await start();
    const empty = reader.state;
    wire.text(delta('late', 4));
    expect(reader.state).toBe(empty);
    wire.text(delta('start'));
    wire.text(delta('missing prefix', 7));
    expect(reader.state.snapshot?.activeStreams).toEqual([]);
    wire.text(delta('later', 8));
    expect(reader.state.snapshot?.completionOnlyStreams).toEqual([]);
    wire.text(delta('replay'));
    wire.text(delta('😀', 6));
    expect(reader.state.snapshot?.activeStreams).toMatchObject([{ text: 'replay😀', offset: 7 }]);
    wire.text(delta('replayed again'));
    expect(reader.state.snapshot?.activeStreams).toMatchObject([{ text: 'replayed again', offset: 14 }]);
    wire.events(1, message(1, 'answer'));
    wire.text(delta('late', 0));
    expect(reader.state.snapshot?.activeStreams).toEqual([]);
    reader.close();
  });

  it('drops another message on mismatch and puts an oversized stream into completion-only mode', async () => {
    const { reader, wire, start } = fixture();
    await start();
    wire.text(delta('old', 0, 'old'));
    wire.text(delta('new', 0));
    expect(reader.state.snapshot?.activeStreams).toMatchObject([{ text: 'new', message: 'answer' }]);
    const chunk = 'x'.repeat(32_768);
    for (let offset = 0; offset < LIMITS.activeStreamBytes; offset += chunk.length) {
      wire.text(delta(chunk, offset, 'answer', 'thinking'));
    }
    wire.text(delta('x', LIMITS.activeStreamBytes, 'answer', 'thinking'));
    expect(reader.state.snapshot?.activeStreams).toMatchObject([{ text: 'new' }]);
    expect(reader.state.snapshot?.completionOnlyStreams).toMatchObject([{ id: 'answer:thinking', message: 'answer', reason: 'limit' }]);
    wire.text(delta('replay', 0, 'answer', 'thinking'));
    expect(reader.state.snapshot?.activeStreams).toMatchObject([{ text: 'new' }]);
    reader.close();
  });

  it('marks a new stream completion-only when all stream slots are in use', async () => {
    const { reader, wire, start } = fixture();
    await start();
    for (let n = 0; n <= LIMITS.activeStreams; n++) {
      const event = delta('chunk');
      wire.text({ ...event, stream: { ...event.stream, id: `stream-${n}` } });
    }
    const snapshot = reader.state.snapshot!;
    expect(snapshot.activeStreams).toHaveLength(LIMITS.activeStreams - 1);
    expect(snapshot.completionOnlyStreams).toMatchObject([{ id: `stream-${LIMITS.activeStreams}`, reason: 'limit' }]);
    reader.close();
  });

  it.each([true, false])('keeps in-progress text across open replacement unless the page completed it (%s)', async finished => {
    const { reader, wire, start } = fixture(opened([row(1)]));
    await start();
    wire.text(delta('first'));
    const next = CLIENT_ROW_LIMITS.after + 2;
    const held = deferred<ClientOpenSession>();
    wire.open.mockReturnValueOnce(held.promise);
    wire.events(next);
    await flush();
    wire.text(delta(' part', 5));
    held.resolve(opened([finished ? message(next, 'answer') : row(next)]));
    await flush();
    expect(reader.state.snapshot?.activeStreams).toEqual(finished ? [] : [expect.objectContaining({ text: 'first part' })]);
    reader.close();
  });
});

describe('StoredSessionReader history', () => {
  it('skips pages without messages, crosses to the archive, and never applies old state or duplicates the current history', async () => {
    const { reader, wire, start } = fixture(opened([run(14, 'running'), message(15, 'current')]));
    await start();
    expect(reader.state.snapshot?.history.cursor).toBe('stored:14');
    wire.rowsBefore.mockResolvedValueOnce({ rows: [run(12, 'idle'), message(13, 'current', 'old copy')], more: true, archived: true })
      .mockResolvedValueOnce({ rows: [], more: false, archived: true });
    wire.archive.mockResolvedValueOnce({ rows: [message(8, 'first'), message(9, 'second'), message(10, 'first', 'updated')], more: true });
    const before = reader.state;
    const page = await reader.history({ cursor: before.snapshot!.history.cursor!, limit: 3 });
    expect(wire.rowsBefore.mock.calls.map(([, position]) => position)).toEqual([14, 12]);
    expect(wire.archive).toHaveBeenCalledExactlyOnceWith(session, 12, withSignal(3));
    expect(page).toMatchObject({ revision: 15, branch: 'stored', cursor: 'stored:8:archive', entries: [
      { id: 'first', content: [{ text: 'updated' }] }, { id: 'second' },
    ] });
    expect(reader.state).toBe(before);
    expect(reader.state.snapshot?.run).toMatchObject({ state: 'running', id: 'run-14' });
    reader.close();
  });

  it('reports unreadable rows of an older page without changing the current state', async () => {
    const { reader, wire, start } = fixture(opened([message(10)]));
    await start();
    const { snapshot } = reader.state;
    wire.rowsBefore.mockResolvedValueOnce({ rows: [{ ...row(8), schemaVersion: ROW_SCHEMA_VERSION + 1 }, message(9)], more: false, archived: false });
    await reader.history({ cursor: snapshot!.history.cursor! });
    expect(reader.state).toMatchObject({ unreadable: { newer: true, invalid: false } });
    expect(reader.state.snapshot).toBe(snapshot);
    wire.events(11, message(11));
    expect(reader.state.unreadable.newer).toBe(true);
    reader.close();
  });

  it('provides an archive continuation when the last database page still has messages', async () => {
    const reply = opened([message(9)]);
    reply.page.more = false;
    const { reader, wire, start } = fixture(reply);
    await start();
    wire.rowsBefore.mockResolvedValueOnce({ rows: [message(8)], more: false, archived: true });
    wire.archive.mockResolvedValueOnce({ rows: [message(7)], more: false });
    const first = await reader.history({ cursor: reader.state.snapshot!.history.cursor! });
    expect(first.entries.map(message => message.id)).toEqual(['m-8']);
    const last = await reader.history({ cursor: first.cursor! });
    expect(last.entries.map(message => message.id)).toEqual(['m-7']);
    expect(last.cursor).toBeUndefined();
    expect(wire.rowsBefore).toHaveBeenCalledOnce();
    expect(wire.archive).toHaveBeenCalledExactlyOnceWith(session, 8, withSignal(CLIENT_ROW_LIMITS.before));
    reader.close();
  });

  it('uses the earliest retained message position after trimming and replaces content without moving the message', async () => {
    const { reader, wire, start } = fixture(opened([message(1), message(2), message(3, 'm-2', 'new')]));
    await start();
    const last = LIMITS.pageEntries + 2;
    wire.events(last, ...Array.from({ length: last - 3 }, (_, i) => message(i + 4)));
    const history = reader.state.snapshot!.history;
    expect(history.entries).toHaveLength(LIMITS.pageEntries);
    expect(history.entries[0]).toMatchObject({ id: 'm-2', content: [{ text: 'new' }] });
    expect(history.cursor).toBe('stored:2');
    wire.rowsBefore.mockResolvedValueOnce({ rows: [message(1)], more: false, archived: false });
    expect((await reader.history({ cursor: history.cursor! })).entries.map(item => item.id)).toEqual(['m-1']);
    reader.close();
  });

  it('bounds empty row pages, returns a progressing continuation, and validates cursors and limits before reading', async () => {
    const { reader, wire, start } = fixture(opened([message(20)]));
    await start();
    for (const cursor of ['', 'stored:0', 'stored:01', 'stored:2.5', 'stored:9007199254740992', 'stored:25', 'stored:4\n']) {
      await expect(reader.history({ cursor })).rejects.toMatchObject({ code: 'invalid_request' });
    }
    await expect(reader.history({ cursor: 'stored:20', limit: 0 })).rejects.toMatchObject({ code: 'invalid_request' });
    expect(wire.rowsBefore).not.toHaveBeenCalled();
    wire.rowsBefore.mockImplementation(async (_session, before) => ({ rows: [row(before - 1)], more: before > 2, archived: false }));
    const page = await reader.history({ cursor: 'stored:20' });
    expect(page).toMatchObject({ entries: [], cursor: 'stored:12' });
    expect(wire.rowsBefore).toHaveBeenCalledTimes(8);
    expect(wire.rowsBefore).toHaveBeenLastCalledWith(session, 13, withSignal(CLIENT_ROW_LIMITS.before));
    reader.close();
  });
});

describe('StoredSessionReader timeline', () => {
  const seqs = (reader: StoredSessionReader) => reader.state.timeline?.rows.map(row => row.seq);

  it('adds no state or requests by default even if the caller offers local rows', async () => {
    const { reader, wire } = fixture(opened([message(8), message(9)], [tool(4)]));
    reader.offerRows([message(7)]);
    expect(reader.state).not.toHaveProperty('timeline');
    await reader.start();
    expect(reader.state).not.toHaveProperty('timeline');
    const current = reader.state;
    await reader.loadEarlier();
    expect(reader.state).toBe(current);
    wire.events(10, message(10));
    expect(reader.state).not.toHaveProperty('timeline');
    expect(reader.state.snapshot?.history.entries.map(item => item.id)).toEqual(['m-8', 'm-9', 'm-10']);
    expect(wire.open).toHaveBeenCalledExactlyOnceWith(session, withSignal(CLIENT_ROW_LIMITS.open));
    expect(wire.rowsAfter).not.toHaveBeenCalled();
    expect(wire.rowsBefore).not.toHaveBeenCalled();
    expect(wire.archive).not.toHaveBeenCalled();
    reader.close();
  });

  it('opens with ordered readable rows, prefers the page over the snapshot and adds live rows once', async () => {
    const { reader, wire } = fixture(opened([tool(8, 'page'), { ...row(9), schemaVersion: ROW_SCHEMA_VERSION + 1 }, message(10)],
      [tool(2), tool(8, 'snapshot'), tool(9, 'obsolete')]), { timeline: true });
    const states = vi.fn();
    reader.subscribe(states);
    expect(reader.state).not.toHaveProperty('timeline');
    await reader.start();
    expect(states.mock.calls[0]?.[0]).toMatchObject({ status: 'live', timeline: { earlier: true, from: 8, rows: [
      { seq: 2 }, { seq: 8, change: { tool: { id: 'page' } } }, { seq: 10, occurredAt: 10 },
    ] }, unreadable: { newer: true, invalid: false } });
    wire.events(12, message(10), tool(11), message(12));
    expect(seqs(reader)).toEqual([2, 8, 10, 11, 12]);
    expect(reader.state.timeline?.from).toBe(8);
    reader.close();
  });

  it.each([9, 10, 11])('keeps only timeline rows covered by adjacent or overlapping opens (new page at %s)', async first => {
    const { reader, wire, start } = fixture(opened([message(7), message(8), message(9)], [tool(1, 'old snapshot')]), { timeline: true });
    await start();
    wire.rowsBefore.mockResolvedValueOnce({ rows: [message(5), message(6)], more: true, archived: false });
    await reader.loadEarlier();
    wire.open.mockResolvedValueOnce(opened([message(first, 'new page'), message(first + 1)], [tool(2, 'new snapshot')]));
    wire.events(9 + CLIENT_ROW_LIMITS.after + 1);
    await flush();
    expect(seqs(reader)).toEqual(first === 11 ? [2, 11, 12] : first === 10 ? [2, 5, 6, 7, 8, 9, 10, 11] : [2, 5, 6, 7, 8, 9, 10]);
    expect(reader.state.timeline?.from).toBe(first === 11 ? 11 : 5);
    expect(reader.state.timeline?.rows.find(row => row.seq === first)?.change).toMatchObject({ message: { id: 'new page' } });
    reader.close();
  });

  it('uses only saved rows below the loaded range, waits for a gap and uses the rest before another request', async () => {
    const { reader, wire, start } = fixture(opened([message(8), message(9)]), { timeline: true });
    reader.offerRows([message(3), message(7), message(8, 'stale'), message(11, 'ahead'), { ...row(6), session: child }]);
    expect(reader.state).not.toHaveProperty('timeline');
    await start();
    expect(wire.open).toHaveBeenCalledExactlyOnceWith(session, withSignal(CLIENT_ROW_LIMITS.open));
    expect(seqs(reader)).toEqual([7, 8, 9]);
    expect(reader.state.timeline?.from).toBe(7);
    expect(reader.state).toMatchObject({ cursor: 9, snapshot: { history: { entries: [{ id: 'm-8' }, { id: 'm-9' }] } } });
    const { snapshot, cursor, status } = reader.state;
    const unchanged = reader.state;
    reader.offerRows([message(2)]);
    expect(reader.state).toBe(unchanged);
    wire.rowsBefore.mockResolvedValueOnce({ rows: [message(4), message(5), message(6)], more: true, archived: false });
    await reader.loadEarlier();
    expect(seqs(reader)).toEqual([2, 3, 4, 5, 6, 7, 8, 9]);
    expect(reader.state.timeline?.from).toBe(2);
    wire.rowsBefore.mockResolvedValueOnce({ rows: [message(1)], more: false, archived: false });
    await reader.loadEarlier();
    expect(wire.rowsBefore.mock.calls.map(([, before]) => before)).toEqual([7, 2]);
    expect(reader.state.timeline).toMatchObject({ earlier: false, from: 1 });
    expect(reader.state.snapshot).toBe(snapshot);
    expect(reader.state).toMatchObject({ cursor, status });
    reader.close();
  });

  it('shares an older read, crosses an empty database page, and replaces offered rows with database or archive rows', async () => {
    const { reader, wire, start } = fixture(opened([], [tool(3, 'snapshot')], 6), { timeline: true });
    await start();
    expect(reader.state.timeline).toMatchObject({ earlier: true, from: 7 });
    const held = deferred<ClientRowsBefore>();
    wire.rowsBefore.mockReturnValueOnce(held.promise);
    wire.archive.mockResolvedValueOnce({ rows: [{ ...row(3), change: { type: 'run.updated' } }, message(4), message(5), message(6)], more: false });
    const snapshot = reader.state.snapshot;
    const first = reader.loadEarlier();
    expect(reader.loadEarlier()).toBe(first);
    await flush();
    reader.offerRows([message(6, 'saved')]);
    expect(seqs(reader)).toEqual([3, 6]);
    held.resolve({ rows: [], more: false, archived: true });
    await first;
    expect(wire.rowsBefore).toHaveBeenCalledExactlyOnceWith(session, 7, withSignal(CLIENT_ROW_LIMITS.before));
    expect(wire.archive).toHaveBeenCalledExactlyOnceWith(session, 7, withSignal(CLIENT_ROW_LIMITS.before));
    expect(reader.state).toMatchObject({ cursor: 6, status: 'live', unreadable: { newer: false, invalid: true }, timeline: { earlier: false, from: 3 } });
    expect(seqs(reader)).toEqual([4, 5, 6]);
    expect(reader.state.timeline?.rows.at(-1)?.change).toMatchObject({ message: { id: 'm-6' } });
    expect(reader.state.snapshot).toBe(snapshot);
    await reader.loadEarlier();
    expect(wire.archive).toHaveBeenCalledTimes(1);
    reader.close();
  });

  it('keeps the archive continuation after a nonempty last database page', async () => {
    const { reader, wire, start } = fixture(opened([message(3)]), { timeline: true });
    await start();
    wire.rowsBefore.mockResolvedValueOnce({ rows: [message(2)], more: false, archived: true });
    wire.archive.mockResolvedValueOnce({ rows: [message(1)], more: false });
    await reader.loadEarlier();
    expect(wire.archive).not.toHaveBeenCalled();
    expect(reader.state.timeline?.earlier).toBe(true);
    await reader.loadEarlier();
    expect(wire.archive).toHaveBeenCalledExactlyOnceWith(session, 2, withSignal(CLIENT_ROW_LIMITS.before));
    expect(seqs(reader)).toEqual([1, 2, 3]);
    expect(reader.state.timeline?.earlier).toBe(false);
    reader.close();
  });

  it('rejects a failed older read without touching the live state and lets callers try again', async () => {
    const { reader, wire, start } = fixture(opened([message(3)]), { timeline: true });
    await start();
    const current = reader.state;
    wire.rowsBefore.mockRejectedValueOnce(new Error('wire failed'));
    const work = reader.loadEarlier();
    expect(reader.loadEarlier()).toBe(work);
    await expect(work).rejects.toMatchObject({ name: 'StoredWireError', code: 'unavailable' });
    expect(reader.state).toBe(current);
    wire.rowsBefore.mockResolvedValueOnce({ rows: [message(2)], more: false, archived: false });
    await reader.loadEarlier();
    expect(seqs(reader)).toEqual([2, 3]);
    reader.close();
  });

  it.each([9, 12])('keeps an older read only when the reopen leaves its boundary unchanged (new page at %s)', async first => {
    const { reader, wire, start } = fixture(opened([message(8), message(9), message(10)]), { timeline: true });
    await start();
    const held = deferred<ClientRowsBefore>();
    wire.rowsBefore.mockReturnValueOnce(held.promise);
    const loading = reader.loadEarlier();
    await flush();
    wire.open.mockResolvedValueOnce(opened([message(first), message(first + 1)]));
    wire.events(10 + CLIENT_ROW_LIMITS.after + 1);
    await flush();
    held.resolve({ rows: [message(7)], more: false, archived: false });
    await loading;
    expect(seqs(reader)).toEqual(first === 9 ? [7, 8, 9, 10] : [12, 13]);
    reader.close();
  });
});

const command: RemoteCommand = { op: 'prompt', session, params: { text: 'Count' } };
const accepted = (re: string): Response => ({ v: 1, re, outcome: 'accepted', result: {} });
const outcome = (id: string, state: ClientCommandOutcomes['commands'][number]['state'], result?: Response): ClientCommandOutcomes =>
  ({ commands: [{ id, session, op: 'prompt', state, ...(result ? { outcome: result } : {}) }] });

describe('StoredSessionReader commands and operations', () => {
  it('settles a followed command whose outcome already exists without waiting for a poll or a notification', async () => {
    const { reader, wire, clock, start } = fixture();
    await start();
    wire.outcomes.mockResolvedValueOnce(outcome(id, 'completed', accepted(id)));
    await expect(reader.follow(id, command)).resolves.toEqual(accepted(id));
    expect(wire.outcomes).toHaveBeenCalledExactlyOnceWith([id], { signal: expect.any(AbortSignal) });
    expect(reader.state.pending).toEqual([]);
    expect(wire.send).not.toHaveBeenCalled();
    expect(clock.count).toBe(0);
    reader.close();
  });

  it('follows accepted commands without resending and checks outcomes at once, by polling and by notification', async () => {
    const { reader, wire, clock, start } = fixture({ ...opened(), host: { ...host, status: 'offline' } });
    await start();
    const work = reader.follow(id, command);
    expect(reader.state.pending).toEqual([{ id, command, state: 'pending' }]);
    expect(wire.outcomes).toHaveBeenCalledExactlyOnceWith([id], { signal: expect.any(AbortSignal) });
    await expect(reader.follow(id, command)).resolves.toMatchObject({ error: { code: 'request_conflict' } });
    wire.outcomes.mockResolvedValueOnce(outcome(id, 'claimed'));
    await clock.advance(9_999);
    expect(wire.outcomes).toHaveBeenCalledOnce();
    await clock.advance(1);
    expect(reader.state.pending).toMatchObject([{ id, state: 'claimed' }]);
    wire.outcomes.mockResolvedValueOnce(outcome(id, 'completed', accepted(id)));
    wire.handlers.outcome({ id, state: 'completed' });
    await expect(work).resolves.toEqual(accepted(id));
    expect(reader.state.pending).toEqual([]);
    expect(wire.send).not.toHaveBeenCalled();
    expect(clock.count).toBe(0);
    reader.close();
  });

  it('reuses its injected ID after a lost reply and reads the outcome after notification', async () => {
    const { reader, wire, clock, start } = fixture(opened(), { createId: () => id });
    wire.send.mockRejectedValueOnce(new StoredWireError('unavailable'));
    await start();
    const work = reader.send(command);
    await flush();
    expect(reader.state.pending).toEqual([{ id, command, state: 'sending' }]);
    await clock.advance(250);
    expect(wire.send.mock.calls.map(([request]) => request)).toEqual([{ id, command }, { id, command }]);
    expect(reader.state.pending[0]?.state).toBe('pending');
    wire.outcomes.mockResolvedValueOnce(outcome(id, 'completed', accepted(id)));
    wire.handlers.outcome({ id, state: 'completed' });
    await expect(work).resolves.toEqual(accepted(id));
    expect(wire.outcomes).toHaveBeenCalledExactlyOnceWith([id], { signal: expect.any(AbortSignal) });
    expect(reader.state.pending).toEqual([]);
    expect(clock.count).toBe(0);
    reader.close();
  });

  it('sends a command under the ID that the caller supplies', async () => {
    const { reader, wire, start } = fixture();
    await start();
    void reader.send({ op: 'cancel', session, params: {} }, { id });
    await flush();
    expect(wire.send.mock.calls[0]?.[0]).toMatchObject({ id });
    reader.close();
  });

  it('generates browser-compatible UUIDv7 IDs and polls without timing out a claimed command', async () => {
    const { reader, wire, clock, start } = fixture();
    await start();
    const done = vi.fn();
    const work = reader.send(command).then(done);
    await flush();
    const id = wire.send.mock.calls[0]![0].id;
    expect(requestTimestamp(id)).toBe(clock.now());
    wire.outcomes.mockResolvedValue(outcome(id, 'claimed'));
    await clock.advance(9_999);
    expect(wire.outcomes).not.toHaveBeenCalled();
    await clock.advance(1);
    expect(reader.state.pending[0]?.state).toBe('claimed');
    await clock.advance(180_000);
    expect(done).not.toHaveBeenCalled();
    wire.outcomes.mockResolvedValue(outcome(id, 'completed', accepted(id)));
    await clock.advance(10_000);
    await work;
    expect(done).toHaveBeenCalledExactlyOnceWith(accepted(id));
    expect(clock.count).toBe(0);
    reader.close();
  });

  it('returns indeterminate after three unavailable sends and maps other errors and expiry to protocol rejections', async () => {
    const { reader, wire, clock, start } = fixture(opened(), { createId: () => id });
    await start();
    wire.send.mockRejectedValue(new StoredWireError('unavailable'));
    const lost = reader.send(command);
    await flush();
    await clock.advance(750);
    await expect(lost).resolves.toMatchObject({ re: id, outcome: 'indeterminate', error: { code: 'indeterminate' } });
    expect(wire.send).toHaveBeenCalledTimes(3);
    wire.send.mockRejectedValueOnce(new StoredWireError('conflict'));
    await expect(reader.send(command)).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'request_conflict' } });
    wire.send.mockResolvedValueOnce({ id, state: 'pending', expiresAt: clock.now() });
    const expired = reader.send(command);
    wire.outcomes.mockResolvedValueOnce(outcome(id, 'expired'));
    wire.handlers.outcome({ id, state: 'expired' });
    await expect(expired).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'expired' } });
    expect(reader.state.pending).toEqual([]);
    reader.close();
  });

  it('sends advertised session moves but does not send host-scoped worktree commands', async () => {
    const { wire, reader, start } = fixture({ ...opened(), host: { ...host, capabilities: { ...host.capabilities,
      workspaceOperations: ['session.move', 'session.move.cancel', 'host.worktrees.list'] } } });
    await start();
    expect(reader.state.operations).toEqual(['prompt', 'cancel', 'session.move', 'session.move.cancel']);
    await expect(reader.send({ op: 'host.worktrees.list', params: { project: 'p', path: '.' } })).resolves
      .toMatchObject({ error: { code: 'unsupported_operation' } });
    const command = { op: 'session.move', session, params: { project: 'p', path: 'subdir' } } as const;
    const outcome = { v: 1, re: id, outcome: 'accepted', result: { state: 'moved' } } as const;
    wire.outcomes.mockResolvedValue({ commands: [{ id, session, op: command.op, state: 'completed', outcome }] });
    const pending = reader.send(command, { id });
    await flush();
    wire.handlers.outcome({ id, state: 'completed' });
    await expect(pending).resolves.toEqual(outcome);
    expect(wire.send).toHaveBeenCalledWith({ id, command }, { signal: expect.any(AbortSignal) });
    reader.close();
  });

  it('derives allowed operations from the latest host and session rows and rejects commands outside them locally', async () => {
    const { reader, wire, start } = fixture();
    await start();
    expect(reader.state.operations).toEqual(['prompt', 'cancel']);
    await expect(reader.send({ op: 'sessions.create', params: { project: 'p' } })).resolves.toMatchObject({ error: { code: 'unsupported_operation' } });
    await expect(reader.send({ op: 'compact', session, params: {} })).resolves.toMatchObject({ error: { code: 'unsupported_operation' } });
    await expect(reader.send({ ...command, session: child })).resolves.toMatchObject({ error: { code: 'target_mismatch' } });
    for (const status of ['offline', 'revoked', 'needs_update'] as const) {
      wire.rowsAfter.mockResolvedValueOnce({ ...after(), host: { ...host, status } });
      await reader.retry();
      expect(reader.state).toMatchObject({ readOnly: status, operations: [] });
      await expect(reader.send(command)).resolves.toMatchObject({ error: { code: 'unsupported_operation' } });
    }
    wire.rowsAfter.mockResolvedValueOnce({ ...after(), session: { ...stored(), shared: false } });
    await reader.retry();
    expect(reader.state).toMatchObject({ readOnly: 'not_shared', operations: [] });
    wire.rowsAfter.mockResolvedValueOnce({ ...after(), session: { ...stored(), state: 'closed' } });
    await reader.retry();
    expect(reader.state).toMatchObject({ readOnly: 'closed', operations: [] });
    expect(wire.send).not.toHaveBeenCalled();
    reader.close();
  });
});

describe('StoredSessionReader recovery and close', () => {
  it('recovers transient errors with jittered exponential backoff and restarts a blocked reader only on retry', async () => {
    const { wire, reader, clock, start } = fixture(opened([row(1)]));
    const jitter = vi.spyOn(Math, 'random').mockReturnValue(0);
    try {
      wire.open.mockRejectedValueOnce(new StoredWireError('unavailable')).mockRejectedValueOnce(new StoredWireError('rate_limited'))
        .mockRejectedValueOnce(new StoredWireError('forbidden'));
      await start();
      expect(reader.state).toMatchObject({ status: 'recovering', error: 'unavailable' });
      await clock.advance(124);
      expect(wire.open).toHaveBeenCalledOnce();
      await clock.advance(1);
      expect(reader.state).toMatchObject({ status: 'recovering', error: 'rate_limited' });
      await clock.advance(249);
      expect(wire.open).toHaveBeenCalledTimes(2);
      await clock.advance(1);
      expect(reader.state).toMatchObject({ status: 'blocked', error: 'forbidden' });
      wire.join();
      await clock.advance(60_000);
      expect(wire.open).toHaveBeenCalledTimes(3);
      await reader.retry();
      expect(reader.state).toMatchObject({ status: 'live', cursor: 1 });
      expect(reader.state.error).toBeUndefined();
      expect(wire.subscribe).toHaveBeenCalledOnce();

      const snapshot = reader.state.snapshot;
      wire.rowsAfter.mockRejectedValueOnce(new StoredWireError('unavailable'));
      wire.events(2);
      await flush();
      expect(reader.state).toMatchObject({ status: 'recovering', error: 'unavailable' });
      expect(reader.state.snapshot).toBe(snapshot);
      wire.rowsAfter.mockResolvedValueOnce(after([row(2)]));
      await clock.advance(125);
      expect(wire.rowsAfter.mock.calls.map(([, position]) => position)).toEqual([1, 1]);
      expect(reader.state).toMatchObject({ status: 'live', cursor: 2 });
      reader.close();
    } finally { jitter.mockRestore(); }
  });

  it('refreshes only while watching, even with no events, and reads row and host changes', async () => {
    const { wire, clock, reader, start } = fixture(opened([row(1)]));
    reader.setWatching(true);
    await start();
    expect(wire.setWatching).toHaveBeenCalledExactlyOnceWith(true);
    await clock.advance(29_999);
    expect(wire.rowsAfter).not.toHaveBeenCalled();
    wire.rowsAfter.mockResolvedValueOnce({ ...after([], 1), session: { ...stored(1), title: 'quiet update' }, host: { ...host, status: 'offline' } });
    await clock.advance(1);
    expect(wire.rowsAfter).toHaveBeenCalledExactlyOnceWith(session, 1, withSignal(CLIENT_ROW_LIMITS.after));
    expect(reader.state).toMatchObject({ readOnly: 'offline', snapshot: { title: 'quiet update' } });
    reader.setWatching(false);
    await clock.advance(90_000);
    expect(wire.setWatching).toHaveBeenLastCalledWith(false);
    expect(wire.rowsAfter).toHaveBeenCalledOnce();
    expect(clock.count).toBe(0);
    reader.close();
  });

  it('aborts an open, ignores late replies and callbacks, and drops all timers', async () => {
    const { wire, clock, reader } = fixture();
    const reply = deferred<ClientOpenSession>();
    wire.open.mockReturnValueOnce(reply.promise);
    const work = reader.start();
    reader.setWatching(true);
    wire.join();
    await flush();
    expect(wire.open).toHaveBeenCalledOnce();
    reader.close();
    const closed = reader.state;
    expect(closed).toMatchObject({ status: 'closed', cursor: 0, readOnly: 'closed' });
    expect(wire.open.mock.calls[0]?.[1].signal?.aborted).toBe(true);
    expect(clock.count).toBe(0);
    expect(wire.close).toHaveBeenCalledOnce();
    wire.join();
    wire.events(1, row(1));
    wire.text(delta('late'));
    reply.resolve(opened([row(1)]));
    await work;
    await clock.advance(90_000);
    expect(reader.state).toBe(closed);
    expect(wire.rowsAfter).not.toHaveBeenCalled();
  });

  it('settles pending commands on close, cancels retries and polls, and ignores late outcomes', async () => {
    const { wire, clock, reader, start } = fixture(opened(), { createId: () => id });
    await start();
    wire.send.mockRejectedValueOnce(new StoredWireError('unavailable'));
    const work = reader.send(command);
    await flush();
    expect(clock.count).toBe(2);
    const held = deferred<ClientCommandOutcomes>();
    wire.outcomes.mockReturnValueOnce(held.promise);
    wire.handlers.outcome({ id, state: 'completed' });
    reader.close();
    await expect(work).resolves.toMatchObject({ re: id, outcome: 'indeterminate', error: { code: 'indeterminate' } });
    const closed = reader.state;
    expect(closed.pending).toEqual([]);
    expect(clock.count).toBe(0);
    held.resolve(outcome(id, 'completed', accepted(id)));
    await clock.advance(90_000);
    expect(reader.state).toBe(closed);
    expect(wire.send).toHaveBeenCalledOnce();
  });
});

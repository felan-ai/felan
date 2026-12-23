import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { StoredWire, StoredWireHandlers } from '@felan-ai/session-client';
import {
  CLIENT_ROW_LIMITS, LIMITS, ROW_SCHEMA_VERSION, type ClientOpenSession, type ClientRowsAfter, type ClientRowsBefore,
  type ClientStoredHost, type ClientStoredRow, type Message, type OperationParams, type ResponseFor, type SessionSnapshot,
} from '@felan-ai/session-protocol';
import { StoredSessions } from '../src/client/stored-sessions.js';
import { TuiSessionController } from '../src/tui/controller.js';
import { StoredHistory } from '../src/tui/stored-history.js';

const session = '00000000-0000-4000-8000-0000000000ab';
const otherSession = '00000000-0000-4000-8000-0000000000cd';
const host: ClientStoredHost = { id: otherSession, teamId: otherSession, name: 'Other device', kind: 'workstation', status: 'online',
  capabilities: { operations: [], interactionKinds: [] } };
const range = (first: number, last: number) => Array.from({ length: last - first + 1 }, (_, index) => first + index);
const message = (seq: number): Message => ({ id: `m-${seq}`, entryId: `e-${seq}`, role: 'assistant', timestamp: seq,
  content: [{ type: 'text', text: `row ${seq}` }] });
const row = (seq: number): ClientStoredRow => ({ schemaVersion: ROW_SCHEMA_VERSION, session, seq, rev: 1, occurredAt: seq,
  change: { type: 'message.completed', message: message(seq) } });
const ids = (history: StoredHistory) => history.entries.map(({ id }) => id);
const expected = (first: number, last: number) => range(first, last).map(seq => `m-${seq}`);

const fixtures: StoredSessions[] = [];
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  for (const sessions of fixtures.splice(0)) sessions.close();
  vi.useRealTimers();
});

function fixture(lastSeq: number) {
  const rows = range(1, lastSeq).map(row);
  const watchers = new Map<string, StoredWireHandlers>();
  const summary = (id: string) => ({ session: id, title: 'Stored title', lastSeq: rows.length, directory: 'project',
    updatedAt: rows.length, shared: true, runState: 'idle' as const, state: 'open' as const });
  const older = (before: number, limit: number = CLIENT_ROW_LIMITS.before): ClientRowsBefore => ({
    rows: rows.slice(Math.max(0, before - 1 - limit), before - 1), more: before - 1 > limit, archived: false,
  });
  const stop = vi.fn((id: string) => { watchers.delete(id); });
  const wire = {
    open: vi.fn(async (id: string, { limit }: Parameters<StoredWire['open']>[1]): Promise<ClientOpenSession> => ({
      session: summary(id), host, page: { rows: rows.slice(-limit), more: rows.length > limit },
    })),
    rowsBefore: vi.fn(async (_id: string, before: number, { limit }: Parameters<StoredWire['rowsBefore']>[2]) => older(before, limit)),
    rowsAfter: vi.fn(async (id: string, after: number, { limit }: Parameters<StoredWire['rowsAfter']>[2]): Promise<ClientRowsAfter> => ({
      session: summary(id), host, rows: rows.slice(after, after + limit), more: rows.length > after + limit,
    })),
    archive: vi.fn(async () => { throw new Error('Unexpected archive read.'); }),
    send: async () => { throw new Error('Unexpected command.'); },
    outcomes: async () => ({ commands: [] }),
    subscribe: vi.fn((id: string, handlers: StoredWireHandlers) => {
      watchers.set(id, handlers);
      handlers.status('joined');
      return { setWatching: () => {}, close: () => stop(id) };
    }),
  } satisfies StoredWire;
  const supply = vi.fn<() => StoredWire | Promise<StoredWire>>(() => wire);
  const sessions = new StoredSessions(supply);
  fixtures.push(sessions);
  const history = new StoredHistory();
  const head = () => sessions.readAttachment(session)?.state.snapshot?.history;
  sessions.subscribe(() => { const current = head(); if (current) history.merge(current); });
  const read = vi.fn((params: OperationParams<'session.history'>) => sessions.request('session.history', params, { session }));
  const attach = async () => {
    await expect(sessions.attach(session)).resolves.toMatchObject({ outcome: 'accepted' });
    await vi.advanceTimersByTimeAsync(0);
  };
  const append = (through: number) => {
    const added = range(rows.length + 1, through).map(row);
    rows.push(...added);
    watchers.get(session)!.events({ seq: through, ...(added.length === 1 ? { rows: added } : {}) });
  };
  return { sessions, history, wire, supply, stop, read, attach, append, older, head };
}

it('opens a long transcript with only the newest page and reads one older page per request', async () => {
  const { sessions, wire } = fixture(512);
  const local = {
    status: 'ready', subscribe: () => () => {}, readAttachment: () => undefined, close: () => {},
    attach: async (): Promise<ResponseFor<'attach'>> => ({ v: 1, re: 'attach', outcome: 'rejected',
      error: { code: 'not_found', message: 'Not on this device.', retryable: false } }),
  } as unknown as ConstructorParameters<typeof TuiSessionController>[0];
  const controller = new TuiSessionController(local, { sessions, reset: async () => sessions.detachAll(), close: async () => sessions.close() });
  const displayed = () => controller.history.map(({ id }) => id);
  try {
    await controller.attach(session);
    await controller.reconnect();
    expect(wire.open).toHaveBeenCalledExactlyOnceWith(session, { limit: CLIENT_ROW_LIMITS.open, signal: expect.any(AbortSignal) });
    expect(wire.rowsAfter).not.toHaveBeenCalled();
    expect(wire.rowsBefore).not.toHaveBeenCalled();
    expect(wire.archive).not.toHaveBeenCalled();
    expect(displayed()).toEqual(expected(463, 512));
    expect(controller.hasOlderHistory).toBe(true);

    await controller.loadHistory();
    expect(wire.rowsBefore).toHaveBeenCalledExactlyOnceWith(session, 463, { limit: CLIENT_ROW_LIMITS.before, signal: expect.any(AbortSignal) });
    expect(displayed()).toEqual(expected(263, 512));
    await controller.loadHistory();
    expect(wire.rowsBefore).toHaveBeenCalledTimes(2);
    expect(displayed()).toEqual(expected(63, 512));
    await controller.loadHistory();
    expect(wire.rowsBefore).toHaveBeenCalledTimes(3);
    expect(displayed()).toEqual(expected(1, 512));
    expect(controller.hasOlderHistory).toBe(false);
    await controller.loadHistory();
    expect(wire.rowsBefore.mock.calls.map(([, before]) => before)).toEqual([463, 263, 63]);
  } finally { await controller.dispose(); }
});

it('keeps new messages and the older continuation when the reader moves the head during and between page requests', async () => {
  const { history, read, wire, attach, append, older, head } = fixture(500);
  await attach();
  const fullAt = 500 + LIMITS.pageEntries - CLIENT_ROW_LIMITS.open;
  append(fullAt);
  await vi.advanceTimersByTimeAsync(0);
  expect(head()?.entries).toHaveLength(LIMITS.pageEntries);
  expect(head()?.cursor).toBe('stored:451');

  const reply = Promise.withResolvers<ClientRowsBefore>();
  wire.rowsBefore.mockReturnValueOnce(reply.promise);
  const pending = history.loadOlder(read);
  append(fullAt + 1);
  expect(head()?.cursor).toBe('stored:452');
  expect(history.cursor).toBe('stored:451');
  reply.resolve(older(451));
  await expect(pending).resolves.toBe(true);
  await expect(read.mock.results[0]!.value).resolves.toMatchObject({ result: { revision: fullAt } });
  expect(ids(history)).toEqual(expected(251, fullAt + 1));

  append(fullAt + 2);
  expect(head()?.cursor).toBe('stored:453');
  await expect(history.loadOlder(read)).resolves.toBe(true);
  expect(read.mock.calls.map(([params]) => params)).toEqual([
    { cursor: 'stored:451', limit: CLIENT_ROW_LIMITS.before, branch: 'stored', revision: fullAt },
    { cursor: 'stored:251', limit: CLIENT_ROW_LIMITS.before, branch: 'stored', revision: fullAt + 2 },
  ]);
  expect(wire.rowsBefore.mock.calls.map(([, before]) => before)).toEqual([451, 251]);
  expect(ids(history)).toEqual(expected(51, fullAt + 2));
  expect(history.cursor).toBe('stored:51');
});

const page = (revision: number, entries: Message[], cursor?: string): SessionSnapshot['history'] =>
  ({ revision, branch: 'stored', entries, ...(cursor === undefined ? {} : { cursor }) });
const accepted = (result: SessionSnapshot['history']): ResponseFor<'session.history'> => ({ v: 1, re: 'page', outcome: 'accepted', result });

it('advances across an empty older page and deduplicates entries against the current transcript', async () => {
  const history = new StoredHistory();
  history.merge(page(8, [], 'stored:6'));
  await expect(history.loadOlder(async () => accepted(page(8, [], 'stored:4')))).resolves.toBe(true);
  expect(history.cursor).toBe('stored:4');
  history.merge(page(9, [message(9)], 'stored:6'));
  await expect(history.loadOlder(async () => accepted(page(9, [message(1), { ...message(9), id: 'old-copy' }])))).resolves.toBe(true);
  expect(ids(history)).toEqual(['m-1', 'm-9']);
  expect(history.cursor).toBeUndefined();
});

it('starts at the new head after a disjoint reopen and discards an in-flight reply for the old head', async () => {
  const history = new StoredHistory();
  history.merge(page(10, [message(9), message(10)], 'stored:9'));
  const reply = Promise.withResolvers<ResponseFor<'session.history'>>();
  const pending = history.loadOlder(() => reply.promise);
  history.merge(page(40, [message(39), message(40)], 'stored:39'));
  reply.resolve(accepted(page(10, [message(8)], 'stored:8')));
  await expect(pending).resolves.toBe(false);
  expect(ids(history)).toEqual(expected(39, 40));
  expect(history.cursor).toBe('stored:39');
});

it('clears live and opening attachments before notifying subscribers and cancels an older read', async () => {
  const { sessions, history, attach, supply, wire, read, stop } = fixture(512);
  await attach();
  const pendingWire = Promise.withResolvers<StoredWire>();
  supply.mockReturnValueOnce(pendingWire.promise);
  const attaching = sessions.attach(otherSession);
  expect(sessions.readAttachment(otherSession)?.state.status).toBe('awaiting_snapshot');

  const reply = Promise.withResolvers<ClientRowsBefore>();
  wire.rowsBefore.mockReturnValueOnce(reply.promise);
  const reading = history.loadOlder(read);
  const views: unknown[] = [];
  const unsubscribe = sessions.subscribe(() => views.push([sessions.readAttachment(session), sessions.readAttachment(otherSession)]));
  sessions.detachAll();
  expect(views).toEqual([[undefined, undefined], [undefined, undefined]]);
  expect(stop).toHaveBeenCalledExactlyOnceWith(session);
  expect(wire.rowsBefore.mock.calls[0]?.[2].signal?.aborted).toBe(true);
  unsubscribe();

  pendingWire.resolve(wire);
  reply.resolve({ rows: [row(462)], more: false, archived: false });
  await expect(attaching).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'unavailable' } });
  await expect(reading).resolves.toBe(false);
  expect(wire.subscribe).toHaveBeenCalledTimes(1);
  expect(sessions.readAttachment(otherSession)).toBeUndefined();
  await attach();
  expect(wire.open).toHaveBeenCalledTimes(2);
});

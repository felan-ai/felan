import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { StoredWireError, type StoredWire, type StoredWireErrorCode, type StoredWireHandlers } from '@felan-ai/session-client';
import {
  LIMITS, ROW_SCHEMA_VERSION, type ClientCommandAccepted, type ClientCommandOutcomes, type ClientCommandRequest, type ClientOpenSession,
  type ClientRowsAfter, type ClientRowsBefore, type ClientSessionArchive, type ClientStoredHost, type ClientStoredRow, type OperationResult, type RemoteCommand,
} from '@felan-ai/session-protocol';
import { describeBlocked } from '../src/client/diagnostics.js';
import { StoredSessions } from '../src/client/stored-sessions.js';

const session = '00000000-0000-4000-8000-0000000000ab';
const otherSession = '00000000-0000-4000-8000-0000000000cd';
const requestId = '0199e6a4-8c1a-7c3e-9b1d-000000000001';
type Command = Exclude<RemoteCommand, { op: 'sessions.create' }>;
const commands = [
  { op: 'prompt', params: { text: 'Prompt' }, result: { runId: 'run' } },
  { op: 'steer', params: { text: 'Steer' }, result: { itemId: 'steering' } },
  { op: 'follow_up', params: { text: 'Follow up' }, result: { status: 'handled' } },
  { op: 'command.invoke', params: { name: 'command', arguments: 'argument', delivery: 'steer' }, result: { status: 'started', runId: 'run' } },
  { op: 'cancel', params: { runId: 'run' }, result: {} },
  { op: 'interaction.answer', params: { interactionId: 'question', answer: { kind: 'confirm', confirmed: true } }, result: {} },
  { op: 'set_model', params: { provider: 'provider', id: 'model' }, result: {} },
  { op: 'set_thinking', params: { thinking: 'low' }, result: {} },
  { op: 'compact', params: { method: 'summary', instructions: 'Keep decisions' }, result: { runId: 'compaction' } },
] satisfies { [O in Command['op']]: Pick<Extract<Command, { op: O }>, 'op' | 'params'> & { result: OperationResult<O> } }[Command['op']][];

const host: ClientStoredHost = { id: otherSession, teamId: otherSession, name: 'Other device', kind: 'workstation', status: 'online',
  capabilities: { operations: ['sessions.create', ...commands.map(({ op }) => op)], interactionKinds: [] } };
const message = (seq: number): ClientStoredRow => ({ schemaVersion: ROW_SCHEMA_VERSION, session, seq, rev: 1, occurredAt: seq,
  change: { type: 'message.completed', message: { id: `m-${seq}`, entryId: `e-${seq}`, role: 'assistant', timestamp: seq, content: [{ type: 'text', text: `row ${seq}` }] } } });
const opened = (id = session): ClientOpenSession => ({ host, session: { session: id, title: 'Stored title', lastSeq: 4, directory: 'project',
  updatedAt: 4, shared: true, runState: 'idle', state: 'open' },
  page: { rows: [message(3), { ...message(4), schemaVersion: ROW_SCHEMA_VERSION + 1 }], more: true } });

class FakeWire implements StoredWire {
  readonly channels = new Map<string, StoredWireHandlers>();
  readonly pending = new Map<string, RemoteCommand['op']>();
  open = vi.fn(async (id: string, _options: { limit: number; signal?: AbortSignal }): Promise<ClientOpenSession> => opened(id));
  rowsAfter = vi.fn(async (id: string, _after: number): Promise<ClientRowsAfter> => ({ ...opened(id), rows: [], more: false }));
  rowsBefore = vi.fn(async (_id: string, _before: number, _options: { limit: number; signal?: AbortSignal }): Promise<ClientRowsBefore> =>
    ({ rows: [message(2)], more: false, archived: true }));
  archive = vi.fn(async (_id: string, _before: number): Promise<ClientSessionArchive> => ({ rows: [message(1)], more: false }));
  send = vi.fn(async ({ id, command }: ClientCommandRequest): Promise<ClientCommandAccepted> => {
    this.pending.set(id, command.op);
    if ('session' in command) this.channels.get(command.session)?.outcome({ id, state: 'completed' });
    return { id, state: 'pending', expiresAt: 1 };
  });
  outcomes = vi.fn(async (ids: readonly string[]): Promise<ClientCommandOutcomes> => ({ commands: ids.flatMap(id => {
    const command = commands.find(({ op }) => op === this.pending.get(id));
    return command ? [{ id, op: command.op, state: 'completed', outcome: { v: 1, re: id, outcome: 'accepted', result: command.result } }] : [];
  }) }));
  watch = vi.fn();
  close = vi.fn((id: string) => { this.channels.delete(id); });
  subscribe = vi.fn((id: string, handlers: StoredWireHandlers) => {
    this.channels.set(id, handlers);
    handlers.status('joined');
    return { close: () => this.close(id), setWatching: (watching: boolean) => this.watch(id, watching) };
  });
}

function fixture() {
  const wire = new FakeWire();
  const supply = vi.fn(async () => wire as StoredWire);
  const sessions = new StoredSessions(supply);
  fixtures.push(sessions);
  return { wire, supply, sessions };
}

const fixtures: StoredSessions[] = [];
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  for (const sessions of fixtures.splice(0)) sessions.close();
  vi.useRealTimers();
});

describe('StoredSessions', () => {
  it('creates the wire lazily, watches each attachment, and shares its view until the reader changes', async () => {
    const { wire, supply, sessions } = fixture();
    const listener = vi.fn();
    const unsubscribe = sessions.subscribe(listener);
    expect(supply).not.toHaveBeenCalled();
    const pending = sessions.attach(session);
    expect(sessions.readAttachment(session)?.state.status).toBe('awaiting_snapshot');
    await expect(sessions.attach(session.toUpperCase())).rejects.toThrow('Session already attached');
    const reply = await pending;
    const first = sessions.readAttachment(session)!;
    expect(reply).toMatchObject({ outcome: 'accepted', result: { attachmentId: first.id, snapshot: { title: 'Stored title' } } });
    expect(first).toMatchObject({ state: { status: 'live', snapshot: { revision: 4 } }, stored: {
      host: { name: 'Other device', kind: 'workstation', status: 'online' }, partial: true, unavailable: ['cwd', 'catalog', 'policy', 'branch', 'model'],
      unreadable: { newer: true, invalid: false },
    } });
    expect(sessions.operations(session)).toEqual([...commands.map(({ op }) => op), 'session.history']);
    expect(wire.watch).toHaveBeenCalledWith(session, true);
    expect(sessions.readAttachment(session.toUpperCase())).toBe(first);
    expect(Object.isFrozen(first.state.snapshot?.history.entries)).toBe(true);
    await vi.advanceTimersByTimeAsync(0);
    listener.mockClear();
    wire.channels.get(session)!.events({ seq: 5, rows: [message(5)] });
    expect(listener).toHaveBeenCalledOnce();
    expect(sessions.readAttachment(session)).not.toBe(first);
    expect(sessions.readAttachment(session)?.state.snapshot?.revision).toBe(5);
    await sessions.attach(otherSession);
    expect(supply).toHaveBeenCalledTimes(2);
    expect(wire.watch).toHaveBeenCalledWith(otherSession, true);
    unsubscribe();
    listener.mockClear();
    await expect(sessions.detach(session)).resolves.toMatchObject({ outcome: 'accepted' });
    expect(wire.close).toHaveBeenCalledExactlyOnceWith(session);
    expect(sessions.readAttachment(session)).toBeUndefined();
    sessions.close();
    expect(wire.close).toHaveBeenCalledWith(otherSession);
    expect(sessions.readAttachment(otherSession)).toMatchObject({ state: { status: 'disconnected' }, stored: { readOnly: 'closed' } });
    expect(listener).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each([
    ['not_found', 'not_found'], ['unauthorized', 'authentication_required'], ['forbidden', 'forbidden'],
    ['unsupported', 'unsupported_operation'], ['unavailable', 'unavailable'], ['rate_limited', 'unavailable'],
  ] satisfies [StoredWireErrorCode, string][])('rejects a failed open with %s and disposes the reader', async (code, expected) => {
    const { wire, sessions } = fixture();
    wire.open.mockRejectedValueOnce(new StoredWireError(code));
    await expect(sessions.attach(session)).resolves.toMatchObject({ outcome: 'rejected', error: { code: expected } });
    expect(sessions.readAttachment(session)).toBeUndefined();
    expect(wire.close).toHaveBeenCalledExactlyOnceWith(session);
    expect(vi.getTimerCount()).toBe(0);
    await expect(sessions.attach(session)).resolves.toMatchObject({ outcome: 'accepted' });
  });

  it('retains a blocked view, retries it, and keeps history available when the host goes offline', async () => {
    const { wire, sessions } = fixture();
    await sessions.attach(session);
    wire.rowsAfter.mockRejectedValueOnce(new StoredWireError('unauthorized'));
    wire.channels.get(session)!.events({ seq: 4 });
    await vi.advanceTimersByTimeAsync(0);
    const blocked = sessions.readAttachment(session)!;
    expect(blocked.state.status).toBe('blocked');
    expect(describeBlocked(blocked.blocked)).toContain('Sign in to access stored sessions.');
    wire.open.mockResolvedValueOnce({ ...opened(), host: { ...host, status: 'offline' } });
    await expect(sessions.retryAttach(session)).resolves.toMatchObject({ outcome: 'accepted' });
    expect(sessions.readAttachment(session)).toMatchObject({ state: { status: 'live' }, stored: { readOnly: 'offline' } });
    expect(sessions.readAttachment(session)?.blocked).toBeUndefined();
    expect(sessions.operations(session)).toEqual(['session.history']);
    await expect(sessions.request('prompt', { text: 'Hi' }, { session })).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'unsupported_operation' } });
    expect(wire.send).not.toHaveBeenCalled();
  });

  it('keeps the snapshot visible while a temporary failure recovers', async () => {
    const { wire, sessions } = fixture();
    await sessions.attach(session);
    wire.rowsAfter.mockRejectedValueOnce(new StoredWireError('unavailable'));
    wire.channels.get(session)!.events({ seq: 4 });
    await vi.advanceTimersByTimeAsync(0);
    expect(sessions.readAttachment(session)).toMatchObject({ state: { status: 'recovering', snapshot: { revision: 4 } } });
    await expect(sessions.retryAttach(session)).resolves.toMatchObject({ outcome: 'accepted' });
    expect(sessions.readAttachment(session)?.state.status).toBe('live');
  });

  it('detaches during asynchronous wire creation without opening a reader', async () => {
    const { wire, supply, sessions } = fixture();
    let provide!: (value: StoredWire) => void;
    supply.mockReturnValueOnce(new Promise(resolve => { provide = resolve; }));
    const pending = sessions.attach(session);
    await vi.advanceTimersByTimeAsync(0);
    await sessions.detach(session);
    await expect(pending).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'unavailable' } });
    provide(wire);
    await vi.advanceTimersByTimeAsync(0);
    expect(wire.subscribe).not.toHaveBeenCalled();
    expect(sessions.readAttachment(session)).toBeUndefined();
  });

  it('does not cache a failed wire allocation', async () => {
    const { wire, supply, sessions } = fixture();
    supply.mockRejectedValueOnce(new StoredWireError('unauthorized'));
    await expect(sessions.attach(session)).resolves.toMatchObject({ error: { code: 'authentication_required' } });
    expect(sessions.readAttachment(session)).toBeUndefined();
    await expect(sessions.attach(session.toUpperCase())).resolves.toMatchObject({ outcome: 'accepted', result: { snapshot: { session } } });
    expect(wire.open).toHaveBeenCalledExactlyOnceWith(session, expect.anything());
  });

  it('does not open a stored wire for local-only options or for a session ID prefix', async () => {
    const { supply, sessions } = fixture();
    await expect(sessions.attach(session, { requirePolicy: 'acp-strict' })).resolves.toMatchObject({ error: { code: 'unsupported_operation' } });
    await expect(sessions.attach(session.slice(0, -4))).resolves.toMatchObject({ error: { code: 'not_found' } });
    expect(supply).not.toHaveBeenCalled();
  });

  it('passes history cursors to the reader and continues into the archive', async () => {
    const { wire, sessions } = fixture();
    await sessions.attach(session);
    const head = sessions.readAttachment(session)!.state.snapshot!.history;
    const params = { branch: head.branch, revision: head.revision };
    await expect(sessions.request('session.history', params, { session })).resolves.toMatchObject({ outcome: 'accepted', result: head });
    await expect(sessions.request('session.history', { ...params, revision: 2 }, { session })).resolves.toMatchObject({ error: { code: 'resync_required' } });
    const older = await sessions.request('session.history', { ...params, cursor: head.cursor!, limit: 1 }, { session });
    expect(older).toMatchObject({ outcome: 'accepted', result: { ...params, entries: [{ id: 'm-2' }], cursor: 'stored:2:archive' } });
    expect(wire.rowsBefore).toHaveBeenCalledExactlyOnceWith(session, 3, { limit: 1, signal: expect.any(AbortSignal) });
    expect(await sessions.request('session.history', { ...params, cursor: 'stored:2:archive' }, { session })).toMatchObject({ outcome: 'accepted', result: { entries: [{ id: 'm-1' }] } });
    expect(wire.archive).toHaveBeenCalledOnce();
    await expect(sessions.request('session.history', { ...params, cursor: 'invalid' }, { session })).resolves.toMatchObject({ error: { code: 'invalid_request' } });
    wire.rowsBefore.mockRejectedValueOnce(new Error('private data'));
    await expect(sessions.request('session.history', { ...params, cursor: head.cursor! }, { session })).resolves.toMatchObject({ error: { code: 'unavailable', message: 'Stored sessions are unavailable.' } });
  });

  it.each(commands)('sends $op and returns the command outcome', async ({ op, params, result }) => {
    const { wire, sessions } = fixture();
    await sessions.attach(session);
    const reply = await sessions.request(op, params, { session, id: requestId });
    expect(wire.send).toHaveBeenCalledExactlyOnceWith({ id: requestId, command: { op, session, params } }, { signal: expect.any(AbortSignal) });
    expect(reply).toEqual({ v: 1, re: requestId, outcome: 'accepted', result });
  });

  it('preserves server rejections and rejects local-only operations or parameters without sending', async () => {
    const { wire, sessions } = fixture();
    await sessions.attach(session);
    await expect(sessions.request('compact', { method: 'file' }, { session })).resolves.toMatchObject({ error: { code: 'invalid_request', message: expect.stringContaining('summary') } });
    await expect(sessions.request('compact', { instructions: 'é'.repeat(LIMITS.instructionsBytes) }, { session })).resolves.toMatchObject({ error: { code: 'invalid_request', message: expect.stringContaining('bytes') } });
    await expect(sessions.request('sessions.create', { cwd: '/' }, { session })).resolves.toMatchObject({ error: { code: 'unsupported_operation', message: "This works only on the session's own device." } });
    expect(wire.send).not.toHaveBeenCalled();
    const error = { code: 'busy', message: 'Wait for the current turn.', retryable: true };
    wire.outcomes.mockResolvedValueOnce({ commands: [{ id: requestId, op: 'prompt', state: 'completed', outcome: { v: 1, re: requestId, outcome: 'rejected', error } }] });
    await expect(sessions.request('prompt', { text: 'Prompt' }, { session, id: requestId })).resolves.toEqual({ v: 1, re: requestId, outcome: 'rejected', error });
  });
});

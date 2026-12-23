import { resolve } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { StoredWireError, type StoredWire, type StoredWireErrorCode, type StoredWireHandlers } from '@felan-ai/session-client';
import {
  LIMITS, ROW_SCHEMA_VERSION, type ClientCommandAccepted, type ClientCommandOutcomes, type ClientCommandRequest, type ClientOpenSession,
  type ClientRowsAfter, type ClientRowsBefore, type ClientSessionArchive, type ClientStoredHost, type ClientStoredRow, type Interaction,
  type Operation, type OperationResult, type RemoteCommand,
} from '@felan-ai/session-protocol';
import { FelanAccount } from '../src/client/account/index.js';
import type { SessionClient } from '../src/client/client.js';
import { describeBlocked } from '../src/client/diagnostics.js';
import { StoredSessions } from '../src/client/stored-sessions.js';
import { runDaemonFelan } from '../src/client-application.js';
import { submitTuiInput } from '../src/tui/commands.js';
import { TuiSessionController } from '../src/tui/controller.js';
import { TerminalInteractions } from '../src/tui/interactions.js';
import { snapshot } from './client-fixtures.js';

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

  it('reports unreadable content found in an older page', async () => {
    const { wire, sessions } = fixture();
    wire.open.mockResolvedValueOnce({ ...opened(), page: { rows: [message(4)], more: true } });
    await sessions.attach(session);
    expect(sessions.readAttachment(session)?.stored?.unreadable.newer).toBe(false);
    wire.rowsBefore.mockResolvedValueOnce({ rows: [message(2), { ...message(3), schemaVersion: ROW_SCHEMA_VERSION + 1 }], more: false });
    const { revision, branch, cursor } = sessions.readAttachment(session)!.state.snapshot!.history;
    await expect(sessions.request('session.history', { revision, branch, cursor: cursor! }, { session }))
      .resolves.toMatchObject({ result: { entries: [{ id: 'm-2' }] } });
    expect(sessions.readAttachment(session)?.stored?.unreadable.newer).toBe(true);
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

const cwd = resolve('/terminal-folder');
const localSnapshot = { ...snapshot(), cwd };
const signedIn = { apiUrl: 'https://felan.example.test', user: { id: otherSession } };
const summary = { session, host, title: 'Stored title', directory: 'project', updatedAt: 4, runState: 'idle', state: 'open' } as const;
const ok = <T>(result: T) => ({ v: 1 as const, re: 'request', outcome: 'accepted' as const, result });
const missing = { v: 1 as const, re: 'request', outcome: 'rejected' as const, error: { code: 'not_found', message: 'not found', retryable: false } };

function localClient() {
  const operations: Operation[] = ['sessions.list', 'sessions.create', 'prompt', 'session.rename'];
  const attachments = new Map<string, { id: string; session: string; state: { status: 'live'; snapshot: typeof localSnapshot } }>();
  const local = {
    status: 'ready' as SessionClient['status'],
    get capabilities() { return this.status === 'ready' ? { operations } : undefined; },
    operations: () => operations,
    identity: { namespaceId: 'production', instanceId: 'fixture', agentDir: '/agent', rootSet: ['/agent'] },
    connect: vi.fn(async () => {}), close: vi.fn(), subscribe: () => () => {}, getInteractions: () => [],
    readAttachment: (id: string) => attachments.get(id),
    attach: vi.fn(async (id: string) => {
      if (id !== localSnapshot.session) return missing;
      attachments.set(id, { id, session: id, state: { status: 'live', snapshot: localSnapshot } });
      return ok({ attachmentId: id, snapshot: localSnapshot });
    }),
    detach: vi.fn(async (id: string) => { attachments.delete(id); return ok({}); }),
    request: vi.fn(async (op: Operation, _params: unknown) => op === 'sessions.list' ? ok({ entries: [] })
      : op === 'sessions.create' ? ok({ sessionId: localSnapshot.session }) : ok({})),
    control: vi.fn(async () => ok({})),
  };
  return { local, client: local as unknown as SessionClient };
}

function terminalFixture() {
  const f = fixture();
  const { local, client } = localClient();
  const reset = vi.fn(async () => f.sessions.detachAll());
  const controller = new TuiSessionController(client, { sessions: f.sessions, reset, close: async () => f.sessions.close() });
  const account = new FelanAccount({ agentDir: '/unused', client: { kind: 'tui', version: 'fixture' } });
  const current = vi.spyOn(account, 'current').mockResolvedValue(signedIn);
  const sessionPages = vi.spyOn(account, 'sessionPages').mockImplementation(async function* () { yield [summary]; });
  controller.setSessionAccount(account);
  const dialogs = { confirm: vi.fn(async () => true), input: vi.fn(async () => undefined),
    select: vi.fn<import('../src/tui/dialogs.js').TuiDialogHost['select']>(async () => undefined) };
  const submit = (text: string) => submitTuiInput(controller, dialogs, text, { cwd, account, openBrowser: async () => {}, exit() {} });
  return { ...f, controller, local, account, current, sessionPages, dialogs, reset, submit };
}

describe('terminal with a stored session', () => {
  it.each(['id', 'prefix', 'list'] as const)('opens from %s at the current page without reading older rows', async how => {
    const f = terminalFixture();
    const opening: Array<string | undefined> = [];
    f.controller.subscribe(() => opening.push(f.controller.openingStored));
    f.wire.open.mockResolvedValueOnce({ ...opened(), session: { ...opened().session, lastSeq: 900_000 },
      page: { rows: [message(899_999), message(900_000)], more: true } });
    if (how === 'list') await f.controller.start({ cwd, resume: true }, async listing => {
      for await (const page of listing.more) for (const row of page) {
        if ('host' in row) return { session: row.session, host: row.host.name };
      }
    });
    else await f.controller.start({ cwd, sessionId: how === 'id' ? session : session.slice(0, -2) });
    expect(f.controller.sessionId).toBe(session);
    expect(f.controller.localCwd).toBeUndefined();
    expect(f.controller.hasOlderHistory).toBe(true);
    expect(f.controller.history.map(row => row.id)).toEqual(['m-899999', 'm-900000']);
    expect(opening).toContain(how === 'id' ? 'Felan' : host.name);
    expect(f.wire.open).toHaveBeenCalledOnce();
    expect(f.wire.rowsBefore).not.toHaveBeenCalled();
    expect(f.wire.rowsAfter).not.toHaveBeenCalled();
    expect(f.sessionPages).toHaveBeenCalledTimes(how === 'id' ? 0 : 1);
    await f.controller.dispose();
  });

  it('joins a page after a live update, advances the cursor, and stops at the beginning', async () => {
    const f = terminalFixture();
    await f.controller.attach(session);
    let provide!: (value: ClientRowsBefore) => void;
    f.wire.rowsBefore.mockReturnValueOnce(new Promise(resolve => { provide = resolve; }));
    const loading = f.submit('/history');
    f.wire.channels.get(session)!.events({ seq: 5, rows: [message(5)] });
    provide({ rows: [message(2)], more: false, archived: true });
    await loading;
    expect(f.controller.history.map(row => row.id)).toEqual(['m-2', 'm-3', 'm-5']);
    expect(f.wire.rowsBefore).toHaveBeenCalledOnce();
    expect(f.wire.archive).not.toHaveBeenCalled();
    await f.submit('/history');
    expect(f.wire.archive).toHaveBeenCalledOnce();
    expect(f.controller.history.map(row => row.id)).toEqual(['m-1', 'm-2', 'm-3', 'm-5']);
    expect(f.controller.hasOlderHistory).toBe(false);
    await f.submit('/history');
    expect(f.wire.archive).toHaveBeenCalledOnce();
    await f.controller.dispose();
  });

  it.each([
    ['unauthorized', 'Sign in with /remote login to open sessions from other devices.'],
    ['forbidden', 'You do not have access to this session on Felan.'],
    ['not_found', 'You do not have access to this session on Felan.'],
    ['unsupported', 'This Felan server cannot open sessions yet.'],
    ['unavailable', 'Could not reach Felan to open this session. Try again.'],
  ] as const)('keeps the previous session when the stored open fails with %s', async (code, text) => {
    const f = terminalFixture();
    await f.controller.attach(localSnapshot.session);
    f.wire.open.mockRejectedValueOnce(new StoredWireError(code));
    await expect(f.controller.attach(session, 'resume', true, undefined, host.name)).rejects.toThrow(text);
    expect(f.controller.notice).toBe(text);
    expect(f.controller.sessionId).toBe(localSnapshot.session);
    expect(f.local.detach).not.toHaveBeenCalled();
    await f.controller.dispose();
  });

  it.each([
    ['signed out', 'unauthorized', ' Sign in with /remote login to open sessions from other devices.'],
    ['signed in', 'not_found', ''],
  ] as const)('starts a new session for an unknown ID when %s', async (_state, code, hint) => {
    const f = terminalFixture();
    if (code === 'unauthorized') f.current.mockResolvedValue(undefined);
    f.wire.open.mockRejectedValue(new StoredWireError(code));
    const create = vi.spyOn(f.controller, 'create').mockResolvedValue(undefined);
    await f.controller.start({ cwd, sessionId: session });
    expect(create).toHaveBeenCalledOnce();
    expect(f.controller.storedStartupFailed).toBe(false);
    expect(f.controller.notice).toBe(`Session '${session}' was not found. Starting a new session.${hint}`);
    expect(await f.controller.resumeSession(session)).toBe(false);
    expect(f.controller.notice).toBe(`The session was not found.${hint}`);
    await f.controller.dispose();
  });

  it.each(['disconnected', 'incompatible'] as const)('works with a %s local daemon', async status => {
    const f = terminalFixture();
    f.local.status = status;
    f.local.connect.mockRejectedValueOnce(new Error('Cannot start local daemon'));
    await f.controller.start({ cwd, sessionId: session });
    expect(f.controller.sessionId).toBe(session);
    expect(await f.controller.submit('Prompt')).toBe(true);
    expect(await f.submit('/steer Steer')).toBe(true);
    expect(await f.submit('/follow-up Follow up')).toBe(true);
    expect(await f.submit('/cancel')).toBe(true);
    expect(await f.submit('/model provider/model')).toBe(true);
    expect(await f.submit('/thinking low')).toBe(true);
    expect(await f.submit('/skill:review now')).toBe(true);
    expect(await f.submit('/compact Keep decisions')).toBe(true);
    expect(f.wire.send.mock.calls.map(([request]) => request.command.op)).toEqual([
      'prompt', 'steer', 'follow_up', 'cancel', 'set_model', 'set_thinking', 'command.invoke', 'compact',
    ]);
    expect(f.local.attach).not.toHaveBeenCalled();
    expect(f.local.request).not.toHaveBeenCalled();
    await f.controller.dispose();
  });

  it('answers owner questions but never offers or sends a local-console answer', async () => {
    const f = terminalFixture();
    const item = (id: string, authority: 'owner' | 'local-console'): Interaction => ({
      id, authority, scope: { kind: 'session', root: session, session }, request: { kind: 'confirm', title: 'Confirm', message: 'Confirm?' },
      createdAt: 1, state: 'waiting',
    });
    await f.controller.attach(session);
    f.local.status = 'disconnected';
    const present = vi.fn(async () => ({ state: 'answered', answer: { kind: 'confirm', confirmed: true } }));
    const interactions = new TerminalInteractions(f.controller, { present } as unknown as ConstructorParameters<typeof TerminalInteractions>[1]);
    f.wire.channels.get(session)!.events({ seq: 6, rows: [item('question', 'owner'), item('device', 'local-console')].map((interaction, index) => ({
      schemaVersion: ROW_SCHEMA_VERSION, session, seq: 5 + index, rev: 1, occurredAt: 5 + index, change: { type: 'interaction.requested', interaction },
    })) });
    await vi.advanceTimersByTimeAsync(0);
    expect(present).toHaveBeenCalledOnce();
    expect(f.wire.send.mock.calls[0]?.[0].command).toMatchObject({ op: 'interaction.answer', params: { interactionId: 'question' } });
    expect(f.controller.notes.some(note => note.text.includes('can only be answered'))).toBe(true);
    await expect(f.controller.perform('interaction.answer', { interactionId: 'device', answer: { kind: 'confirm', confirmed: true } }, session))
      .rejects.toThrow("This works only on the session's own device.");
    expect(f.wire.send).toHaveBeenCalledOnce();
    await interactions.dispose(); await f.controller.dispose();
  });

  it('signs out with no local daemon and closes the remote view', async () => {
    const f = terminalFixture();
    const signOut = vi.spyOn(f.account, 'signOut').mockResolvedValue(undefined);
    await f.controller.attach(session);
    f.local.status = 'disconnected';
    expect(await f.submit('/remote logout')).toBe(true);
    expect(signOut).toHaveBeenCalledOnce();
    expect(f.reset).toHaveBeenCalledOnce();
    expect(f.wire.close).toHaveBeenCalledExactlyOnceWith(session);
    expect(f.controller.sessionId).toBeUndefined();
    expect(f.controller.notes.map(note => note.text)).toContain('Remote session closed because you signed out of Felan.');
    await f.controller.dispose();
  });

  it('closes the old account view when a different user signs in', async () => {
    const f = terminalFixture();
    f.dialogs.select.mockImplementation((_title, _choices, options) => new Promise(resolve => {
      options?.signal?.addEventListener('abort', () => resolve(undefined), { once: true });
    }));
    vi.spyOn(f.account, 'startSignIn').mockResolvedValue({ userCode: 'CODE', verificationUri: 'https://felan.example.test/sign-in',
      verificationUriComplete: 'https://felan.example.test/sign-in?code=CODE', expiresAt: 60_000,
      wait: async () => ({ user: { id: session } }), cancel() {} });
    await f.controller.attach(session);
    f.local.status = 'disconnected';
    expect(await f.submit('/remote login')).toBe(true);
    expect(f.controller.sessionId).toBeUndefined();
    expect(f.wire.close).toHaveBeenCalledExactlyOnceWith(session);
    expect(f.controller.notes.map(note => note.text)).toContain('Remote session closed because you signed in to a different Felan account.');
    await f.controller.dispose();
  });

  it('opens a new local session in the terminal folder and refuses file links before sending them', async () => {
    const f = terminalFixture();
    await f.controller.attach(session);
    await expect(f.controller.perform('prompt', { text: 'Prompt', attachments: [{ type: 'resource_link', uri: 'file:///local' }] }, session))
      .rejects.toThrow('Files on this device cannot be attached to a remote session.');
    expect(f.wire.send).not.toHaveBeenCalled();
    await f.submit('/new');
    expect(f.local.request).toHaveBeenCalledWith('sessions.create', { cwd }, {});
    expect(f.controller.localCwd).toBe(cwd);
    await f.controller.dispose();
  });

  it.each(['restart', 'relaunch'] as const)('keeps the terminal folder and remote ID for %s', async action => {
    const wire = new FakeWire();
    const close = vi.fn(async () => {});
    const restartProcess = vi.fn(async () => undefined as never);
    const account = new FelanAccount({ agentDir: '/unused', client: { kind: 'tui', version: 'fixture' } });
    let runs = 0;
    await runDaemonFelan({ cwd, agentDir: '/unused', sessionId: session }, {
      createClient: () => localClient().client, account, storedConnection: { connect: async () => wire, close }, waitForStop: async () => {}, restartProcess,
      runTerminal: async (controller, options) => {
        expect(options.account).toBe(account);
        await controller.start(options);
        expect(controller.sessionId).toBe(session);
        expect(options.cwd).toBe(cwd);
        if (++runs === 1) expect(await options.onDaemonAction!(action, true, '', true)).toBe(true);
      },
    });
    expect(runs).toBe(action === 'restart' ? 2 : 1);
    expect(close).toHaveBeenCalledTimes(runs);
    if (action === 'relaunch') expect(restartProcess).toHaveBeenCalledWith(expect.objectContaining({ cwd, sessionId: session }));
  });
});

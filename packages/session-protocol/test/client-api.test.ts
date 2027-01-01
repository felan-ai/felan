import { describe, expect, expectTypeOf, it } from 'vitest';
import * as protocol from '../src/index.js';
import { remoteStatus } from './fixtures.js';

const sessionId = '0199e6a4-8c1a-7c3e-9b1d-2f4a5b6c7d8e';
const hostId = '5b1f7c2e-3d4a-4b5c-8d6e-7f8091a2b3c4';
const deviceId = '6b1f7c2e-3d4a-4b5c-8d6e-7f8091a2b3c4';
const teamId = '7b1f7c2e-3d4a-4b5c-8d6e-7f8091a2b3c4';
const userId = '8b1f7c2e-3d4a-4b5c-8d6e-7f8091a2b3c4';
const uuid = (index: number) => `00000000-0000-0000-0000-${index.toString(16).padStart(12, '0')}`;
const startRequest: protocol.ClientSignInStartRequest = {
  protocol: protocol.PROTOCOL_VERSION, device: { id: deviceId, name: 'MacBook' },
  client: { kind: 'tui', version: '0.1.0' },
};
const startResponse: protocol.ClientSignInStartResponse = {
  deviceCode: 'd'.repeat(43), userCode: 'BCDF-GHJK', verificationUri: 'https://app.felan.ai/connect',
  verificationUriComplete: 'https://app.felan.ai/connect?code=BCDF-GHJK', interval: 5, expiresAt: 1_700_000_000_000,
};
const pollRequest: protocol.ClientSignInPollRequest = { deviceCode: startResponse.deviceCode };
const tokenRequest: protocol.ClientTokenRefreshRequest = { refreshToken: 'test-refresh-token' };
const tokenResponse: protocol.ClientTokenResponse = { accessToken: 'test-access-token', expiresAt: 1_700_000_000_000, ...tokenRequest };
const grant: protocol.ClientSignInGrant = { ...tokenResponse, user: { id: userId }, device: { id: deviceId } };
const machine: NonNullable<protocol.ClientSignInGrant['machine']> = {
  credential: 'fln_pat_SYNTHETIC_SECRET', host: { id: hostId, teamId },
};
const signInError: protocol.ClientSignInError = { code: 'authorization_pending', message: 'Approval is pending.' };
const tokenError: protocol.ClientTokenError = { code: 'invalid_grant', message: 'Sign in again.' };
const signOutRequest: protocol.ClientSignOutRequest = tokenRequest;
const apiError: protocol.ClientApiError = { code: 'unavailable', message: 'Try again later.' };
const summary: protocol.ClientSessionSummary = {
  session: sessionId, host: { id: hostId, name: 'MacBook', kind: 'workstation', teamId }, title: 'Fix login',
  directory: 'felan', state: 'open', runState: 'idle', updatedAt: 1_700_000_000_000,
};
const sessionsPage: protocol.ClientSessionsPage = { sessions: [summary] };
const device: protocol.ClientDevice = {
  id: deviceId, name: 'MacBook', current: true, signIn: { client: 'tui', createdAt: 1_700_000_000_000 },
};
const pairing: NonNullable<protocol.ClientDevice['pairing']> = {
  host: { id: hostId, name: 'MacBook', teamId }, pairedAt: 1_700_000_000_000,
};
const devicesPage: protocol.ClientDevicesPage = { devices: [device] };

describe('client API paths', () => {
  it('exports frozen origin-relative paths and a validated device path', () => {
    expect(protocol.CLIENT_API_PATHS).toEqual({
      signInStart: '/api/v1/clients/sign-ins', signInPoll: '/api/v1/clients/sign-ins/poll', token: '/api/v1/clients/tokens',
      databaseToken: '/api/v1/clients/database-tokens', commands: '/api/v1/me/commands', sessionArchive: '/api/v1/me/sessions/{id}/archive',
      signOut: '/api/v1/clients/sign-out', sessions: '/api/v1/me/sessions', devices: '/api/v1/me/devices',
      device: '/api/v1/me/devices/{id}',
    });
    expect(Object.isFrozen(protocol.CLIENT_API_PATHS)).toBe(true);
    for (const id of [deviceId, deviceId.toUpperCase()]) expect(protocol.clientDevicePath(id)).toBe(`/api/v1/me/devices/${id}`);
    for (const id of ['', 'not-a-uuid', '../devices', `${deviceId}/..`, `${deviceId}?all=true`, `${deviceId}\n`]) {
      expect(() => protocol.clientDevicePath(id)).toThrow(protocol.ProtocolValidationError);
    }
  });
});

const storedSession: protocol.ClientStoredSession = {
  session: sessionId, title: 'Fix login', directory: 'felan', shared: true, state: 'open', runState: 'idle', lastSeq: 13, updatedAt: 10,
};
const storedHost: protocol.ClientStoredHost = {
  ...summary.host, status: 'online', capabilities: { operations: ['prompt'], interactionKinds: [] },
};
const storedRow = (seq: number): protocol.ClientStoredRow => ({
  schemaVersion: protocol.ROW_SCHEMA_VERSION, session: sessionId.toUpperCase(), seq, rev: 1, occurredAt: 10, change: { type: 'queue.updated', queue: [] },
});
const storedRows = (length: number) => Array.from({ length }, (_, index) => storedRow(index + 1));
const openSession: protocol.ClientOpenSession = {
  session: storedSession, host: storedHost,
  snapshot: { seq: 10, rulesVersion: 1, rows: [storedRow(4), storedRow(9)] },
  page: { rows: [storedRow(11), storedRow(12), storedRow(13)], more: true },
};

describe('client stored-session paths and database functions', () => {
  it('validates the archive path identifier and query', () => {
    expect(protocol.clientSessionArchivePath(sessionId, { before: 12, limit: 1 })).toBe(`/api/v1/me/sessions/${sessionId}/archive?before=12&limit=1`);
    const upper = sessionId.toUpperCase();
    expect(protocol.clientSessionArchivePath(upper, { before: 1, limit: 200 })).toBe(`/api/v1/me/sessions/${upper}/archive?before=1&limit=200`);
    for (const id of [`${sessionId}\n`, 'not-a-uuid', `${sessionId}/../`]) {
      expect(() => protocol.clientSessionArchivePath(id, { before: 1, limit: 1 })).toThrow(protocol.ProtocolValidationError);
    }
    for (const number of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1, NaN, Infinity]) {
      expect(() => protocol.clientSessionArchivePath(sessionId, { before: number, limit: 1 })).toThrow(protocol.ProtocolValidationError);
      expect(() => protocol.clientSessionArchivePath(sessionId, { before: 1, limit: number })).toThrow(protocol.ProtocolValidationError);
    }
    expect(() => protocol.clientSessionArchivePath(sessionId, { before: 1, limit: 201 })).toThrow(protocol.ProtocolValidationError);
  });

  it('maps database function names to SQL argument types and freezes the limits', () => {
    const functions = protocol.CLIENT_DATABASE_FUNCTIONS;
    expect(functions).toEqual({ open: 'client_open_session', rowsAfter: 'client_session_rows_after',
      rowsBefore: 'client_session_rows_before', outcomes: 'client_command_outcomes' });
    expect(Object.isFrozen(functions)).toBe(true);
    expect(protocol.CLIENT_ROW_LIMITS).toEqual({ open: 50, after: 500, before: 200, outcomes: 64 });
    expect(Object.isFrozen(protocol.CLIENT_ROW_LIMITS)).toBe(true);
    expectTypeOf<protocol.ClientDatabaseFunctionArgs[typeof functions.open]>().toEqualTypeOf<{ p_session: string; p_limit: number }>();
    expectTypeOf<protocol.ClientDatabaseFunctionArgs[typeof functions.rowsAfter]>().toEqualTypeOf<{ p_session: string; p_after: number; p_limit: number }>();
    expectTypeOf<protocol.ClientDatabaseFunctionArgs[typeof functions.rowsBefore]>().toEqualTypeOf<{ p_session: string; p_before: number; p_limit: number }>();
    expectTypeOf<protocol.ClientDatabaseFunctionArgs[typeof functions.outcomes]>().toEqualTypeOf<{ p_ids: string[] }>();
  });
});

describe('client database tokens', () => {
  it('parses only the current protocol in token requests', () => {
    expect(protocol.parseClientDatabaseTokenRequest({ protocol: 1, future: true })).toEqual({ protocol: 1 });
    for (const value of [{}, { protocol: 2 }, { protocol: '1' }]) {
      expect(() => protocol.parseClientDatabaseTokenRequest(value)).toThrow(protocol.ProtocolValidationError);
    }
  });

  it('requires a user, an HTTP(S) URL without user info, and refresh no later than expiry', () => {
    const response: protocol.ClientDatabaseTokenResponse = { token: 'test-token', expiresAt: 10, refreshAt: 5,
      user: { id: userId }, supabase: { url: 'https://example.supabase.co', publishableKey: 'sb_publishable_test' } };
    expect(protocol.parseClientDatabaseTokenResponse(response)).toEqual(response);
    const local = { ...response, refreshAt: 10, supabase: { ...response.supabase, url: 'http://localhost:54321/#ok' } };
    expect(protocol.parseClientDatabaseTokenResponse(local)).toEqual(local);
    for (const url of ['/supabase', 'ftp://example.com', 'https://', 'https://user@example.com', 'https://:secret@example.com',
      'https://@example.com', 'https://\n/user@example.com', 'https://host name']) {
      expect(() => protocol.parseClientDatabaseTokenResponse({ ...response, supabase: { ...response.supabase, url } })).toThrow(/Invalid database URL/);
    }
    expect(() => protocol.parseClientDatabaseTokenResponse({ ...response, refreshAt: 11 })).toThrow(/refresh is after expiry/);
    for (const fields of [{ refreshAt: -1 }, { expiresAt: 1.5 }, { user: { id: 'invalid' } }, { token: '' },
      { supabase: { ...response.supabase, publishableKey: '' } }]) {
      expect(() => protocol.parseClientDatabaseTokenResponse({ ...response, ...fields })).toThrow(protocol.ProtocolValidationError);
    }
  });
});

describe('client stored session and host records', () => {
  it('reuses published session metadata and resource schemas without a row schema version', () => {
    const skill = { name: 'review', description: '', path: '.agents/skills/review/SKILL.md', scope: 'project' };
    const session = { ...storedSession, parent: userId, lastActivity: 6, lastSeq: 0,
      processes: [{ id: 'p1', command: 'pnpm test', kind: 'detached', state: 'running', startedAt: 5 }],
      skills: [skill], tasks: [{ id: 'T-ABC123', title: 'Fix login', status: 'pending', blockedBy: [] }] };
    expect(protocol.parseClientStoredSession(storedSession)).toEqual(storedSession);
    expect(protocol.parseClientStoredSession({ ...session, schemaVersion: 1 })).toEqual(session);
    for (const fields of [{ lastSeq: -1 }, { lastSeq: 0.5 }, { shared: 'true' }, { updatedAt: -1 }, { parent: 'invalid' },
      { skills: [{ ...skill, path: '/home/user/SKILL.md' }] }, { processes: [{ id: 'p1' }] }, { tasks: [{ id: 'T-ABC123' }] }]) {
      expect(() => protocol.parseClientStoredSession({ ...session, ...fields })).toThrow(protocol.ProtocolValidationError);
    }
  });

  it('parses child session metadata', () => {
    const child: protocol.ClientStoredChild = { session: userId, title: 'Review', state: 'closed', runState: 'interrupted', updatedAt: 12 };
    expect(protocol.parseClientStoredChild({ ...child, future: true })).toEqual(child);
    for (const fields of [{ session: 'invalid' }, { title: 'é'.repeat(513) }, { state: 'deleted' }, { runState: 'stopped' }, { updatedAt: -1 }]) {
      expect(() => protocol.parseClientStoredChild({ ...child, ...fields })).toThrow(protocol.ProtocolValidationError);
    }
  });

  it('preserves optional child lists in standalone, open and rows-after session records', () => {
    const child: protocol.ClientStoredChild = { session: userId, title: 'Review', state: 'open', runState: 'running', updatedAt: 12 };
    const children = Array.from({ length: protocol.LIMITS.pageEntries }, (_, index) => ({ ...child, session: uuid(index) }));
    const readSessions = [
      protocol.parseClientStoredSession,
      (session: unknown) => protocol.parseClientOpenSession({ ...openSession, session }).session,
      (session: unknown) => protocol.parseClientRowsAfter({ session, host: storedHost, rows: [], more: false }, sessionId, 13).session,
    ];
    for (const read of readSessions) {
      expect(read(storedSession)).not.toHaveProperty('children');
      for (const list of [[], [child], children]) expect(read({ ...storedSession, children: list }).children).toEqual(list);
      expect(() => read({ ...storedSession, children: [...children, child] })).toThrow(protocol.ProtocolValidationError);
      expect(() => read({ ...storedSession, children: [child, { ...child, session: child.session.toUpperCase() }] })).toThrow(/Duplicate child session/);
      expect(() => read({ ...storedSession, children: [{ ...child, session: sessionId.toUpperCase() }] })).toThrow(/cannot list itself/);
    }
  });

  it('parses each host status and validates its capabilities and version', () => {
    expect(protocol.parseClientStoredHost(storedHost)).toEqual(storedHost);
    for (const status of ['online', 'offline', 'revoked', 'needs_update'] as const) {
      const host = { ...storedHost, status, kind: 'cloud', daemonVersion: '0.8.0' };
      expect(protocol.parseClientStoredHost(host)).toEqual(host);
    }
    for (const fields of [{ id: 'invalid' }, { teamId: 'invalid' }, { status: 'unknown' }, { kind: 'server' }, { daemonVersion: '' },
      { capabilities: { operations: ['prompt', 'prompt'], interactionKinds: [] } }, { capabilities: {} }]) {
      expect(() => protocol.parseClientStoredHost({ ...storedHost, ...fields })).toThrow(protocol.ProtocolValidationError);
    }
  });
});

describe('client open session reply', () => {
  it('accepts a sparse partial snapshot with or without a full snapshot', () => {
    const { snapshot, ...reply } = openSession;
    for (const full of [reply, openSession]) {
      const partial = { ...full, partialSnapshot: snapshot };
      expect(protocol.parseClientOpenSession(partial)).toEqual(partial);
    }
  });

  it('accepts a sparse snapshot and a contiguous page that retains newer and invalid events', () => {
    expect(protocol.parseClientOpenSession(openSession)).toEqual(openSession);
    const { snapshot: _, ...withoutSnapshot } = openSession;
    const newer = { ...storedRow(12), schemaVersion: protocol.ROW_SCHEMA_VERSION + 1, change: { type: 'future.change', data: [1, { enabled: true }] } };
    const invalid = { ...storedRow(13), change: { type: 'run.updated' } };
    const page = { rows: [storedRow(11), newer, invalid], more: false };
    const result = protocol.parseClientOpenSession({ ...withoutSnapshot, page });
    expect(result).toEqual({ ...withoutSnapshot, page });
    expect(result.page.rows.map(protocol.readStoredRow)).toEqual([
      { kind: 'event', event: storedRow(11) }, { kind: 'newer', seq: 12 }, { kind: 'invalid', seq: 13 },
    ]);
    expect(protocol.parseClientOpenSession({ ...withoutSnapshot, session: { ...storedSession, lastSeq: 0 },
      snapshot: { seq: 0, rulesVersion: 2, rows: [] }, page: { rows: [], more: false } }).snapshot?.rows).toEqual([]);
  });

  it.each([
    [[{ ...storedRow(11), session: hostId }], /another session/],
    [[storedRow(12), storedRow(11)], /ascend/],
    [[storedRow(11), storedRow(11)], /duplicates/],
    [[storedRow(11), storedRow(13)], /gap/],
    [[storedRow(13), storedRow(14)], /must end at the newest row/],
    [[storedRow(11), storedRow(12)], /must end at the newest row/],
    [[{ ...storedRow(11), change: {} }], /Schema validation failed/],
  ] as const)('rejects invalid open page rows %j', (rows, error) => {
    expect(() => protocol.parseClientOpenSession({ ...openSession, page: { rows, more: true } })).toThrow(error);
  });

  it.each([
    [{ seq: 14, rulesVersion: 1, rows: [] }, /Snapshot is ahead/],
    [{ seq: 10, rulesVersion: 1, rows: [storedRow(11)] }, /ahead of the snapshot/],
    [{ seq: 10, rulesVersion: 1, rows: [storedRow(9), storedRow(4)] }, /ascend/],
    [{ seq: 10, rulesVersion: 1, rows: [storedRow(4), storedRow(4)] }, /duplicates/],
    [{ seq: 10, rulesVersion: 1, rows: [{ ...storedRow(9), session: hostId }] }, /another session/],
    [{ seq: 10, rulesVersion: 0, rows: [] }, /Schema validation failed/],
  ] as const)('rejects an invalid open snapshot %j', (snapshot, error) => {
    expect(() => protocol.parseClientOpenSession({ ...openSession, snapshot })).toThrow(error);
    expect(() => protocol.parseClientOpenSession({ ...openSession, partialSnapshot: snapshot })).toThrow(error);
  });

  it('limits the open page without limiting the snapshot to one page', () => {
    const rows = storedRows(protocol.CLIENT_ROW_LIMITS.open + 1);
    const reply = { ...openSession, session: { ...storedSession, lastSeq: rows.length },
      snapshot: { seq: rows.length, rulesVersion: 1, rows }, page: { rows: rows.slice(1), more: true } };
    expect(protocol.parseClientOpenSession(reply)).toEqual(reply);
    expect(() => protocol.parseClientOpenSession({ ...reply, page: { ...reply.page, rows } })).toThrow(protocol.ProtocolValidationError);
  });
});

describe('client row pages', () => {
  it('accepts empty, short and full rows-after pages, including when more rows exist', () => {
    for (const rows of [[], [storedRow(1)], storedRows(protocol.CLIENT_ROW_LIMITS.after)]) {
      const reply = { session: { ...storedSession, lastSeq: 1000 }, host: storedHost, rows, more: true };
      expect(protocol.parseClientRowsAfter(reply, sessionId.toUpperCase(), 0)).toEqual(reply);
    }
  });

  it('rejects wrong rows-after metadata, positions, ordering, gaps and oversized pages', () => {
    const reply = { session: storedSession, host: storedHost, rows: [storedRow(11), storedRow(12)], more: true };
    expect(() => protocol.parseClientRowsAfter(reply, hostId, 10)).toThrow(/reply belongs to another session/);
    expect(() => protocol.parseClientRowsAfter({ ...reply, rows: [] }, hostId, 10)).toThrow(/reply belongs to another session/);
    for (const position of [9, 11]) expect(() => protocol.parseClientRowsAfter(reply, sessionId, position)).toThrow(/does not start/);
    for (const position of [-1, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
      expect(() => protocol.parseClientRowsAfter(reply, sessionId, position)).toThrow(protocol.ProtocolValidationError);
    }
    for (const [rows, error] of [
      [[{ ...storedRow(11), session: hostId }], /row belongs to another session/],
      [[storedRow(11), storedRow(11)], /duplicates/], [[storedRow(12), storedRow(11)], /ascend/], [[storedRow(11), storedRow(13)], /gap/],
      [storedRows(protocol.CLIENT_ROW_LIMITS.after + 1), /Schema validation failed/],
    ] as const) expect(() => protocol.parseClientRowsAfter({ ...reply, rows }, sessionId, 10)).toThrow(error);
  });

  it.each([
    ['before', protocol.parseClientRowsBefore, { archived: true }],
    ['archive', protocol.parseClientSessionArchive, {}],
  ] as const)('validates %s pages with an exclusive upper cursor', (_name, parse, fields) => {
    const value = { rows: [storedRow(5), storedRow(6)], more: true, ...fields };
    for (const position of [7, 9]) expect(parse(value, sessionId, position)).toEqual(value);
    expect(parse({ ...value, rows: [], more: false }, sessionId, 1)).toEqual({ ...value, rows: [], more: false });
    const limit = protocol.CLIENT_ROW_LIMITS.before;
    const full = { ...value, rows: storedRows(limit) };
    expect(parse(full, sessionId, limit + 1)).toEqual(full);
    for (const position of [5, 6]) expect(() => parse(value, sessionId, position)).toThrow(/must end below/);
    for (const position of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
      expect(() => parse(value, sessionId, position)).toThrow(protocol.ProtocolValidationError);
    }
    for (const [rows, error] of [
      [[{ ...storedRow(5), session: hostId }], /another session/], [[storedRow(5), storedRow(5)], /duplicates/],
      [[storedRow(6), storedRow(5)], /ascend/], [[storedRow(5), storedRow(7)], /gap/], [storedRows(limit + 1), /Schema validation failed/],
    ] as const) expect(() => parse({ ...value, rows }, sessionId, limit + 2)).toThrow(error);
    expect(() => parse(value, 'invalid', 7)).toThrow(protocol.ProtocolValidationError);
    expect(() => parse({ ...value, more: 1 }, sessionId, 7)).toThrow(protocol.ProtocolValidationError);
  });

  it('requires the archived flag in database rows-before replies only', () => {
    const reply = { rows: [storedRow(5)], more: false };
    expect(protocol.parseClientRowsBefore({ ...reply, archived: false }, sessionId, 6)).toEqual({ ...reply, archived: false });
    expect(() => protocol.parseClientRowsBefore(reply, sessionId, 6)).toThrow(protocol.ProtocolValidationError);
    expect(protocol.parseClientSessionArchive({ ...reply, archived: true }, sessionId, 6)).toEqual(reply);
  });
});

describe('client commands and outcomes', () => {
  const commandId = (index: number) => `0199e6a4-8c1a-7c3e-9b1d-${index.toString(16).padStart(12, '0')}`;
  const id = commandId(0);

  it('requires a client UUIDv7 and a host only for commands without a session, and validates remote params', () => {
    const create = { id, host: hostId, command: { op: 'sessions.create', params: { project: 'p1' } } };
    const prompt = { id, command: { op: 'prompt', session: sessionId, params: { text: 'Hi' } } };
    expect(protocol.parseClientCommandRequest(create)).toEqual(create);
    expect(protocol.parseClientCommandRequest(prompt)).toEqual(prompt);
    const { host: _, ...noHost } = create;
    expect(() => protocol.parseClientCommandRequest(noHost)).toThrow(/Host is required only/);
    expect(() => protocol.parseClientCommandRequest({ ...prompt, host: hostId })).toThrow(/Host is required only/);
    for (const input of [{ ...create, host: 'invalid' }, { ...prompt, id: hostId }, { ...prompt, id: id + '\n' },
      { ...prompt, command: { ...prompt.command, op: 'rename' } }]) {
      expect(() => protocol.parseClientCommandRequest(input)).toThrow(protocol.ProtocolValidationError);
    }
    const badAttachment = { type: 'image', mimeType: 'image/png', data: 'invalid' };
    expect(() => protocol.parseClientCommandRequest({ ...prompt, command: { ...prompt.command,
      params: { ...prompt.command.params, attachments: [badAttachment] } } })).toThrow(/base64/);
  });

  it('validates project-relative workspace commands and worktree results', () => {
    const params = { project: 'p1', path: 'nested/repo' };
    const move = { id, command: { op: 'session.move', session: sessionId, params } };
    const list = { id, host: hostId, command: { op: 'host.worktrees.list', params: { ...params, path: '.' } } };
    const create = { id, host: hostId, command: { op: 'host.worktrees.create', params: { ...params, branch: 'topic' } } };
    const remove = { id, host: hostId, command: { op: 'host.worktrees.remove', params: { ...params, worktree: 'checkout', force: true } } };
    for (const request of [move, list, create, remove, { id, command: { op: 'session.move.cancel', session: sessionId, params: {} } }]) {
      expect(protocol.parseClientCommandRequest(request)).toEqual(request);
    }
    expect(() => protocol.parseClientCommandRequest({ id, command: list.command })).toThrow(/Host is required/);
    expect(() => protocol.parseClientCommandRequest({ ...list, command: { ...list.command, session: sessionId } })).toThrow();
    for (const path of ['../other', 'nested/../other', './nested', '/etc', 'C:/Users/test', 'nested/C:drive', 'nested\\other', 'trailing\n']) {
      expect(() => protocol.parseClientCommandRequest({ ...move, command: { ...move.command, params: { ...params, path } } })).toThrow();
      expect(() => protocol.parseClientCommandRequest({ ...remove, command: { ...remove.command, params: { ...remove.command.params, worktree: path } } })).toThrow();
    }
    const listed = { root: '.', entries: [{ path: '.', main: true }, { path: 'checkout', main: false }] };
    const created = { path: 'checkout', branch: 'topic', created: true };
    for (const [op, result] of [['host.worktrees.list', listed], ['host.worktrees.create', created]] as const) {
      const answer = { commands: [{ id, op, state: 'completed', outcome: { v: 1, re: id, outcome: 'accepted', result } }] };
      expect(protocol.parseClientCommandOutcomes(answer)).toEqual(answer);
    }
    const invalid = { commands: [{ id, op: 'host.worktrees.create', state: 'completed',
      outcome: { v: 1, re: id, outcome: 'accepted', result: { ...created, path: '/private/checkout' } } }] };
    expect(() => protocol.parseClientCommandOutcomes(invalid)).toThrow(protocol.ProtocolValidationError);
  });

  it('accepts a pending receipt and all command errors', () => {
    const accepted = { id, state: 'pending', expiresAt: 10 };
    expect(protocol.parseClientCommandAccepted(accepted)).toEqual(accepted);
    for (const fields of [{ state: 'completed' }, { expiresAt: -1 }, { id: hostId }]) {
      expect(() => protocol.parseClientCommandAccepted({ ...accepted, ...fields })).toThrow(protocol.ProtocolValidationError);
    }
    for (const code of ['unauthorized', 'forbidden', 'not_found', 'invalid_request', 'conflict', 'not_shared', 'host_offline',
      'unsupported_schema', 'unsupported_operation', 'limit_reached', 'rate_limited', 'unavailable']) {
      const error = { code, message: 'Command failed.' };
      expect(protocol.parseClientCommandError(error)).toEqual(error);
    }
    expect(() => protocol.parseClientCommandError({ code: 'unknown', message: 'Unknown' })).toThrow(protocol.ProtocolValidationError);
    expect(() => protocol.parseClientCommandError({ code: 'forbidden', message: 'two\nlines' })).toThrow(protocol.ProtocolValidationError);
  });

  it('validates the outcome batch limit, state, unique IDs and correlation', () => {
    const pending = { id, session: sessionId, op: 'prompt', state: 'pending' };
    const claimed = { id: commandId(1), op: 'sessions.create', state: 'claimed' };
    const completed = { ...pending, id: commandId(2), state: 'completed',
      outcome: { v: 1, re: commandId(2), outcome: 'accepted', result: { runId: 'r1' } } };
    const expired = { ...pending, id: commandId(3), state: 'expired', outcome: { v: 1, re: commandId(3), outcome: 'expired' } };
    const reply = { commands: [pending, claimed, completed, expired] };
    expect(protocol.parseClientCommandOutcomes(reply)).toEqual(reply);
    expect(protocol.parseClientCommandOutcomes({ commands: [{ ...pending, state: 'expired' }] })).toEqual({ commands: [{ ...pending, state: 'expired' }] });
    const commands = Array.from({ length: protocol.CLIENT_ROW_LIMITS.outcomes }, (_, index) => ({ ...pending, id: commandId(index) }));
    expect(protocol.parseClientCommandOutcomes({ commands })).toEqual({ commands });
    expect(() => protocol.parseClientCommandOutcomes({ commands: [...commands, { ...pending, id: commandId(commands.length) }] })).toThrow(protocol.ProtocolValidationError);
    for (const duplicate of [pending, { ...pending, id: id.toUpperCase() }]) {
      expect(() => protocol.parseClientCommandOutcomes({ commands: [pending, duplicate] })).toThrow(/Duplicate command/);
    }
    expect(() => protocol.parseClientCommandOutcomes({ commands: [{ ...pending, state: 'completed' }] })).toThrow(/must have an outcome/);
    expect(() => protocol.parseClientCommandOutcomes({ commands: [{ ...completed, outcome: { ...completed.outcome, re: id } }] })).toThrow(/reference its command ID/);
    for (const fields of [{ id: hostId }, { session: 'invalid' }, { op: 'rename' }, { state: 'rejected' },
      { outcome: { v: 2, re: completed.id, outcome: 'expired' } }]) {
      expect(() => protocol.parseClientCommandOutcomes({ commands: [{ ...completed, ...fields }] })).toThrow(protocol.ProtocolValidationError);
    }
  });

  it('uses the operation to retain accepted result fields and reject results for a different operation', () => {
    const outcome = { v: 1, re: id, outcome: 'accepted', result: { sessionId } };
    const command = { id, op: 'sessions.create', state: 'completed', outcome };
    expect(protocol.parseClientCommandOutcomes({ commands: [command] })).toEqual({ commands: [command] });
    const differentOp = { ...command, session: sessionId, op: 'prompt' };
    expect(() => protocol.parseClientCommandOutcomes({ commands: [differentOp] })).toThrow(protocol.ProtocolValidationError);
  });
});

describe('client API boundary exports', () => {
  it.each([
    ['ClientSignInStartRequest', protocol.ClientSignInStartRequestSchema, protocol.parseClientSignInStartRequest, startRequest],
    ['ClientSignInStartResponse', protocol.ClientSignInStartResponseSchema, protocol.parseClientSignInStartResponse, startResponse],
    ['ClientSignInPollRequest', protocol.ClientSignInPollRequestSchema, protocol.parseClientSignInPollRequest, pollRequest],
    ['ClientSignInGrant', protocol.ClientSignInGrantSchema, protocol.parseClientSignInGrant, grant],
    ['ClientSignInError', protocol.ClientSignInErrorSchema, protocol.parseClientSignInError, signInError],
    ['ClientTokenRefreshRequest', protocol.ClientTokenRefreshRequestSchema, protocol.parseClientTokenRefreshRequest, tokenRequest],
    ['ClientTokenResponse', protocol.ClientTokenResponseSchema, protocol.parseClientTokenResponse, tokenResponse],
    ['ClientTokenError', protocol.ClientTokenErrorSchema, protocol.parseClientTokenError, tokenError],
    ['ClientSignOutRequest', protocol.ClientSignOutRequestSchema, protocol.parseClientSignOutRequest, signOutRequest],
    ['ClientApiError', protocol.ClientApiErrorSchema, protocol.parseClientApiError, apiError],
    ['ClientSessionSummary', protocol.ClientSessionSummarySchema, protocol.parseClientSessionSummary, summary],
    ['ClientSessionsPage', protocol.ClientSessionsPageSchema, protocol.parseClientSessionsPage, sessionsPage],
    ['ClientDevice', protocol.ClientDeviceSchema, protocol.parseClientDevice, device],
    ['ClientDevicesPage', protocol.ClientDevicesPageSchema, protocol.parseClientDevicesPage, devicesPage],
  ] as const)('parses valid %s data and rejects malformed JSON', (_name, schema, parse, value) => {
    expect(protocol.parseSchema(schema, value)).toEqual(value);
    const additive = { ...value, futureField: true };
    expect(parse(additive)).toEqual(value);
    expect(additive).toHaveProperty('futureField', true);
    for (const invalid of [{}, null, [], 'invalid', { ...value, futureField: () => 'not JSON' }]) {
      expect(() => parse(invalid)).toThrow(protocol.ProtocolValidationError);
    }
  });
});

describe('client sign-in device flow', () => {
  it('accepts each client kind with or without machine registration', () => {
    for (const kind of ['tui', 'voice', 'desktop'] as const) {
      const request = { ...startRequest, client: { ...startRequest.client, kind } };
      expect(protocol.parseClientSignInStartRequest(request)).toEqual(request);
      const sharing = { ...request, machine: remoteStatus.registration };
      expect(protocol.parseClientSignInStartRequest(sharing)).toEqual(sharing);
    }
    for (const fields of [
      { protocol: 2 }, { device: { id: 'invalid', name: 'MacBook' } }, { device: { id: deviceId, name: '' } },
      { device: { id: deviceId, name: 'é'.repeat(65) } }, { client: { kind: 'acp', version: '1' } },
      { client: { kind: 'tui', version: '' } }, { client: { kind: 'tui', version: 'v'.repeat(129) } },
      { machine: null }, { machine: {} }, { machine: { ...remoteStatus.registration, installId: 'invalid' } },
      { machine: { ...remoteStatus.registration, name: 'é'.repeat(65) } }, { machine: { ...remoteStatus.registration, daemonVersion: '' } },
      { machine: { ...remoteStatus.registration, protocol: 2 } }, { machine: { ...remoteStatus.registration, rowSchemaVersion: -1 } },
    ]) expect(() => protocol.parseClientSignInStartRequest({ ...startRequest, ...fields })).toThrow();
    expect(protocol.parseClientSignInStartRequest({ ...startRequest, pairing: true })).toEqual(startRequest);
  });

  it('validates device and user codes and same-origin HTTP verification URIs', () => {
    expect(protocol.ClientSignInStartResponseSchema.properties.deviceCode).toBe(protocol.DeviceCodeSchema);
    expect(protocol.ClientSignInStartResponseSchema.properties.userCode).toBe(protocol.UserCodeSchema);
    expect(protocol.UserCodeSchema).toMatchObject({ pattern: protocol.CLIENT_SIGN_IN_USER_CODE_PATTERN });
    for (const interval of [1, 60]) {
      const response = { ...startResponse, interval, verificationUri: 'http://localhost:3000/start', verificationUriComplete: 'http://localhost:3000/approve?code=BCDF-GHJK' };
      expect(protocol.parseClientSignInStartResponse(response)).toEqual(response);
    }
    for (const fields of [
      { deviceCode: 'short' }, { deviceCode: 'd'.repeat(129) }, { deviceCode: 'd'.repeat(32) + '.' },
      { userCode: 'ABCD-EFGH' }, { userCode: 'bcdf-ghjk' }, { userCode: 'BCDFGHJK' },
      { interval: 0 }, { interval: 61 }, { interval: 1.5 }, { expiresAt: -1 }, { expiresAt: Number.MAX_SAFE_INTEGER + 1 },
      { verificationUri: '' }, { verificationUriComplete: '' }, { verificationUriComplete: 'https://other.example/connect' }, { verificationUriComplete: 'http://app.felan.ai/connect' },
      { verificationUriComplete: 'https://app.felan.ai:8443/connect' },
    ]) {
      const response = { ...startResponse, ...fields };
      expect(() => protocol.parseClientSignInStartResponse(response)).toThrow();
    }
    for (const field of ['verificationUri', 'verificationUriComplete']) {
      for (const uri of ['not a URL', '/connect', 'ftp://app.felan.ai/connect', 'https://user:password@app.felan.ai/connect', 'https://app.felan.ai/connect#code', 'https://app.felan.ai/' + 'x'.repeat(2048)]) {
        expect(() => protocol.parseClientSignInStartResponse({ ...startResponse, [field]: uri })).toThrow();
      }
    }
  });

  it('uses the sign-in device-code pattern when polling', () => {
    expect(protocol.ClientSignInPollRequestSchema.properties.deviceCode).toBe(protocol.DeviceCodeSchema);
    for (const deviceCode of ['d'.repeat(32), 'a_0-'.repeat(32)]) {
      expect(protocol.parseClientSignInPollRequest({ deviceCode })).toEqual({ deviceCode });
    }
    for (const deviceCode of ['', 'd'.repeat(31), 'd'.repeat(129), 'a'.repeat(32) + '!']) {
      expect(() => protocol.parseClientSignInPollRequest({ deviceCode })).toThrow();
    }
  });

  it('accepts optional identity details and a machine credential bound to a host and team', () => {
    const response = { ...grant, user: { id: userId, email: 'user@example.com', name: 'User' }, machine };
    expect(protocol.parseClientSignInGrant(response)).toEqual(response);
    for (const fields of [
      { user: { id: 'invalid' } }, { user: { id: userId, email: '' } }, { user: { id: userId, email: 'é'.repeat(161) } },
      { user: { id: userId, name: '' } }, { user: { id: userId, name: 'é'.repeat(129) } }, { device: { id: 'invalid' } },
      { machine: null }, { machine: { host: machine.host } }, { machine: { credential: machine.credential } },
      { machine: { ...machine, credential: '' } }, { machine: { ...machine, credential: 'test-token' } },
      { machine: { ...machine, credential: 'fln_pat_' + 'a'.repeat(505) } },
      { machine: { ...machine, host: { id: 'invalid', teamId } } }, { machine: { ...machine, host: { id: hostId, teamId: 'invalid' } } },
    ]) expect(() => protocol.parseClientSignInGrant({ ...grant, ...fields })).toThrow();
    expect(protocol.parseClientSignInGrant({
      ...response, machine: { ...machine, extra: true, host: { ...machine.host, userId } }, pairing: { grant: 'old-grant', teamId, expiresAt: 1 },
    })).toEqual(response);
  });
});

describe('client tokens', () => {
  it('bounds refresh tokens in refresh and sign-out requests', () => {
    for (const parse of [protocol.parseClientTokenRefreshRequest, protocol.parseClientSignOutRequest]) {
      expect(parse({ refreshToken: 'é'.repeat(256) })).toEqual({ refreshToken: 'é'.repeat(256) });
      for (const refreshToken of ['', 'x'.repeat(513), 'é'.repeat(257), null]) {
        expect(() => parse({ refreshToken })).toThrow();
      }
    }
  });

  it('applies the same token bounds to grants and refreshed tokens', () => {
    for (const parse of [protocol.parseClientSignInGrant, protocol.parseClientTokenResponse]) {
      expect(parse({ ...grant, accessToken: 'é'.repeat(4096), refreshToken: 'x'.repeat(512), expiresAt: 0 })).toMatchObject({ expiresAt: 0 });
      for (const fields of [
        { accessToken: '' }, { accessToken: 'x'.repeat(8193) }, { accessToken: 'é'.repeat(4097) },
        { refreshToken: '' }, { refreshToken: 'é'.repeat(257) }, { expiresAt: -1 }, { expiresAt: 1.5 }, { expiresAt: Number.MAX_SAFE_INTEGER + 1 },
      ]) expect(() => parse({ ...grant, ...fields })).toThrow();
    }
  });
});

describe('client API errors', () => {
  it('includes optional supported protocol and row schema versions in sign-in errors', () => {
    expect(protocol.CLIENT_SIGN_IN_ERROR_CODES).toEqual(['authorization_pending', 'slow_down', 'access_denied', 'expired_token', 'unsupported_schema', 'rate_limited']);
    const error = { code: 'unsupported_schema', message: 'Update required.' };
    const supported = { protocol: [1], rowSchemaVersion: [1, 2] };
    expect(protocol.parseClientSignInError({ ...error, supported })).toEqual({ ...error, supported });
    for (const invalid of [{}, { protocol: [1] }, { protocol: [-1], rowSchemaVersion: [1] },
      { protocol: [1], rowSchemaVersion: [1.5] }]) {
      expect(() => protocol.parseClientSignInError({ ...error, supported: invalid })).toThrow(protocol.ProtocolValidationError);
    }
  });
  it.each([
    [protocol.parseClientSignInError, ['authorization_pending', 'slow_down', 'access_denied', 'expired_token', 'unsupported_schema', 'rate_limited']],
    [protocol.parseClientTokenError, ['invalid_grant', 'rate_limited']],
    [protocol.parseClientApiError, ['unauthorized', 'forbidden', 'not_found', 'invalid_request', 'rate_limited', 'unavailable']],
  ] as const)('accepts only declared codes and bounded diagnostic text for %s', (parse, codes) => {
    for (const code of codes) {
      expect(parse({ code, message: '' })).toEqual({ code, message: '' });
      expect(parse({ code, message: 'é'.repeat(2048) }).message).toHaveLength(2048);
    }
    expect(() => parse({ code: 'future_error', message: 'Unknown.' })).toThrow();
    for (const message of ['x'.repeat(4097), 'é'.repeat(2049), 'line\nbreak', '\u0000', 1]) {
      expect(() => parse({ code: codes[0], message })).toThrow();
    }
  });
});

describe('client sessions query', () => {
  it('defaults the limit and normalizes decimal strings without mutating input', () => {
    const expected: protocol.ClientSessionsQuery = { limit: protocol.LIMITS.pageEntries };
    expect(protocol.parseClientSessionsQuery({})).toEqual(expected);
    expect(protocol.parseSchema(protocol.ClientSessionsQuerySchema, expected)).toEqual(expected);
    for (const limit of [1, protocol.LIMITS.pageEntries, '1', String(protocol.LIMITS.pageEntries), '0001']) {
      const query = { limit, cursor: 'opaque+/=cursor' };
      expect(protocol.parseClientSessionsQuery(query)).toEqual({ ...query, limit: Number(limit) });
      expect(query.limit).toBe(limit);
    }
    expectTypeOf(protocol.parseClientSessionsQuery({})).toEqualTypeOf<protocol.ClientSessionsQuery>();
  });

  it('rejects invalid limits rather than coercing arbitrary input', () => {
    for (const limit of [0, -1, 1.5, protocol.LIMITS.pageEntries + 1, Number.MAX_SAFE_INTEGER + 1, NaN, Infinity, true, null, [], {}, '', '0', String(protocol.LIMITS.pageEntries + 1), '1.0', '1e2', '0x10', '+1', '-1', ' 1', '1 ', '1\n', '١', '9'.repeat(512)]) {
      expect(() => protocol.parseClientSessionsQuery({ limit })).toThrow(protocol.ProtocolValidationError);
    }
    expect(() => protocol.parseClientSessionsQuery({ cursor: '' })).toThrow();
    expect(() => protocol.parseClientSessionsQuery({ cursor: 'é'.repeat(513) })).toThrow();
    const cursor = 'é'.repeat(512);
    expect(protocol.parseClientSessionsQuery({ cursor })).toEqual({ limit: protocol.LIMITS.pageEntries, cursor });
  });
});

describe('client session summaries and pages', () => {
  it('accepts each host kind, state and run state with optional activity', () => {
    for (const kind of ['workstation', 'cloud'] as const) {
      for (const state of ['open', 'closed'] as const) {
        for (const runState of ['idle', 'running', 'waiting', 'cancelling', 'interrupted'] as const) {
          const value = { ...summary, host: { ...summary.host, kind }, state, runState, title: '', directory: '', lastActivity: 0 };
          expect(protocol.parseClientSessionSummary(value)).toEqual(value);
        }
      }
    }
    for (const fields of [
      { session: 'invalid' }, { host: { ...summary.host, id: 'invalid' } }, { host: { ...summary.host, teamId: 'invalid' } },
      { host: { ...summary.host, name: '' } }, { host: { ...summary.host, name: 'é'.repeat(65) } }, { host: { ...summary.host, kind: 'server' } },
      { title: 'é'.repeat(513) }, { directory: 'é'.repeat(129) }, { state: 'deleted' }, { runState: 'stopped' },
      { updatedAt: -1 }, { updatedAt: Number.MAX_SAFE_INTEGER + 1 }, { lastActivity: 1.5 }, { lastActivity: -1 },
    ]) expect(() => protocol.parseClientSessionSummary({ ...summary, ...fields })).toThrow();
  });

  it('enforces page and cursor limits with case-insensitive UUID uniqueness', () => {
    expect(protocol.parseClientSessionsPage({ sessions: [] })).toEqual({ sessions: [] });
    const sessions = Array.from({ length: protocol.LIMITS.pageEntries }, (_, index) => ({ ...summary, session: uuid(index) }));
    const page = { sessions, cursor: 'é'.repeat(512) };
    expect(protocol.parseClientSessionsPage(page)).toEqual(page);
    expect(() => protocol.parseClientSessionsPage({ sessions: [...sessions, { ...summary, session: uuid(sessions.length) }] })).toThrow();
    for (const session of [summary.session, summary.session.toUpperCase()]) {
      expect(() => protocol.parseClientSessionsPage({ sessions: [summary, { ...summary, session, title: 'Different title' }] })).toThrow(/Duplicate client session/);
    }
    for (const cursor of ['', 'x'.repeat(1025), 'é'.repeat(513)]) {
      expect(() => protocol.parseClientSessionsPage({ ...sessionsPage, cursor })).toThrow();
    }
    expect(() => protocol.parseClientSessionsPage({ sessions: [{ ...summary, updatedAt: -1 }] })).toThrow();
  });
});

describe('client devices', () => {
  it('requires a sign-in or a pairing and accepts both', () => {
    const { signIn: _, ...unpaired } = device;
    for (const value of [device, { ...unpaired, pairing }, { ...device, pairing }]) {
      expect(protocol.parseClientDevice(value)).toEqual(value);
      expect(protocol.parseClientDevicesPage({ devices: [value] })).toEqual({ devices: [value] });
    }
    expect(() => protocol.parseClientDevice(unpaired)).toThrow(/sign-in or pairing/);
    expect(() => protocol.parseClientDevicesPage({ devices: [unpaired] })).toThrow(/sign-in or pairing/);
    for (const client of ['tui', 'voice', 'desktop'] as const) {
      const value = { ...device, signIn: { client, createdAt: 0, lastUsedAt: Number.MAX_SAFE_INTEGER } };
      expect(protocol.parseClientDevice(value)).toEqual(value);
    }
    for (const fields of [
      { id: 'invalid' }, { name: '' }, { name: 'é'.repeat(65) }, { current: 'true' }, { signIn: {} }, { pairing: {} },
      { signIn: { client: 'acp', createdAt: 0 } }, { signIn: { client: 'tui', createdAt: -1 } }, { signIn: { client: 'tui', createdAt: 0, lastUsedAt: 1.5 } },
      { pairing: { ...pairing, host: { ...pairing.host, id: 'invalid' } } }, { pairing: { ...pairing, host: { ...pairing.host, teamId: 'invalid' } } },
      { pairing: { ...pairing, host: { ...pairing.host, name: '' } } }, { pairing: { ...pairing, pairedAt: -1 } },
    ]) expect(() => protocol.parseClientDevice({ ...device, ...fields })).toThrow();
  });

  it('bounds device pages and rejects duplicate UUIDs even if their spelling differs', () => {
    expect(protocol.parseClientDevicesPage({ devices: [] })).toEqual({ devices: [] });
    const devices = Array.from({ length: 256 }, (_, index) => ({ ...device, id: uuid(index) }));
    expect(protocol.parseClientDevicesPage({ devices }).devices).toHaveLength(256);
    expect(() => protocol.parseClientDevicesPage({ devices: [...devices, { ...device, id: uuid(256) }] })).toThrow();
    for (const id of [device.id, device.id.toUpperCase()]) {
      expect(() => protocol.parseClientDevicesPage({ devices: [device, { ...device, id, current: false }] })).toThrow(/Duplicate client device/);
    }
  });
});

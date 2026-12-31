import { Type, type Static } from 'typebox';
import { parseOperationResult } from './envelopes.js';
import { LIMITS, PROTOCOL_VERSION, ProtocolValidationError, ROW_SCHEMA_VERSION } from './limits.js';
import { CounterSchema, DiagnosticTextSchema, enumOf, parseSchema, text } from './schema.js';
import { HostTokenRequestSchema } from './host-token-request.js';
import {
  ClientRemoteCommandSchema, HostCapabilitiesSchema, HostTokenResponseSchema, PublishedGitSchema, PublishedSessionSchema, RemoteCommandOutcomeSchema, RemoteOperationSchema, RemoteWorktreeResultSchemas,
  parsePublishedSession, parseRemoteCommand, parseRemoteCommandOutcome,
} from './publication.js';
import { MachineCredentialSchema } from './remote.js';
import { UUID_V7_PATTERN } from './request-id.js';
import { ClientStoredRowSchema, StoredSequenceSchema, validateStoredRows } from './stored-rows.js';
import { WorkspaceStreamConnectionSchema } from './workspace-stream.js';

export const CLIENT_API_PATHS = Object.freeze({
  signInStart: '/api/v1/clients/sign-ins',
  signInPoll: '/api/v1/clients/sign-ins/poll',
  token: '/api/v1/clients/tokens',
  databaseToken: '/api/v1/clients/database-tokens',
  signOut: '/api/v1/clients/sign-out',
  sessions: '/api/v1/me/sessions',
  sessionArchive: '/api/v1/me/sessions/{id}/archive',
  commands: '/api/v1/me/commands',
  devices: '/api/v1/me/devices',
  device: '/api/v1/me/devices/{id}',
});

export const CLIENT_DATABASE_FUNCTIONS = Object.freeze({
  open: 'client_open_session', rowsAfter: 'client_session_rows_after',
  rowsBefore: 'client_session_rows_before', outcomes: 'client_command_outcomes',
});

export type ClientDatabaseFunctionArgs = {
  [CLIENT_DATABASE_FUNCTIONS.open]: { p_session: string; p_limit: number };
  [CLIENT_DATABASE_FUNCTIONS.rowsAfter]: { p_session: string; p_after: number; p_limit: number };
  [CLIENT_DATABASE_FUNCTIONS.rowsBefore]: { p_session: string; p_before: number; p_limit: number };
  [CLIENT_DATABASE_FUNCTIONS.outcomes]: { p_ids: string[] };
};

export const CLIENT_ROW_LIMITS = Object.freeze({ open: 50, after: 500, before: 200, outcomes: 64 });

// RFC 8628-style user codes: consonants only, so codes are easy to read aloud and cannot spell words.
export const CLIENT_SIGN_IN_USER_CODE_PATTERN = '^[BCDFGHJKLMNPQRSTVWXZ]{4}-[BCDFGHJKLMNPQRSTVWXZ]{4}$';
export const CLIENT_SIGN_IN_ERROR_CODES = ['authorization_pending', 'slow_down', 'access_denied', 'expired_token', 'unsupported_schema', 'rate_limited'] as const;
export const DeviceCodeSchema = Type.String({ pattern: '^[A-Za-z0-9_-]{32,128}$' });
export const UserCodeSchema = Type.String({ pattern: CLIENT_SIGN_IN_USER_CODE_PATTERN });

const UuidSchema = Type.String({ minLength: 36, maxLength: 36, pattern: '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' });
const SignInClientKindSchema = enumOf(['tui', 'voice', 'desktop'] as const);
const RefreshTokenSchema = text(512, 1);
const ClientCursorSchema = text(1024, 1);
const ClientSessionsLimitSchema = Type.Integer({ minimum: 1, maximum: LIMITS.pageEntries });
const ClientArchiveQuerySchema = Type.Object({
  before: StoredSequenceSchema, limit: Type.Integer({ minimum: 1, maximum: CLIENT_ROW_LIMITS.before }),
});

export function clientDevicePath(id: string): string {
  return CLIENT_API_PATHS.device.replace('{id}', parseSchema(UuidSchema, id));
}

export function clientSessionArchivePath(session: string, query: { before: number; limit: number }): string {
  const path = CLIENT_API_PATHS.sessionArchive.replace('{id}', parseSchema(UuidSchema, session));
  const { before, limit } = parseSchema(ClientArchiveQuerySchema, query);
  return `${path}?before=${before}&limit=${limit}`;
}

export const ClientSignInStartRequestSchema = Type.Object({
  protocol: Type.Literal(PROTOCOL_VERSION), device: Type.Object({ id: UuidSchema, name: text(128, 1) }),
  client: Type.Object({ kind: SignInClientKindSchema, version: text(128, 1) }),
  machine: Type.Optional(HostTokenRequestSchema),
});
export const ClientSignInStartResponseSchema = Type.Object({
  deviceCode: DeviceCodeSchema, userCode: UserCodeSchema,
  verificationUri: text(2048, 1), verificationUriComplete: text(2048, 1),
  interval: Type.Integer({ minimum: 1, maximum: 60 }), expiresAt: CounterSchema,
});
export const ClientSignInPollRequestSchema = Type.Object({ deviceCode: DeviceCodeSchema });
export const ClientTokenRefreshRequestSchema = Type.Object({ refreshToken: RefreshTokenSchema });
export const ClientTokenResponseSchema = Type.Object({
  accessToken: text(8192, 1), expiresAt: CounterSchema, refreshToken: RefreshTokenSchema,
});
export const ClientSignInGrantSchema = Type.Object({
  ...ClientTokenResponseSchema.properties,
  user: Type.Object({ id: UuidSchema, email: Type.Optional(text(320, 1)), name: Type.Optional(text(256, 1)) }),
  device: Type.Object({ id: UuidSchema }),
  machine: Type.Optional(Type.Object({
    credential: MachineCredentialSchema, host: Type.Object({ id: UuidSchema, teamId: UuidSchema }),
  })),
});
export const ClientSignInErrorSchema = Type.Object({
  code: enumOf(CLIENT_SIGN_IN_ERROR_CODES), message: DiagnosticTextSchema,
  supported: Type.Optional(Type.Object({ protocol: Type.Array(CounterSchema), rowSchemaVersion: Type.Array(CounterSchema) })),
});
export const ClientTokenErrorSchema = Type.Object({ code: enumOf(['invalid_grant', 'rate_limited'] as const), message: DiagnosticTextSchema });
export const ClientSignOutRequestSchema = Type.Object({ refreshToken: RefreshTokenSchema });
export const ClientApiErrorSchema = Type.Object({
  code: enumOf(['unauthorized', 'forbidden', 'not_found', 'invalid_request', 'rate_limited', 'unavailable'] as const), message: DiagnosticTextSchema,
});

export const ClientSessionsQuerySchema = Type.Object({ limit: ClientSessionsLimitSchema, cursor: Type.Optional(ClientCursorSchema) });
const ClientSessionsQueryInputSchema = Type.Object({
  limit: Type.Optional(Type.Union([ClientSessionsLimitSchema, Type.String({ pattern: '^[0-9]+(?![\\s\\S])' })])),
  cursor: Type.Optional(ClientCursorSchema),
});
export const ClientSessionSummarySchema = Type.Object({
  session: UuidSchema,
  host: Type.Object({ id: UuidSchema, name: text(128, 1), kind: enumOf(['workstation', 'cloud'] as const), teamId: UuidSchema }),
  title: text(1024), directory: text(256), state: enumOf(['open', 'closed'] as const),
  runState: enumOf(['idle', 'running', 'waiting', 'cancelling', 'interrupted'] as const),
  lastActivity: Type.Optional(CounterSchema), updatedAt: CounterSchema, git: Type.Optional(PublishedGitSchema),
});
export const ClientSessionsPageSchema = Type.Object({
  sessions: Type.Array(ClientSessionSummarySchema, { maxItems: LIMITS.pageEntries }), cursor: Type.Optional(ClientCursorSchema),
});
export const ClientDeviceSchema = Type.Object({
  id: UuidSchema, name: text(128, 1), current: Type.Boolean(),
  signIn: Type.Optional(Type.Object({ client: SignInClientKindSchema, createdAt: CounterSchema, lastUsedAt: Type.Optional(CounterSchema) })),
  pairing: Type.Optional(Type.Object({
    host: Type.Object({ id: UuidSchema, name: text(128, 1), teamId: UuidSchema }), pairedAt: CounterSchema,
  })),
});
export const ClientDevicesPageSchema = Type.Object({ devices: Type.Array(ClientDeviceSchema, { maxItems: 256 }) });

export const ClientDatabaseTokenRequestSchema = Type.Object({ protocol: Type.Literal(PROTOCOL_VERSION) });
export const ClientDatabaseTokenResponseSchema = Type.Object({
  token: text(8192, 1), expiresAt: CounterSchema, refreshAt: CounterSchema,
  user: Type.Object({ id: UuidSchema }), supabase: HostTokenResponseSchema.properties.supabase,
});

const { schemaVersion: _, ...storedSession } = PublishedSessionSchema.properties;
export const ClientStoredChildSchema = Type.Object({
  session: UuidSchema, title: storedSession.title, state: storedSession.state, runState: storedSession.runState, updatedAt: CounterSchema,
});
export const ClientStoredSessionSchema = Type.Object({
  ...storedSession, lastSeq: CounterSchema, updatedAt: CounterSchema,
  children: Type.Optional(Type.Array(ClientStoredChildSchema, { maxItems: LIMITS.pageEntries })),
});
export const ClientStoredHostSchema = Type.Object({
  ...ClientSessionSummarySchema.properties.host.properties,
  status: enumOf(['online', 'offline', 'revoked', 'needs_update'] as const),
  capabilities: HostCapabilitiesSchema, daemonVersion: Type.Optional(text(128, 1)),
});

const rowPage = (maxItems: number) => ({ rows: Type.Array(ClientStoredRowSchema, { maxItems }), more: Type.Boolean() });
const StoredSnapshotSchema = Type.Object({
  seq: CounterSchema, rulesVersion: StoredSequenceSchema, rows: Type.Array(ClientStoredRowSchema),
});
export const ClientOpenSessionSchema = Type.Object({
  session: ClientStoredSessionSchema, host: ClientStoredHostSchema,
  snapshot: Type.Optional(StoredSnapshotSchema), partialSnapshot: Type.Optional(StoredSnapshotSchema),
  page: Type.Object(rowPage(CLIENT_ROW_LIMITS.open)),
});
export const ClientRowsAfterSchema = Type.Object({
  session: ClientStoredSessionSchema, host: ClientStoredHostSchema, ...rowPage(CLIENT_ROW_LIMITS.after),
});
export const ClientRowsBeforeSchema = Type.Object({ ...rowPage(CLIENT_ROW_LIMITS.before), archived: Type.Boolean() });
export const ClientSessionArchiveSchema = Type.Object(rowPage(CLIENT_ROW_LIMITS.before));

const ClientCommandIdSchema = Type.String({ ...UuidSchema, pattern: UUID_V7_PATTERN });
export const ClientCommandRequestSchema = Type.Object({
  id: ClientCommandIdSchema, host: Type.Optional(UuidSchema), command: ClientRemoteCommandSchema,
});
export const ClientCommandAcceptedSchema = Type.Object({
  id: ClientCommandIdSchema, state: Type.Literal('pending'), expiresAt: CounterSchema,
  stream: Type.Optional(WorkspaceStreamConnectionSchema),
});
export const ClientCommandErrorSchema = Type.Object({
  code: enumOf(['unauthorized', 'forbidden', 'not_found', 'invalid_request', 'conflict', 'not_shared', 'host_offline',
    'unsupported_schema', 'unsupported_operation', 'limit_reached', 'rate_limited', 'unavailable'] as const), message: DiagnosticTextSchema,
});
export const ClientCommandOutcomesSchema = Type.Object({
  commands: Type.Array(Type.Object({
    id: ClientCommandIdSchema, session: Type.Optional(UuidSchema), op: RemoteOperationSchema,
    state: enumOf(['pending', 'claimed', 'completed', 'expired'] as const), outcome: Type.Optional(RemoteCommandOutcomeSchema),
  }), { maxItems: CLIENT_ROW_LIMITS.outcomes }),
});

export type ClientSignInStartRequest = Static<typeof ClientSignInStartRequestSchema>;
export type ClientSignInStartResponse = Static<typeof ClientSignInStartResponseSchema>;
export type ClientSignInPollRequest = Static<typeof ClientSignInPollRequestSchema>;
export type ClientSignInGrant = Static<typeof ClientSignInGrantSchema>;
export type ClientSignInError = Static<typeof ClientSignInErrorSchema>;
export type ClientTokenRefreshRequest = Static<typeof ClientTokenRefreshRequestSchema>;
export type ClientTokenResponse = Static<typeof ClientTokenResponseSchema>;
export type ClientTokenError = Static<typeof ClientTokenErrorSchema>;
export type ClientSignOutRequest = Static<typeof ClientSignOutRequestSchema>;
export type ClientApiError = Static<typeof ClientApiErrorSchema>;
export type ClientSessionsQuery = Static<typeof ClientSessionsQuerySchema>;
export type ClientSessionSummary = Static<typeof ClientSessionSummarySchema>;
export type ClientSessionsPage = Static<typeof ClientSessionsPageSchema>;
export type ClientDevice = Static<typeof ClientDeviceSchema>;
export type ClientDevicesPage = Static<typeof ClientDevicesPageSchema>;
export type ClientDatabaseTokenRequest = Static<typeof ClientDatabaseTokenRequestSchema>;
export type ClientDatabaseTokenResponse = Static<typeof ClientDatabaseTokenResponseSchema>;
export type ClientStoredChild = Static<typeof ClientStoredChildSchema>;
export type ClientStoredSession = Static<typeof ClientStoredSessionSchema>;
export type ClientStoredHost = Static<typeof ClientStoredHostSchema>;
export type ClientOpenSession = Static<typeof ClientOpenSessionSchema>;
export type ClientRowsAfter = Static<typeof ClientRowsAfterSchema>;
export type ClientRowsBefore = Static<typeof ClientRowsBeforeSchema>;
export type ClientSessionArchive = Static<typeof ClientSessionArchiveSchema>;
export type ClientCommandRequest = Static<typeof ClientCommandRequestSchema>;
export type ClientCommandAccepted = Static<typeof ClientCommandAcceptedSchema>;
export type ClientCommandError = Static<typeof ClientCommandErrorSchema>;
export type ClientCommandOutcomes = Static<typeof ClientCommandOutcomesSchema>;

export function parseClientSignInStartRequest(value: unknown): ClientSignInStartRequest {
  return parseSchema(ClientSignInStartRequestSchema, value);
}

function validateVerificationUri(value: string): void {
  let url: URL;
  try { url = new URL(value); } catch { throw new ProtocolValidationError('invalid_request', 'Invalid verification URI'); }
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.hash) {
    throw new ProtocolValidationError('invalid_request', 'Invalid verification URI');
  }
}

export function parseClientSignInStartResponse(value: unknown): ClientSignInStartResponse {
  const response = parseSchema(ClientSignInStartResponseSchema, value);
  validateVerificationUri(response.verificationUri);
  validateVerificationUri(response.verificationUriComplete);
  if (new URL(response.verificationUri).origin !== new URL(response.verificationUriComplete).origin) {
    throw new ProtocolValidationError('invalid_request', 'Verification URIs must share an origin');
  }
  return response;
}

export function parseClientSignInPollRequest(value: unknown): ClientSignInPollRequest {
  return parseSchema(ClientSignInPollRequestSchema, value);
}

export function parseClientSignInGrant(value: unknown): ClientSignInGrant {
  return parseSchema(ClientSignInGrantSchema, value);
}

export function parseClientSignInError(value: unknown): ClientSignInError {
  return parseSchema(ClientSignInErrorSchema, value);
}

export function parseClientTokenRefreshRequest(value: unknown): ClientTokenRefreshRequest {
  return parseSchema(ClientTokenRefreshRequestSchema, value);
}

export function parseClientTokenResponse(value: unknown): ClientTokenResponse {
  return parseSchema(ClientTokenResponseSchema, value);
}

export function parseClientTokenError(value: unknown): ClientTokenError {
  return parseSchema(ClientTokenErrorSchema, value);
}

export function parseClientSignOutRequest(value: unknown): ClientSignOutRequest {
  return parseSchema(ClientSignOutRequestSchema, value);
}

export function parseClientApiError(value: unknown): ClientApiError {
  return parseSchema(ClientApiErrorSchema, value);
}

export function parseClientSessionsQuery(value: { limit?: unknown; cursor?: unknown }): ClientSessionsQuery {
  const query = parseSchema(ClientSessionsQueryInputSchema, value);
  return parseSchema(ClientSessionsQuerySchema, {
    ...query, limit: query.limit === undefined ? LIMITS.pageEntries : Number(query.limit),
  });
}

export function parseClientSessionSummary(value: unknown): ClientSessionSummary {
  return parseSchema(ClientSessionSummarySchema, value);
}

export function parseClientSessionsPage(value: unknown): ClientSessionsPage {
  const page = parseSchema(ClientSessionsPageSchema, value);
  if (new Set(page.sessions.map(session => session.session.toLowerCase())).size !== page.sessions.length) {
    throw new ProtocolValidationError('invalid_request', 'Duplicate client session');
  }
  return page;
}

function validateClientDevice(device: ClientDevice): void {
  if (!device.signIn && !device.pairing) throw new ProtocolValidationError('invalid_request', 'Client device must have a sign-in or pairing');
}

export function parseClientDevice(value: unknown): ClientDevice {
  const device = parseSchema(ClientDeviceSchema, value);
  validateClientDevice(device);
  return device;
}

export function parseClientDevicesPage(value: unknown): ClientDevicesPage {
  const page = parseSchema(ClientDevicesPageSchema, value);
  if (new Set(page.devices.map(device => device.id.toLowerCase())).size !== page.devices.length) {
    throw new ProtocolValidationError('invalid_request', 'Duplicate client device');
  }
  for (const device of page.devices) validateClientDevice(device);
  return page;
}

export function parseClientDatabaseTokenRequest(value: unknown): ClientDatabaseTokenRequest {
  return parseSchema(ClientDatabaseTokenRequestSchema, value);
}

export function parseClientDatabaseTokenResponse(value: unknown): ClientDatabaseTokenResponse {
  const response = parseSchema(ClientDatabaseTokenResponseSchema, value);
  if (response.refreshAt > response.expiresAt) throw new ProtocolValidationError('invalid_request', 'Token refresh is after expiry');
  const authority = /^https?:\/\/([^/?#\\\s\u0000-\u001f\u007f]+)(?=[/?#]|$)/i.exec(response.supabase.url)?.[1];
  if (!authority || authority.includes('@') || !URL.canParse(response.supabase.url)) {
    throw new ProtocolValidationError('invalid_request', 'Invalid database URL');
  }
  return response;
}

function validateStoredSession(session: ClientStoredSession): void {
  const { children, ...published } = session;
  parsePublishedSession({ ...published, schemaVersion: ROW_SCHEMA_VERSION });
  if (!children) return;
  const parent = session.session.toLowerCase();
  const ids = new Set<string>();
  for (const child of children) {
    const id = child.session.toLowerCase();
    if (id === parent) throw new ProtocolValidationError('invalid_request', 'Session cannot list itself as a child');
    if (ids.has(id)) throw new ProtocolValidationError('invalid_request', 'Duplicate child session');
    ids.add(id);
  }
}

export function parseClientStoredChild(value: unknown): ClientStoredChild {
  return parseSchema(ClientStoredChildSchema, value);
}

export function parseClientStoredSession(value: unknown): ClientStoredSession {
  const session = parseSchema(ClientStoredSessionSchema, value);
  validateStoredSession(session);
  return session;
}

export function parseClientStoredHost(value: unknown): ClientStoredHost {
  return parseSchema(ClientStoredHostSchema, value);
}

export function parseClientOpenSession(value: unknown): ClientOpenSession {
  const reply = parseSchema(ClientOpenSessionSchema, value);
  const { session, lastSeq } = reply.session;
  validateStoredSession(reply.session);
  validateStoredRows(reply.page.rows, { session });
  if (reply.page.rows.length > 0 && reply.page.rows.at(-1)!.seq !== lastSeq) throw new ProtocolValidationError('invalid_request', 'Open page must end at the newest row');
  for (const snapshot of [reply.snapshot, reply.partialSnapshot]) {
    if (!snapshot) continue;
    const { rows, seq } = snapshot;
    if (seq > lastSeq) throw new ProtocolValidationError('invalid_request', 'Snapshot is ahead of the session');
    validateStoredRows(rows, { session, allowGaps: true });
    if ((rows.at(-1)?.seq ?? 0) > seq) throw new ProtocolValidationError('invalid_request', 'Stored row is ahead of the snapshot');
  }
  return reply;
}

export function parseClientRowsAfter(value: unknown, session: string, position: number): ClientRowsAfter {
  const expected = parseSchema(UuidSchema, session);
  const after = parseSchema(CounterSchema, position);
  const reply = parseSchema(ClientRowsAfterSchema, value);
  validateStoredSession(reply.session);
  if (reply.session.session.toLowerCase() !== expected.toLowerCase()) {
    throw new ProtocolValidationError('invalid_request', 'Rows-after reply belongs to another session');
  }
  validateStoredRows(reply.rows, { session: expected });
  if (reply.rows.length > 0 && reply.rows[0]!.seq !== after + 1) {
    throw new ProtocolValidationError('invalid_request', 'Rows-after reply does not start after the position');
  }
  return reply;
}

function validateRowsBefore(rows: ClientRowsBefore['rows'], session: string, position: number): void {
  const expected = parseSchema(UuidSchema, session);
  const before = parseSchema(StoredSequenceSchema, position);
  validateStoredRows(rows, { session: expected });
  if ((rows.at(-1)?.seq ?? 0) >= before) throw new ProtocolValidationError('invalid_request', 'Rows-before reply must end below the position');
}

export function parseClientRowsBefore(value: unknown, session: string, position: number): ClientRowsBefore {
  const reply = parseSchema(ClientRowsBeforeSchema, value);
  validateRowsBefore(reply.rows, session, position);
  return reply;
}

export function parseClientSessionArchive(value: unknown, session: string, position: number): ClientSessionArchive {
  const reply = parseSchema(ClientSessionArchiveSchema, value);
  validateRowsBefore(reply.rows, session, position);
  return reply;
}

export function parseClientCommandRequest(value: unknown): ClientCommandRequest {
  const request = parseSchema(ClientCommandRequestSchema, value);
  parseRemoteCommand(request.command);
  if (('session' in request.command) === (request.host !== undefined)) {
    throw new ProtocolValidationError('invalid_request', 'Host is required only for commands without a session');
  }
  return request;
}

export function parseClientCommandAccepted(value: unknown): ClientCommandAccepted {
  return parseSchema(ClientCommandAcceptedSchema, value);
}

export function parseClientCommandError(value: unknown): ClientCommandError {
  return parseSchema(ClientCommandErrorSchema, value);
}

export function parseClientCommandOutcomes(value: unknown): ClientCommandOutcomes {
  const reply = parseSchema(ClientCommandOutcomesSchema, value);
  const ids = new Set<string>();
  for (const [index, command] of reply.commands.entries()) {
    const key = command.id.toLowerCase();
    if (ids.has(key)) throw new ProtocolValidationError('invalid_request', 'Duplicate command outcome ID');
    ids.add(key);
    if (command.state === 'completed' && !command.outcome) throw new ProtocolValidationError('invalid_request', 'Completed command must have an outcome');
    if (command.outcome && command.outcome.re !== command.id) throw new ProtocolValidationError('invalid_request', 'Outcome must reference its command ID');
    // The generic response union can normalize a nonempty result using an empty result schema.
    const outcome = (value as ClientCommandOutcomes).commands[index]!.outcome;
    if (outcome?.outcome === 'accepted' && command.outcome?.outcome === 'accepted') {
      command.outcome.result = command.op === 'host.worktrees.list' || command.op === 'host.worktrees.create'
        ? parseSchema(RemoteWorktreeResultSchemas[command.op], outcome.result) : parseOperationResult(command.op, outcome.result);
      if (command.op === 'workspace.open') parseRemoteCommandOutcome(command.outcome);
    }
  }
  return reply;
}

import { Type, type Static } from 'typebox';
import { LIMITS, PROTOCOL_VERSION, ProtocolValidationError } from './limits.js';
import { CounterSchema, DiagnosticTextSchema, enumOf, parseSchema, text } from './schema.js';
import { DeviceCodeSchema, HOST_PAIRING_ERROR_CODES, HostPairingStartResponseSchema, UserCodeSchema, parseHostPairingStartResponse } from './publication.js';

export const CLIENT_API_PATHS = Object.freeze({
  signInStart: '/api/v1/clients/sign-ins',
  signInPoll: '/api/v1/clients/sign-ins/poll',
  token: '/api/v1/clients/tokens',
  signOut: '/api/v1/clients/sign-out',
  sessions: '/api/v1/me/sessions',
  devices: '/api/v1/me/devices',
  device: '/api/v1/me/devices/{id}',
  pairingApprove: '/api/v1/hosts/pairings/approve',
});

const UuidSchema = Type.String({ minLength: 36, maxLength: 36, pattern: '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' });
const SignInClientKindSchema = enumOf(['tui', 'voice', 'desktop'] as const);
const RefreshTokenSchema = text(512, 1);
const ClientCursorSchema = text(1024, 1);
const ClientSessionsLimitSchema = Type.Integer({ minimum: 1, maximum: LIMITS.pageEntries });

export function clientDevicePath(id: string): string {
  return CLIENT_API_PATHS.device.replace('{id}', parseSchema(UuidSchema, id));
}

export const ClientSignInStartRequestSchema = Type.Object({
  protocol: Type.Literal(PROTOCOL_VERSION), device: Type.Object({ id: UuidSchema, name: text(128, 1) }),
  client: Type.Object({ kind: SignInClientKindSchema, version: text(128, 1) }), pairing: Type.Boolean(),
});
export const ClientSignInStartResponseSchema = HostPairingStartResponseSchema;
export const ClientSignInPollRequestSchema = Type.Object({ deviceCode: DeviceCodeSchema });
export const ClientTokenRefreshRequestSchema = Type.Object({ refreshToken: RefreshTokenSchema });
export const ClientTokenResponseSchema = Type.Object({
  accessToken: text(8192, 1), expiresAt: CounterSchema, refreshToken: RefreshTokenSchema,
});
export const ClientSignInGrantSchema = Type.Object({
  ...ClientTokenResponseSchema.properties,
  user: Type.Object({ id: UuidSchema, email: Type.Optional(text(320, 1)), name: Type.Optional(text(256, 1)) }),
  device: Type.Object({ id: UuidSchema }),
  pairing: Type.Optional(Type.Object({ grant: text(512, 1), teamId: UuidSchema, expiresAt: CounterSchema })),
});
export const ClientSignInErrorSchema = Type.Object({ code: enumOf(HOST_PAIRING_ERROR_CODES), message: DiagnosticTextSchema });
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
  lastActivity: Type.Optional(CounterSchema), updatedAt: CounterSchema,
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

export const HostPairingApproveRequestSchema = Type.Object({ userCode: UserCodeSchema, grant: text(512, 1) });
export const HostPairingApproveResponseSchema = Type.Object({ host: Type.Object({ teamId: UuidSchema }) });
export const HostPairingApproveErrorSchema = Type.Object({
  code: enumOf(['invalid_grant', 'not_found', 'expired_token', 'rate_limited', 'unauthorized'] as const), message: DiagnosticTextSchema,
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
export type HostPairingApproveRequest = Static<typeof HostPairingApproveRequestSchema>;
export type HostPairingApproveResponse = Static<typeof HostPairingApproveResponseSchema>;
export type HostPairingApproveError = Static<typeof HostPairingApproveErrorSchema>;

export function parseClientSignInStartRequest(value: unknown): ClientSignInStartRequest {
  return parseSchema(ClientSignInStartRequestSchema, value);
}

export function parseClientSignInStartResponse(value: unknown): ClientSignInStartResponse {
  return parseHostPairingStartResponse(value);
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

export function parseHostPairingApproveRequest(value: unknown): HostPairingApproveRequest {
  return parseSchema(HostPairingApproveRequestSchema, value);
}

export function parseHostPairingApproveResponse(value: unknown): HostPairingApproveResponse {
  return parseSchema(HostPairingApproveResponseSchema, value);
}

export function parseHostPairingApproveError(value: unknown): HostPairingApproveError {
  return parseSchema(HostPairingApproveErrorSchema, value);
}

import { Type, type Static } from 'typebox';
import { HostTokenRequestSchema } from './host-token-request.js';
import { LIMITS, ProtocolValidationError } from './limits.js';
import { AbsolutePathSchema, CounterSchema, DiagnosticTextSchema, IdSchema, enumOf, parseSchema, text } from './schema.js';
import { WorkspaceAccessSettingSchema } from './workspace.js';

const RemoteShareSchema = enumOf(['all', 'on-request'] as const);
const RemoteApiUrlSchema = Type.String({ ...text(2048, 1), pattern: '^https?://[^\\s/?#@]+(?:[/?#][^\\s]*)?$' });
export const MachineCredentialSchema = Type.String({ ...text(512, 1), pattern: '^fln_pat_[A-Za-z0-9_-]+$' });
export const RemoteConfigureParamsSchema = Type.Union([
  Type.Object({ action: Type.Literal('login'), apiUrl: RemoteApiUrlSchema, credential: MachineCredentialSchema }),
  Type.Object({ action: Type.Literal('logout') }),
  Type.Object({ action: Type.Literal('share'), share: RemoteShareSchema }),
  Type.Object({ action: Type.Literal('workspace'), access: WorkspaceAccessSettingSchema }),
  Type.Object({ action: Type.Literal('open_project'), path: AbsolutePathSchema, name: Type.Optional(text(256, 1)) }),
  Type.Object({ action: Type.Literal('close_project'), id: IdSchema }),
]);
export type RemoteConfigureParams = Static<typeof RemoteConfigureParamsSchema>;

export const RemoteStatusSchema = Type.Object({
  configured: Type.Boolean(), share: RemoteShareSchema, workspaceAccess: Type.Optional(WorkspaceAccessSettingSchema),
  state: enumOf(['off', 'connecting', 'connected', 'offline', 'stopped'] as const),
  reason: Type.Optional(enumOf(['invalid_pat', 'not_a_member', 'host_revoked', 'unsupported_schema', 'rate_limited', 'unavailable'] as const)),
  message: Type.Optional(DiagnosticTextSchema),
  registration: HostTokenRequestSchema,
  host: Type.Optional(Type.Object({ id: Type.String({ pattern: '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' }) })),
  apiUrl: Type.String({ ...RemoteApiUrlSchema, pattern: '^https?://[^\\s/?#@]+$' }),
  projects: Type.Array(Type.Object({ id: IdSchema, name: text(256, 1), path: text(LIMITS.pathBytes, 1) })),
  pending: CounterSchema, sessions: CounterSchema,
  supported: Type.Optional(Type.Object({ protocol: Type.Array(CounterSchema), rowSchemaVersion: Type.Array(CounterSchema) })),
});
export type RemoteStatus = Static<typeof RemoteStatusSchema>;

function validateRemoteApiUrl(value: string, originOnly = false): void {
  let url: URL;
  try { url = new URL(value); } catch { throw new ProtocolValidationError('invalid_request', 'Invalid remote API URL'); }
  if (!['http:', 'https:'].includes(url.protocol) || !url.hostname || url.username || url.password || /[\\\u0000-\u0020\u007f-\u009f]/u.test(value)
    || (originOnly && value !== url.origin)) {
    throw new ProtocolValidationError('invalid_request', 'Invalid remote API URL');
  }
}

export function parseRemoteConfigureParams(value: unknown): RemoteConfigureParams {
  const params = parseSchema(RemoteConfigureParamsSchema, value);
  if (params.action === 'login') validateRemoteApiUrl(params.apiUrl);
  return params;
}

export function parseRemoteStatus(value: unknown): RemoteStatus {
  const status = parseSchema(RemoteStatusSchema, value);
  validateRemoteApiUrl(status.apiUrl, true);
  return status;
}

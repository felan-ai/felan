import { Type, type Static } from 'typebox';
import { UUID_V7_PATTERN } from './request-id.js';
import { CounterSchema, parseSchema, text } from './schema.js';

export const WORKSPACE_STREAM_PATHS = Object.freeze({
  viewerToken: '/api/v1/me/workspace-streams/token',
  hostToken: '/api/v1/hosts/workspace-streams/token',
  report: '/api/v1/hosts/workspace-streams/report',
});
export const WORKSPACE_STREAM_TOKEN_LIFETIME_MS = 600_000;

export const WorkspaceStreamEndpointSchema = Type.Object({
  url: Type.String({ ...text(2048, 1), pattern: '^(?:https://[^\\s/?#@\\\\]+|http://(?:localhost|127\\.0\\.0\\.1|\\[::1\\]|host\\.docker\\.internal)(?::[0-9]+)?)(?:/[^\\s?#\\\\]*)?(?![\\s\\S])' }),
  key: text(256, 1),
});
export const WorkspaceStreamTokenSchema = Type.Object({ token: text(8192, 1), expiresAt: CounterSchema });
export const WorkspaceStreamConnectionSchema = Type.Object({ ...WorkspaceStreamEndpointSchema.properties, ...WorkspaceStreamTokenSchema.properties });
export const WorkspaceStreamTokenRequestSchema = Type.Object({ channel: Type.String({ pattern: UUID_V7_PATTERN }) });
export const WorkspaceStreamReportSchema = Type.Object({ ...WorkspaceStreamTokenRequestSchema.properties, reason: Type.Literal('flood') });

export type WorkspaceStreamEndpoint = Static<typeof WorkspaceStreamEndpointSchema>;
export type WorkspaceStreamToken = Static<typeof WorkspaceStreamTokenSchema>;
export type WorkspaceStreamConnection = Static<typeof WorkspaceStreamConnectionSchema>;

export function parseWorkspaceStreamToken(value: unknown): WorkspaceStreamToken {
  return parseSchema(WorkspaceStreamTokenSchema, value);
}

export function parseWorkspaceStreamConnection(value: unknown): WorkspaceStreamConnection {
  return parseSchema(WorkspaceStreamConnectionSchema, value);
}

import { Type, type Static } from 'typebox';
import { ResponseSchema } from './envelopes.js';
import { OperationSchemas, ResultSchemas, WorktreeSchema } from './commands.js';
import { KnownSessionChangeSchema, parseSessionEvent } from './events.js';
import { INTERACTION_KINDS, InteractionKindSchema } from './interactions.js';
import { LIMITS, PROTOCOL_VERSION, ProtocolValidationError, ROW_SCHEMA_VERSION, utf8Bytes } from './limits.js';
import { CounterSchema, DiagnosticTextSchema, IdSchema, ModelSchema, NameSchema, PathSchema, ThinkingSchema, enumOf, parseSchema, text } from './schema.js';
import { AutomationSourceSchema, ChannelProviderSchema, PromptSchema, validatePrompt } from './data.js';
import { UUID_V7_PATTERN } from './request-id.js';
import { HostTokenRequestSchema } from './host-token-request.js';
import { PublishedGitSchema } from './published-git.js';
import { WORKSPACE_REPOSITORIES_FEATURE, WorkspaceCapabilitiesSchema, WorkspaceOpenParamsSchema } from './workspace.js';
import { ClientStoredRowSchema, StoredSequenceSchema as SequenceSchema, validateStoredRows, type ClientStoredRow } from './stored-rows.js';

export { PublishedGitSchema, type PublishedGit } from './published-git.js';
export { HostTokenRequestSchema } from './host-token-request.js';
export { ClientStoredRowSchema, parseClientStoredRow, type ClientStoredRow } from './stored-rows.js';

export const PUBLISHED_CHANGE_TYPES = [
  'message.completed', 'tool.updated', 'run.updated', 'queue.updated', 'interaction.requested', 'interaction.resolved',
  'metadata.updated', 'model.updated', 'child.updated', 'stream.completion_only',
] as const;
export const PUBLISHED_TOOL_OUTPUT_CHARACTERS = 4096;
// UTF-8 bytes, four times the task tools' character limits: hosts, parsers and SQL all count the same unit.
export const PUBLISHED_TASK_TEXT_BYTES = Object.freeze({
  description: 16_000, acceptanceCriteria: 16_000, notes: 32_000, result: 32_000, blockedReason: 8_000,
});
export const PUBLICATION_LIMITS = Object.freeze({
  eventsPerBatch: 500,
  batchBytes: 4 * 1024 * 1024,
  changeBytes: 1024 * 1024,
  textChunkBytes: 32 * 1024,
});

const UuidSchema = Type.String({ pattern: '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' });
const LowercaseUuidSchema = Type.String({ pattern: '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' });
const remoteOperations = ['sessions.create', 'prompt', 'steer', 'follow_up', 'command.invoke', 'cancel', 'interaction.answer', 'set_model', 'set_thinking', 'compact'] as const;
export const REMOTE_WORKSPACE_OPERATIONS = ['session.move', 'session.move.cancel', 'host.worktrees.list', 'host.worktrees.create', 'host.worktrees.remove'] as const;
export const RemoteOperationSchema = enumOf([...remoteOperations, 'workspace.open', ...REMOTE_WORKSPACE_OPERATIONS] as const);
export function isRemoteWorkspaceOperation(op: string): op is typeof REMOTE_WORKSPACE_OPERATIONS[number] {
  return (REMOTE_WORKSPACE_OPERATIONS as readonly string[]).includes(op);
}

export const ProjectRelativePathSchema = Type.String({ ...PathSchema,
  pattern: '^(?:\\.|(?![\\s\\S]*(?:^|/)\\.{1,2}(?:/|$))[^/:\\\\\u0000-\u001f\u007f-\u009f]+(?:/[^/:\\\\\u0000-\u001f\u007f-\u009f]+)*)(?![\\s\\S])',
});
const projectPath = { project: IdSchema, path: ProjectRelativePathSchema };
const exact = { additionalProperties: false } as const;
export const RemoteWorktreeResultSchemas = {
  'host.worktrees.list': Type.Object({ root: Type.Optional(ProjectRelativePathSchema),
    entries: Type.Array(Type.Object({ ...WorktreeSchema.properties, path: ProjectRelativePathSchema })) }),
  'host.worktrees.create': Type.Object({ ...ResultSchemas['host.worktrees.create'].properties, path: ProjectRelativePathSchema }),
};

export const REMOTE_FEATURES = ['sessions.create.instructions', 'sessions.create.session-id', WORKSPACE_REPOSITORIES_FEATURE] as const;

export const PublishedEventSchema = Type.Object({
  schemaVersion: Type.Literal(ROW_SCHEMA_VERSION), session: UuidSchema, seq: SequenceSchema,
  rev: SequenceSchema, change: KnownSessionChangeSchema, occurredAt: CounterSchema,
});
// Paths are relative to the session directory or `~/`; hosts never publish absolute paths.
export const PublishedSkillSchema = Type.Object({
  name: NameSchema, description: text(1024), path: text(512, 1), scope: enumOf(['project', 'user', 'temporary'] as const),
});
export const PublishedProcessSchema = Type.Object({
  id: IdSchema, command: text(1024), kind: enumOf(['foreground', 'detached', 'pty'] as const),
  state: enumOf(['running', 'exited', 'missing', 'interrupted'] as const), startedAt: CounterSchema, exitCode: Type.Optional(Type.Integer()),
});
export const PublishedTaskSchema = Type.Object({
  id: IdSchema, title: Type.String({ ...text(800, 1), maxLength: 200 }),
  status: enumOf(['pending', 'in_progress', 'blocked', 'completed', 'cancelled'] as const),
  blockedBy: Type.Array(IdSchema, { maxItems: 32 }),
  priority: Type.Optional(Type.Integer({ minimum: 0, maximum: 4 })), ownerSessionId: Type.Optional(IdSchema),
  createdAt: Type.Optional(CounterSchema), updatedAt: Type.Optional(CounterSchema),
  claimedAt: Type.Optional(CounterSchema), completedAt: Type.Optional(CounterSchema),
});
const taskText = (field: keyof typeof PUBLISHED_TASK_TEXT_BYTES) => Type.Optional(text(PUBLISHED_TASK_TEXT_BYTES[field], 1));
export const PublishedTaskDetailSchema = Type.Object({
  id: IdSchema, description: taskText('description'), acceptanceCriteria: taskText('acceptanceCriteria'),
  notes: taskText('notes'), result: taskText('result'), blockedReason: taskText('blockedReason'),
});
export const PublishedTaskDetailsSchema = Type.Object({
  session: UuidSchema, tasks: Type.Array(PublishedTaskDetailSchema, { minItems: 1, maxItems: LIMITS.pageEntries }),
});
// An absent resource array means the host does not know the current value; the stored value stays.
export const PublishedSessionSchema = Type.Object({
  schemaVersion: Type.Literal(ROW_SCHEMA_VERSION), session: UuidSchema, parent: Type.Optional(UuidSchema),
  directory: text(256), shared: Type.Boolean(), title: text(1024),
  state: enumOf(['open', 'closed'] as const), runState: enumOf(['idle', 'running', 'waiting', 'cancelling', 'interrupted'] as const),
  lastActivity: Type.Optional(CounterSchema), git: Type.Optional(PublishedGitSchema),
  skills: Type.Optional(Type.Array(PublishedSkillSchema, { maxItems: LIMITS.pageEntries })),
  processes: Type.Optional(Type.Array(PublishedProcessSchema, { maxItems: LIMITS.pageEntries })),
  tasks: Type.Optional(Type.Array(PublishedTaskSchema, { maxItems: LIMITS.pageEntries })),
});
export const HostProjectSchema = Type.Object({ id: IdSchema, name: text(256, 1), path: text(LIMITS.pathBytes, 1) });
export const HostCapabilitiesSchema = Type.Object({
  // Released clients reject unknown operation names in operations.
  operations: Type.Array(enumOf(remoteOperations), { uniqueItems: true }),
  workspace: Type.Optional(WorkspaceCapabilitiesSchema),
  workspaceOperations: Type.Optional(Type.Array(enumOf(REMOTE_WORKSPACE_OPERATIONS), { uniqueItems: true })),
  interactionKinds: Type.Array(InteractionKindSchema, { maxItems: INTERACTION_KINDS.length, uniqueItems: true }),
  features: Type.Optional(Type.Array(IdSchema, { maxItems: 64, uniqueItems: true })),
});
export const HostRegistrationSchema = Type.Object({
  name: text(128, 1), daemonVersion: text(128, 1), rowSchemaVersion: CounterSchema,
  capabilities: HostCapabilitiesSchema, projects: Type.Array(HostProjectSchema, { maxItems: 256 }),
});

const remoteCommands = [
  Type.Object({ op: Type.Literal('sessions.create'), params: Type.Object({
    project: IdSchema, prompt: Type.Optional(PromptSchema), model: Type.Optional(ModelSchema), thinking: Type.Optional(ThinkingSchema),
    instructions: Type.Optional(text(LIMITS.instructionsBytes, 1)), sessionId: Type.Optional(LowercaseUuidSchema),
  }) }),
  Type.Object({ op: Type.Literal('prompt'), session: UuidSchema, params: OperationSchemas.prompt }),
  Type.Object({ op: Type.Literal('steer'), session: UuidSchema, params: OperationSchemas.steer }),
  Type.Object({ op: Type.Literal('follow_up'), session: UuidSchema, params: OperationSchemas.follow_up }),
  Type.Object({ op: Type.Literal('command.invoke'), session: UuidSchema, params: OperationSchemas['command.invoke'] }),
  Type.Object({ op: Type.Literal('cancel'), session: UuidSchema, params: OperationSchemas.cancel }),
  Type.Object({ op: Type.Literal('interaction.answer'), session: UuidSchema, params: OperationSchemas['interaction.answer'] }),
  Type.Object({ op: Type.Literal('set_model'), session: UuidSchema, params: OperationSchemas.set_model }),
  Type.Object({ op: Type.Literal('set_thinking'), session: UuidSchema, params: OperationSchemas.set_thinking }),
  Type.Object({ op: Type.Literal('session.move'), session: UuidSchema, params: Type.Object(projectPath, exact) }, exact),
  Type.Object({ op: Type.Literal('session.move.cancel'), session: UuidSchema, params: Type.Object({}, exact) }, exact),
  Type.Object({ op: Type.Literal('host.worktrees.list'), params: Type.Object(projectPath, exact) }, exact),
  Type.Object({ op: Type.Literal('host.worktrees.create'), params: Type.Object({ ...projectPath,
    branch: OperationSchemas['host.worktrees.create'].properties.branch,
    startFrom: OperationSchemas['host.worktrees.create'].properties.startFrom,
  }, exact) }, exact),
  Type.Object({ op: Type.Literal('host.worktrees.remove'), params: Type.Object({ ...projectPath,
    worktree: ProjectRelativePathSchema, force: Type.Optional(Type.Boolean()),
  }, exact) }, exact),
  Type.Object({ op: Type.Literal('compact'), session: UuidSchema, params: Type.Object({
    instructions: Type.Optional(text(LIMITS.instructionsBytes, 1)), method: Type.Optional(Type.Literal('summary')),
  }) }),
] as const;
const workspaceOpen = { op: Type.Literal('workspace.open'), session: UuidSchema };
export const RemoteCommandSchema = Type.Union([...remoteCommands, Type.Object({ ...workspaceOpen, params: WorkspaceOpenParamsSchema })]);
export const ClientRemoteCommandSchema = Type.Union([
  ...remoteCommands, Type.Object({ ...workspaceOpen, params: Type.Omit(WorkspaceOpenParamsSchema, ['stream']) }),
]);
export const RemoteCommandOutcomeSchema = Type.Union([
  Type.Object({ v: Type.Literal(PROTOCOL_VERSION), re: IdSchema, outcome: Type.Literal('accepted'),
    result: Type.Union(Object.values(RemoteWorktreeResultSchemas)) }),
  ResponseSchema,
  Type.Object({ v: Type.Literal(PROTOCOL_VERSION), re: IdSchema, outcome: Type.Literal('expired') }),
]);
export const RemoteCommandRowSchema = Type.Object({
  id: Type.String({ pattern: UUID_V7_PATTERN }), host: UuidSchema, requester: Type.Optional(UuidSchema),
  command: RemoteCommandSchema, createdAt: CounterSchema, expiresAt: CounterSchema,
  channel: Type.Optional(Type.Object({ provider: ChannelProviderSchema })),
  automation: Type.Optional(Type.Object({ source: AutomationSourceSchema })),
});

const RealtimeEventsRowsSchema = Type.Array(ClientStoredRowSchema, { maxItems: PUBLICATION_LIMITS.eventsPerBatch });
export const RealtimeNotificationSchema = Type.Union([
  Type.Object({ event: Type.Literal('command'), payload: Type.Object({ id: Type.String({ pattern: UUID_V7_PATTERN }), op: RemoteOperationSchema }) }),
  Type.Object({ event: Type.Literal('events'), payload: Type.Object({ seq: SequenceSchema, rows: Type.Optional(RealtimeEventsRowsSchema) }) }),
  Type.Object({ event: Type.Literal('outcome'), payload: Type.Object({ id: Type.String({ pattern: UUID_V7_PATTERN }), state: enumOf(['completed', 'expired'] as const) }) }),
]);

export const HostTokenResponseSchema = Type.Object({
  token: Type.String({ minLength: 1 }), expiresAt: CounterSchema, refreshAt: CounterSchema,
  host: Type.Object({ id: UuidSchema, teamId: UuidSchema, userId: Type.Optional(UuidSchema) }),
  supabase: Type.Object({ url: text(2048, 1), publishableKey: text(256, 1) }),
});
export const HOST_TOKEN_ERROR_CODES = ['invalid_pat', 'not_a_member', 'host_revoked', 'unsupported_schema', 'rate_limited'] as const;
export const HostTokenErrorSchema = Type.Object({
  code: NameSchema, message: DiagnosticTextSchema,
  supported: Type.Optional(Type.Object({ protocol: Type.Array(CounterSchema), rowSchemaVersion: Type.Array(CounterSchema) })),
});
export const HostTokenClaimsSchema = Type.Object({
  iss: text(2048, 1), aud: Type.Literal('authenticated'), role: Type.Literal('authenticated'), sub: UuidSchema,
  iat: CounterSchema, exp: CounterSchema,
  felan: Type.Object({ kind: Type.Literal('host'), host_id: UuidSchema, team_id: UuidSchema, user_id: Type.Optional(UuidSchema) }),
});

export type PublishedEvent = Static<typeof PublishedEventSchema>;
export type PublishedSession = Static<typeof PublishedSessionSchema>;
export type PublishedSkill = Static<typeof PublishedSkillSchema>;
export type PublishedProcess = Static<typeof PublishedProcessSchema>;
export type PublishedTask = Static<typeof PublishedTaskSchema>;
export type PublishedTaskDetail = Static<typeof PublishedTaskDetailSchema>;
export type PublishedTaskDetails = Static<typeof PublishedTaskDetailsSchema>;
export type HostProject = Static<typeof HostProjectSchema>;
export type HostCapabilities = Static<typeof HostCapabilitiesSchema>;
export type HostRegistration = Static<typeof HostRegistrationSchema>;
export type RemoteOperation = Static<typeof RemoteOperationSchema>;
export type RemoteCommand = Static<typeof RemoteCommandSchema>;
export type RemoteCommandOutcome = Static<typeof RemoteCommandOutcomeSchema>;
export type RemoteCommandRow = Static<typeof RemoteCommandRowSchema>;
export type RealtimeNotification = Static<typeof RealtimeNotificationSchema>;
export type HostTokenRequest = Static<typeof HostTokenRequestSchema>;
export type HostTokenResponse = Static<typeof HostTokenResponseSchema>;
export type HostTokenError = Static<typeof HostTokenErrorSchema>;
export type HostTokenClaims = Static<typeof HostTokenClaimsSchema>;

const published = new Set<string>(PUBLISHED_CHANGE_TYPES);

export function isPublishedChangeType(type: string): type is (typeof PUBLISHED_CHANGE_TYPES)[number] {
  return published.has(type);
}

export function parsePublishedEvent(value: unknown): PublishedEvent {
  const row = parseSchema(PublishedEventSchema, value);
  if (!isPublishedChangeType(row.change.type)) throw new ProtocolValidationError('invalid_request', 'Change type is not published');
  if (row.change.type === 'tool.updated' && Array.from(row.change.tool.output).length > PUBLISHED_TOOL_OUTPUT_CHARACTERS) {
    throw new ProtocolValidationError('invalid_request', 'Published tool output exceeds limit');
  }
  parseSessionEvent({ v: PROTOCOL_VERSION, session: row.session, rev: row.rev, change: row.change });
  return row;
}

export function readStoredRow(row: ClientStoredRow): { kind: 'event'; event: PublishedEvent } | { kind: 'newer'; seq: number } | { kind: 'invalid'; seq: number } {
  if (row.schemaVersion > ROW_SCHEMA_VERSION) return { kind: 'newer', seq: row.seq };
  try { return { kind: 'event', event: parsePublishedEvent(row) }; }
  catch (error) {
    if (!(error instanceof ProtocolValidationError)) throw error;
    return { kind: 'invalid', seq: row.seq };
  }
}

export function parsePublishedSession(value: unknown): PublishedSession {
  const session = parseSchema(PublishedSessionSchema, value);
  if (session.skills?.some(skill => /^(?:[/\\]|[A-Za-z]:)/.test(skill.path))) {
    throw new ProtocolValidationError('invalid_request', 'Published skill path must be relative');
  }
  return session;
}

export function parsePublishedTaskDetails(value: unknown): PublishedTaskDetails {
  const details = parseSchema(PublishedTaskDetailsSchema, value);
  if (new Set(details.tasks.map(task => task.id)).size !== details.tasks.length) {
    throw new ProtocolValidationError('invalid_request', 'Duplicate published task');
  }
  if (utf8Bytes(JSON.stringify({ p_session: details.session, p_tasks: details.tasks })) > PUBLICATION_LIMITS.batchBytes) {
    throw new ProtocolValidationError('invalid_request', 'Published task details exceed batch limit');
  }
  return details;
}

export function parseHostRegistration(value: unknown): HostRegistration {
  const registration = parseSchema(HostRegistrationSchema, value);
  if (new Set(registration.projects.map(project => project.id)).size !== registration.projects.length) {
    throw new ProtocolValidationError('invalid_request', 'Duplicate host project');
  }
  return registration;
}

export function parseRemoteCommand(value: unknown): RemoteCommand {
  const command = parseSchema(RemoteCommandSchema, value);
  if (command.op === 'sessions.create') {
    if (command.params.prompt) validatePrompt(command.params.prompt);
  } else if (command.op === 'prompt' || command.op === 'steer' || command.op === 'follow_up') validatePrompt(command.params);
  else if (command.op === 'command.invoke' && command.params.attachments) validatePrompt({ text: command.params.arguments, attachments: command.params.attachments });
  return command;
}

export function parseRemoteCommandOutcome(value: unknown): RemoteCommandOutcome {
  const outcome = parseSchema(RemoteCommandOutcomeSchema, value);
  if (outcome.outcome === 'accepted' && 'channel' in outcome.result) {
    if (outcome.result.channel !== outcome.re) {
      throw new ProtocolValidationError('invalid_request', 'Workspace channel must match the remote command ID');
    }
    parseSchema(LowercaseUuidSchema, outcome.result.channel);
  }
  return outcome;
}

export function parseRealtimeNotification(value: unknown): RealtimeNotification {
  try {
    const notification = parseSchema(RealtimeNotificationSchema, value);
    if (notification.event === 'events' && notification.payload.rows) {
      const { seq, rows } = notification.payload;
      validateStoredRows(rows);
      if (rows.length > 0 && rows.at(-1)?.seq !== seq) throw new ProtocolValidationError('invalid_request', 'Stored rows do not end at the hint sequence');
    }
    return notification;
  } catch (error) {
    if (!(error instanceof ProtocolValidationError) || value === null || typeof value !== 'object' || Array.isArray(value) ||
      Object.getOwnPropertyDescriptor(value, 'event')?.value !== 'events') throw error;
    const payload = Object.getOwnPropertyDescriptor(value, 'payload');
    const body: unknown = payload?.value;
    if (!payload || body === null || typeof body !== 'object' || Array.isArray(body) || !Object.hasOwn(body, 'rows')) throw error;
    // Drop unusable rows without reading accessors or bypassing validation of the rest of the hint.
    const { rows: _, ...hintFields } = Object.getOwnPropertyDescriptors(body);
    return parseSchema(RealtimeNotificationSchema, Object.create(Object.getPrototypeOf(value), {
      ...Object.getOwnPropertyDescriptors(value), payload: { ...payload, value: Object.create(Object.getPrototypeOf(body), hintFields) },
    }));
  }
}

export function parseHostTokenRequest(value: unknown): HostTokenRequest {
  return parseSchema(HostTokenRequestSchema, value);
}

export function parseHostTokenResponse(value: unknown): HostTokenResponse {
  const response = parseSchema(HostTokenResponseSchema, value);
  if (response.refreshAt > response.expiresAt) throw new ProtocolValidationError('invalid_request', 'Token refresh is after expiry');
  return response;
}

export function parseHostTokenClaims(value: unknown): HostTokenClaims {
  const claims = parseSchema(HostTokenClaimsSchema, value);
  if (claims.sub !== claims.felan.host_id) throw new ProtocolValidationError('invalid_request', 'Token subject must be the host');
  if (claims.exp <= claims.iat || claims.exp - claims.iat > 900) throw new ProtocolValidationError('invalid_request', 'Invalid token lifetime');
  return claims;
}

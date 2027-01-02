import { Type, type Static, type TSchema } from 'typebox';
import { ConfigScopeSchema, ConfigValuesSchema, ExtensionSettingsSchema } from './config.js';
import { ExecutionSchema, ExecutionsPageSchema } from './executions.js';
import { CatalogSchema, HistoryPageSchema, ProcessPageSchema, PromptAttachmentSchema, PromptSchema, SessionsPageSchema, TreePageSchema } from './data.js';
import { SessionSnapshotSchema } from './events.js';
import { InteractionAnswerSchema, InteractionKindSchema, UserCancellationSchema } from './interactions.js';
import { LIMITS } from './limits.js';
import { RemoteConfigureParamsSchema, RemoteStatusSchema } from './remote.js';
import { WorkspaceChannelSchema, WorkspaceOpenParamsSchema, WorkspaceOpenResultSchema } from './workspace.js';
import { WorkspaceMessageSchema } from './workspace-framing.js';
import { UiActionRequestSchema, UiCapabilitySchema } from './ui.js';
import { SetupCatalogSchema, SetupJobSchema, SetupStartSchema, SetupStatusSchema } from './setup.js';
import { HostSubscriptionsSchema } from './subscriptions.js';
import { HostVoiceConnectParamsSchema, HostVoiceConnectResultSchema, HostVoiceModelsSchema, HostVoiceRouteParamsSchema, HostVoiceRouteResultSchema } from './voice.js';
import { AbsolutePathSchema, ClientKindSchema, CounterSchema, DaemonIdentitySchema, DaemonTargetSchema, DiagnosticTextSchema, HostBlockedSchema, HostHeldSchema, HostModeSchema, IdSchema, StepTimeoutSchema, ModelSchema, NameSchema, PageRequestSchema, ThinkingSchema, enumOf, text, unboundedText } from './schema.js';

const empty = Type.Object({});
const identity = { expected: DaemonIdentitySchema };
const resource = { root: IdSchema, resourceId: IdSchema };
const lifecycle = Type.Object({ state: enumOf(['starting', 'ready', 'draining', 'stopped', 'blocked'] as const) });
const managed = Type.Object({ ...lifecycle.properties, held: Type.Optional(HostHeldSchema) });
export const HostCompositionSchema = Type.Object({
  managerPackage: text(256, 1), managerVersion: text(128, 1), providerDigest: Type.String({ pattern: '^[a-f0-9]{64}$' }),
  configDigest: Type.String({ pattern: '^[a-f0-9]{64}$' }), restartRequired: Type.Optional(Type.Boolean()),
});
export const HostStatusSchema = Type.Object({
  ...lifecycle.properties, identity: DaemonIdentitySchema, daemonVersion: text(128, 1), protocol: Type.Literal(1),
  composition: Type.Optional(HostCompositionSchema), blocked: Type.Optional(HostBlockedSchema), held: Type.Optional(HostHeldSchema),
  /** Modes this daemon accepts for `host.stop` and `host.restart`; absent from daemons that accept only `drain` and `force`. */
  stopModes: Type.Optional(Type.Array(HostModeSchema, { maxItems: 8, uniqueItems: true })),
  /** True when a `hold` waits for active runs to reach a step end and the next daemon continues them; absent when a hold on a busy host answers `busy`. */
  holdsRuns: Type.Optional(Type.Literal(true)),
  active: Type.Object({ sessions: CounterSchema, runs: CounterSchema, work: CounterSchema, attachments: CounterSchema,
    workByKind: Type.Optional(Type.Object({ sessions: CounterSchema, processes: CounterSchema, interactions: CounterSchema, providers: CounterSchema })) }),
  setupNeeds: Type.Array(Type.Object({ code: IdSchema, message: DiagnosticTextSchema, provisioningId: Type.Optional(IdSchema) })),
});
export const Base64Schema = Type.String({ pattern: '^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$' });
const bytes = (limit: number) => Type.String({ ...Base64Schema, maxLength: Math.ceil(limit / 3) * 4 });
const gitRef = text(256, 1);
export const WorktreeSchema = Type.Object({
  path: AbsolutePathSchema, branch: Type.Optional(gitRef), head: Type.Optional(text(128, 1)),
  main: Type.Boolean(), missing: Type.Optional(Type.Literal(true)),
});
export type Worktree = Static<typeof WorktreeSchema>;

export const OperationSchemas = {
  hello: Type.Object({ clientVersion: text(128, 1), protocol: Type.Literal(1), kind: ClientKindSchema,
    interactionKinds: Type.Array(InteractionKindSchema, { maxItems: 32, uniqueItems: true }),
    capabilities: Type.Optional(Type.Array(UiCapabilitySchema, { maxItems: 32, uniqueItems: true })), target: DaemonTargetSchema }),
  'host.status': empty,
  'remote.status': empty,
  'remote.configure': RemoteConfigureParamsSchema,
  'workspace.open': WorkspaceOpenParamsSchema,
  'workspace.send': Type.Object({ channel: WorkspaceChannelSchema, message: WorkspaceMessageSchema }),
  'workspace.close': Type.Object({ channel: WorkspaceChannelSchema }),
  'sessions.list': Type.Object({ ...PageRequestSchema.properties, cwd: Type.Optional(AbsolutePathSchema), root: Type.Optional(IdSchema) }),
  'sessions.create': Type.Object({ cwd: AbsolutePathSchema, sessionDir: Type.Optional(AbsolutePathSchema),
    model: Type.Optional(ModelSchema), thinking: Type.Optional(ThinkingSchema), config: Type.Optional(ConfigValuesSchema),
    requirePolicy: Type.Optional(Type.Literal('acp-strict')),
    extensions: Type.Optional(Type.Array(AbsolutePathSchema, { uniqueItems: true })),
    instructions: Type.Optional(text(LIMITS.instructionsBytes, 1)) }),
  attach: Type.Object({ ...identity, requirePolicy: Type.Optional(Type.Literal('acp-strict')), sessionDir: Type.Optional(AbsolutePathSchema) }),
  detach: Type.Object({ attachmentId: IdSchema }),
  close: empty,
  prompt: PromptSchema,
  steer: PromptSchema,
  follow_up: PromptSchema,
  cancel: Type.Object({ runId: Type.Optional(IdSchema) }),
  set_model: ModelSchema,
  set_thinking: Type.Object({ thinking: ThinkingSchema }),
  compact: Type.Object({ instructions: Type.Optional(unboundedText()), method: Type.Optional(text(128, 1)) }),
  fork: Type.Object({ from: Type.Union([Type.Object({ kind: Type.Literal('entry'), entryId: IdSchema }), Type.Object({ kind: Type.Literal('position'), position: CounterSchema })]) }),
  'command.invoke': Type.Object({ name: text(LIMITS.commandBytes, 1), arguments: unboundedText(),
    attachments: Type.Optional(Type.Array(PromptAttachmentSchema)), delivery: Type.Optional(enumOf(['steer', 'follow_up'] as const)) }),
  'interaction.answer': Type.Object({ interactionId: IdSchema, answer: Type.Union([InteractionAnswerSchema, UserCancellationSchema]) }),
  'ui.action': UiActionRequestSchema,
  'session.remote': Type.Object({ shared: Type.Boolean() }),
  'session.rename': Type.Object({ name: unboundedText(1) }),
  'session.tree': PageRequestSchema,
  'session.branch.select': Type.Object({ entryId: IdSchema, summarize: Type.Optional(Type.Boolean()) }),
  'session.entry.label': Type.Object({ entryId: IdSchema, label: unboundedText() }),
  'session.clone': empty,
  'session.import': Type.Object({ path: AbsolutePathSchema, cwd: AbsolutePathSchema, requirePolicy: Type.Optional(Type.Literal('acp-strict')) }),
  'session.export': Type.Object({ format: enumOf(['html', 'jsonl'] as const), destination: AbsolutePathSchema }),
  'session.delete': empty,
  'session.history': Type.Object({ ...PageRequestSchema.properties, revision: CounterSchema, branch: IdSchema }),
  'queue.update': Type.Object({ kind: enumOf(['steer', 'follow_up'] as const), expectedRevision: CounterSchema,
    edits: Type.Array(Type.Union([Type.Object({ op: Type.Literal('remove'), id: IdSchema }), Type.Object({ op: Type.Literal('replace'), id: IdSchema, prompt: PromptSchema })]), { minItems: 1 }) }),
  'queue.clear': empty,
  'shell.execute': Type.Object({ command: unboundedText(1), includeInContext: Type.Boolean() }),
  'config.get': Type.Object({ scope: ConfigScopeSchema }),
  'config.set': Type.Object({ scope: ConfigScopeSchema, values: ConfigValuesSchema }),
  'host.setup.catalog': empty,
  'host.setup.status': empty,
  'host.setup.start': SetupStartSchema,
  'host.setup.read': Type.Object({ jobId: IdSchema }),
  'host.setup.answer': Type.Object({ jobId: IdSchema, promptId: IdSchema, text: unboundedText() }),
  'host.setup.cancel': Type.Object({ jobId: IdSchema }),
  'host.setup.open_link': Type.Object({ jobId: IdSchema, index: Type.Integer({ minimum: 0, maximum: 15 }) }),
  'host.open_interaction': Type.Object({ interactionId: IdSchema }),
  'host.subscriptions': empty,
  'host.model.invoke': Type.Object({ input: text(LIMITS.modelInputBytes, 1), instructions: Type.Optional(text(LIMITS.instructionsBytes)),
    model: Type.Optional(ModelSchema) }),
  'host.voice.models': empty,
  'host.voice.connect': HostVoiceConnectParamsSchema,
  'host.voice.route': HostVoiceRouteParamsSchema,
  'session.reload': empty,
  'session.move': Type.Object({ cwd: AbsolutePathSchema }),
  'session.move.cancel': empty,
  'host.worktrees.list': Type.Object({ cwd: AbsolutePathSchema }),
  'host.worktrees.create': Type.Object({ cwd: AbsolutePathSchema, branch: gitRef, startFrom: Type.Optional(gitRef) }),
  'host.worktrees.remove': Type.Object({ cwd: AbsolutePathSchema, path: AbsolutePathSchema, force: Type.Optional(Type.Boolean()) }),
  'processes.list': Type.Object({ ...PageRequestSchema.properties, root: IdSchema }),
  'processes.read': Type.Object({ ...resource, offset: CounterSchema, limit: Type.Integer({ minimum: 1, maximum: LIMITS.processReadBytes }) }),
  'processes.write': Type.Object({ ...resource, data: bytes(LIMITS.processWriteBytes) }),
  'processes.stop': Type.Object({ ...resource, signal: enumOf(['SIGTERM', 'SIGKILL'] as const) }),
  'executions.list': Type.Object({ ...PageRequestSchema.properties, includeDescendants: Type.Optional(Type.Boolean()) }),
  'executions.read': Type.Object({ executionId: IdSchema }),
  'executions.steer': Type.Object({ executionId: IdSchema, message: unboundedText(1) }),
  'executions.cancel': Type.Object({ executionId: IdSchema, reason: Type.Optional(unboundedText()) }),
  'host.stop': Type.Object({ ...identity, mode: HostModeSchema, stepTimeoutMs: Type.Optional(StepTimeoutSchema) }),
  'host.restart': Type.Object({ ...identity, mode: HostModeSchema, stepTimeoutMs: Type.Optional(StepTimeoutSchema) }),
  'host.logs': PageRequestSchema,
} as const;
export type Operation = keyof typeof OperationSchemas;

type Definition = { scope: 'host' | 'session' | 'either'; mutation: boolean; storage: 'none' | 'connection' | 'durable' };
const definition = <S extends Definition['scope']>(scope: S, mutation = true, storage: Definition['storage'] = 'durable') => Object.freeze({
  scope, mutation, storage,
});
export const OPERATION_CATALOG = Object.freeze({
  hello: definition('host', false, 'connection'), 'host.status': definition('host', false, 'none'),
  'remote.status': definition('host', false, 'none'), 'remote.configure': definition('host', true, 'connection'),
  'workspace.open': definition('session', true, 'connection'),
  'workspace.send': definition('host', false, 'none'), 'workspace.close': definition('host', true, 'connection'),
  'sessions.list': definition('host', false, 'none'),
  'sessions.create': definition('host'), attach: definition('session', true, 'connection'),
  detach: definition('session', true, 'connection'), close: definition('session'),
  prompt: definition('session'), steer: definition('session'), follow_up: definition('session'), cancel: definition('session'),
  set_model: definition('session'), set_thinking: definition('session'), compact: definition('session'), fork: definition('session'),
  'command.invoke': definition('session'), 'interaction.answer': definition('either'), 'session.rename': definition('session'),
  'ui.action': definition('session'), 'session.remote': definition('session'),
  'session.tree': definition('session', false, 'none'), 'session.branch.select': definition('session'), 'session.entry.label': definition('session'),
  'session.clone': definition('session'), 'session.import': definition('host'), 'session.export': definition('session'), 'session.delete': definition('session'),
  'session.history': definition('session', false, 'none'), 'queue.update': definition('session'), 'queue.clear': definition('session'), 'shell.execute': definition('session'),
  'config.get': definition('either', false, 'none'), 'config.set': definition('either'), 'session.reload': definition('session'),
  'session.move': definition('session'), 'session.move.cancel': definition('session'),
  'host.worktrees.list': definition('host', false, 'none'), 'host.worktrees.create': definition('host'), 'host.worktrees.remove': definition('host'),
  'host.setup.catalog': definition('host', false, 'none'), 'host.setup.status': definition('host', false, 'none'), 'host.setup.start': definition('host'),
  'host.setup.read': definition('host', false, 'none'), 'host.setup.answer': definition('host', true, 'connection'),
  'host.setup.cancel': definition('host', true, 'connection'), 'host.open_interaction': definition('host'),
  'host.setup.open_link': definition('host'), 'host.subscriptions': definition('host', false, 'none'),
  'host.model.invoke': definition('host', false, 'none'),
  'host.voice.models': definition('host', false, 'none'), 'host.voice.connect': definition('host', true, 'none'),
  'host.voice.route': definition('host', false, 'none'),
  'processes.list': definition('session', false, 'none'), 'processes.read': definition('session', false, 'none'),
  'processes.write': definition('session'), 'processes.stop': definition('session'), 'host.stop': definition('host'),
  'executions.list': definition('session', false, 'none'), 'executions.read': definition('session', false, 'none'),
  'executions.steer': definition('session'), 'executions.cancel': definition('session'),
  'host.restart': definition('host'), 'host.logs': definition('host', false, 'none'),
} satisfies Record<Operation, Definition>);

export const HelloResultSchema = Type.Object({
  attachmentId: IdSchema, principal: IdSchema, daemonVersion: text(128, 1), protocol: Type.Literal(1), identity: DaemonIdentitySchema,
  composition: Type.Optional(HostCompositionSchema),
  operations: Type.Array(NameSchema, { uniqueItems: true }),
  interactionKinds: Type.Array(InteractionKindSchema, { maxItems: 32, uniqueItems: true }),
  capabilities: Type.Optional(Type.Array(UiCapabilitySchema, { maxItems: 32, uniqueItems: true })),
  features: Type.Optional(Type.Array(IdSchema, { maxItems: 64, uniqueItems: true })),
});
const created = Type.Object({ sessionId: IdSchema });
const run = Type.Object({ runId: IdSchema });
const inputResult = Type.Union([
  Type.Object({ itemId: IdSchema, status: Type.Optional(Type.Never()) }),
  Type.Object({ status: Type.Literal('handled'), itemId: Type.Optional(Type.Never()) }),
]);
const emptyResult = Type.Object({});
export const ResultSchemas = {
  'workspace.open': WorkspaceOpenResultSchema, 'workspace.send': emptyResult, 'workspace.close': emptyResult,
  hello: HelloResultSchema, 'host.status': HostStatusSchema, 'sessions.list': SessionsPageSchema,
  'remote.status': RemoteStatusSchema, 'remote.configure': RemoteStatusSchema,
  'sessions.create': created,
  attach: Type.Object({ attachmentId: IdSchema, snapshot: SessionSnapshotSchema }),
  detach: emptyResult, close: emptyResult, prompt: run, steer: inputResult, follow_up: inputResult, cancel: emptyResult, set_model: emptyResult, set_thinking: emptyResult,
  compact: run, fork: created, 'command.invoke': Type.Object({ runId: Type.Optional(IdSchema), itemId: Type.Optional(IdSchema),
    status: enumOf(['completed', 'started', 'waiting', 'queued'] as const) }),
  'interaction.answer': emptyResult, 'session.rename': emptyResult, 'session.tree': TreePageSchema, 'session.branch.select': emptyResult, 'session.entry.label': emptyResult,
  'ui.action': emptyResult, 'session.remote': emptyResult,
  'session.clone': created, 'session.import': created, 'session.export': Type.Object({ destination: AbsolutePathSchema }), 'session.delete': emptyResult,
  'session.history': HistoryPageSchema, 'queue.update': emptyResult, 'shell.execute': Type.Object({ resourceId: IdSchema, runId: IdSchema }),
  'queue.clear': Type.Object({ steering: Type.Array(PromptSchema.properties.text, { maxItems: LIMITS.pageEntries }),
    followUp: Type.Array(PromptSchema.properties.text, { maxItems: LIMITS.pageEntries }) }),
  'config.get': Type.Object({ writable: Type.Boolean(), values: ConfigValuesSchema, extensions: Type.Optional(ExtensionSettingsSchema), catalog: Type.Optional(CatalogSchema), credentialSetup: Type.Optional(Type.Object({ provisioningId: IdSchema })) }),
  'config.set': emptyResult, 'session.reload': emptyResult, 'processes.list': ProcessPageSchema,
  'session.move': Type.Object({ state: enumOf(['moved', 'pending'] as const) }), 'session.move.cancel': emptyResult,
  'host.worktrees.list': Type.Object({ root: Type.Optional(AbsolutePathSchema), entries: Type.Array(WorktreeSchema) }),
  'host.worktrees.create': Type.Object({ path: AbsolutePathSchema, branch: gitRef, created: Type.Boolean() }),
  'host.worktrees.remove': Type.Object({ removed: Type.Boolean(), dirty: Type.Optional(Type.Literal(true)) }),
  'host.setup.catalog': SetupCatalogSchema, 'host.setup.status': SetupStatusSchema, 'host.setup.start': SetupJobSchema, 'host.setup.read': SetupJobSchema,
  'host.setup.answer': emptyResult, 'host.setup.cancel': emptyResult, 'host.open_interaction': emptyResult,
  'host.setup.open_link': emptyResult, 'host.subscriptions': HostSubscriptionsSchema,
  'host.model.invoke': Type.Object({ text: unboundedText(), model: ModelSchema }),
  'host.voice.models': HostVoiceModelsSchema, 'host.voice.connect': HostVoiceConnectResultSchema,
  'host.voice.route': HostVoiceRouteResultSchema,
  'processes.read': Type.Object({ resourceId: IdSchema, offset: CounterSchema, nextOffset: CounterSchema, data: bytes(LIMITS.processReadBytes),
    state: enumOf(['running', 'exited', 'missing', 'interrupted'] as const), exitCode: Type.Optional(Type.Integer()) }),
  'processes.write': Type.Object({ writtenBytes: Type.Integer({ minimum: 0, maximum: LIMITS.processWriteBytes }) }), 'processes.stop': emptyResult,
  'executions.list': ExecutionsPageSchema, 'executions.read': ExecutionSchema, 'executions.steer': ExecutionSchema, 'executions.cancel': ExecutionSchema,
  'host.stop': managed, 'host.restart': managed, 'host.logs': Type.Object({ entries: Type.Array(Type.Object({ timestamp: CounterSchema,
    level: enumOf(['info', 'warning', 'error'] as const), message: DiagnosticTextSchema })), cursor: Type.Optional(unboundedText(1)) }),
} as const satisfies Record<Operation, TSchema>;

export type OperationParams<O extends Operation> = Static<(typeof OperationSchemas)[O]>;
export type OperationResult<O extends Operation> = Static<(typeof ResultSchemas)[O]>;
export type SessionMoveParams = OperationParams<'session.move'>;
export type SessionMoveResult = OperationResult<'session.move'>;
export type SessionMoveCancelParams = OperationParams<'session.move.cancel'>;
export type SessionMoveCancelResult = OperationResult<'session.move.cancel'>;
export type HostWorktreesListParams = OperationParams<'host.worktrees.list'>;
export type HostWorktreesListResult = OperationResult<'host.worktrees.list'>;
export type HostWorktreesCreateParams = OperationParams<'host.worktrees.create'>;
export type HostWorktreesCreateResult = OperationResult<'host.worktrees.create'>;
export type HostWorktreesRemoveParams = OperationParams<'host.worktrees.remove'>;
export type HostWorktreesRemoveResult = OperationResult<'host.worktrees.remove'>;

export type SessionCommand = { [O in Operation]: typeof OPERATION_CATALOG[O]['scope'] extends 'host' ? never : { op: O; params: OperationParams<O> } }[Operation];
export const SessionCommandSchema = Type.Unsafe<SessionCommand>(Type.Union(Object.entries(OperationSchemas).filter(([op]) => OPERATION_CATALOG[op as Operation].scope !== 'host')
  .map(([op, params]) => Type.Object({ op: Type.Literal(op as Operation), params }))));

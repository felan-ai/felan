// The local socket uses connection-owned channels. workspace.send carries client messages and an unrevisioned server
// envelope pushes host messages on the same socket, so terminal output does not wait for a poll or change the session revision.
// Files methods use paths relative to the session folder. Git methods use paths relative to the repository root, as Git reports them.
import { Type, type Static, type TSchema } from 'typebox';
import { deferredUnion } from './deferred-union.js';
import { LIMITS } from './limits.js';
import { CounterSchema, DiagnosticTextSchema, IdSchema, NameSchema, PathSchema, enumOf, parseSchema, text } from './schema.js';
import { WorkspaceStreamEndpointSchema } from './workspace-stream.js';

const KiB = 1024;
const MiB = 1024 * KiB;
export const WORKSPACE_LIMITS = Object.freeze({
  messageBytes: 512 * KiB,
  unacknowledgedBytes: MiB,
  acknowledgementBytes: 256 * KiB,
  acknowledgementIdleMs: 1_000,
  reorderMessages: 64,
  terminalWriteBytes: 16 * KiB,
  directoryEntries: 5_000,
  gitRepositories: 200,
  fileBytes: 2 * MiB,
  gitOutputBytes: 16 * MiB,
  terminalsPerSession: 20,
  scrollbackBytes: MiB,
  browserFramesPerSecond: 12,
  browserInputBytes: 64 * KiB,
  frameBytes: 16 * MiB + KiB,
});

export const WORKSPACE_REPOSITORIES_FEATURE = 'workspace.repositories';

export const WorkspaceAccessSchema = enumOf(['view', 'control'] as const);
export const WorkspaceAccessSettingSchema = enumOf(['off', 'view', 'control'] as const);
export const WorkspaceViewSchema = enumOf(['files', 'changes', 'terminal', 'browser'] as const);
export const WorkspaceCapabilitiesSchema = Type.Object({
  access: WorkspaceAccessSettingSchema, views: Type.Array(WorkspaceViewSchema, { maxItems: 4, uniqueItems: true }),
});
export const WorkspaceChannelSchema = IdSchema;
const realtimeChannel = Type.String({ pattern: '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}(?![\\s\\S])' });
// A remote workspace.open uses the command ID as the channel ID, even when it runs on a separate project.
// On the local socket, the daemon chooses the channel ID.
export const WorkspaceOpenParamsSchema = Type.Object({ access: WorkspaceAccessSchema, stream: Type.Optional(WorkspaceStreamEndpointSchema) });
export const WorkspaceOpenResultSchema = Type.Object({ channel: WorkspaceChannelSchema }, { additionalProperties: false });
export type WorkspaceAccess = Static<typeof WorkspaceAccessSchema>;
export type WorkspaceAccessSetting = Static<typeof WorkspaceAccessSettingSchema>;
export type WorkspaceView = Static<typeof WorkspaceViewSchema>;
export type WorkspaceCapabilities = Static<typeof WorkspaceCapabilitiesSchema>;
export type WorkspaceOpenParams = Static<typeof WorkspaceOpenParamsSchema>;
export type WorkspaceOpenResult = Static<typeof WorkspaceOpenResultSchema>;

export const WORKSPACE_REALTIME_EVENTS = Object.freeze({ client: 'workspace.client', host: 'workspace.host' });
export function workspaceTopic(channel: string): `workspace:${string}` {
  return `workspace:${parseSchema(realtimeChannel, channel)}`;
}

export const WorkspacePathSchema = Type.String({ ...PathSchema, pattern: '^(?![A-Za-z]:)(?![\\s\\S]*(?:^|/)\\.\\.(?:/|$))[^/\\\\\u0000]+(?:/[^/\\\\\u0000]+)*$' });
const repositoryPath = Type.String({ ...WorkspacePathSchema, pattern: '^(?![A-Za-z]:|\\.{1,2}(?![\\s\\S]))[^/\\\\\u0000]+(?![\\s\\S])' });
const gitRepository = { repository: Type.Optional(repositoryPath) };
const empty = Type.Object({}, { additionalProperties: false });
const gitScope = Type.Object(gitRepository, { additionalProperties: false });
const directoryEntries = { maxItems: WORKSPACE_LIMITS.directoryEntries };
const folderMissing = Type.Object({ available: Type.Literal(false), reason: Type.Literal('folder-missing') });
export const WorkspaceDirectoryEntrySchema = Type.Object({
  name: text(LIMITS.pathBytes, 1), path: WorkspacePathSchema, type: enumOf(['file', 'directory'] as const), ignored: Type.Optional(Type.Literal(true)),
});
export const WorkspaceFileTextSchema = Type.Union([
  Type.Object({ kind: Type.Literal('text'), content: text(WORKSPACE_LIMITS.fileBytes), language: NameSchema }),
  Type.Object({ kind: Type.Literal('binary') }),
  Type.Object({ kind: Type.Literal('too-large'), size: CounterSchema }),
  Type.Object({ kind: Type.Literal('missing') }),
]);
const diff = Type.Object({ original: WorkspaceFileTextSchema, modified: WorkspaceFileTextSchema });
const path = { path: WorkspacePathSchema };
const oldPath = { oldPath: Type.Optional(WorkspacePathSchema) };
const gitFile = { ...path, ...oldPath, status: enumOf(['modified', 'added', 'deleted', 'renamed', 'untracked', 'conflicted'] as const) };
const refName = text(1024, 1);
const gitRef = { id: refName, name: refName };
const revision = text(1024, 1);
const commitId = Type.String({ pattern: '^(?:[0-9a-f]{40}|[0-9a-f]{64})(?![\\s\\S])' });
const historyRef = Type.Optional(Type.Object({ ...gitRef, revision }));
export const WorkspaceGitStatusSchema = Type.Union([
  folderMissing,
  Type.Object({ available: Type.Literal(true), repository: Type.Literal(false) }),
  Type.Object({ available: Type.Literal(true), repository: Type.Literal(true),
    prefix: Type.Union([Type.Literal(''), WorkspacePathSchema]), branch: Type.Optional(refName), changes: Type.Array(Type.Object({
    ...gitFile, conflict: Type.Optional(Type.String({ pattern: '^[ADU]{2}$' })), staged: Type.Boolean(),
  })), changeCount: Type.Optional(CounterSchema), truncated: Type.Optional(Type.Boolean()), writesMessages: Type.Optional(Type.Boolean()),
  upstream: Type.Optional(refName), ahead: Type.Optional(CounterSchema), behind: Type.Optional(CounterSchema), remote: Type.Optional(refName) }),
]);
export const WorkspaceGitActionSchema = Type.Union([
  Type.Object({ ...gitRepository, type: enumOf(['stage', 'unstage', 'discard'] as const), paths: Type.Array(WorkspacePathSchema, { ...directoryEntries, minItems: 1 }) }),
  Type.Object({ ...gitRepository, type: enumOf(['stage-hunk', 'unstage-hunk', 'discard-hunk'] as const), ...path, hunk: Type.Object({
    originalStart: CounterSchema, originalLines: CounterSchema, modifiedStart: CounterSchema, modifiedLines: CounterSchema,
  }) }),
  Type.Object({ ...gitRepository, type: Type.Literal('commit'), message: text(LIMITS.instructionsBytes), amend: Type.Optional(Type.Boolean()) }),
  Type.Object({ ...gitRepository, type: enumOf(['push', 'pull', 'fetch'] as const) }),
  Type.Object({ ...gitRepository, type: enumOf(['switch-branch', 'create-branch'] as const), branch: refName }),
]);
const terminalSize = { cols: Type.Integer({ minimum: 1, maximum: 65_535 }), rows: Type.Integer({ minimum: 1, maximum: 65_535 }) };
const terminalInfo = {
  id: IdSchema, session: IdSchema, folder: Type.Optional(WorkspacePathSchema),
  exitCode: Type.Optional(Type.Integer({ minimum: -0x80000000, maximum: 0xffffffff })),
};
export const WorkspaceTerminalInfoSchema = Type.Object(terminalInfo);
export const WorkspaceBrowserStatusSchema = enumOf(['unsupported', 'waiting', 'reported'] as const);
export const WorkspaceBrowserEventSchema = Type.Union([
  Type.Object({ id: IdSchema, type: enumOf(['open', 'close'] as const) }),
  Type.Object({ id: IdSchema, type: Type.Literal('message'), data: text(WORKSPACE_LIMITS.frameBytes) }),
  Type.Object({ id: IdSchema, type: Type.Literal('local-mode'), supported: Type.Boolean() }),
]);

function method<const A extends WorkspaceAccess, P extends TSchema, R extends TSchema>(access: A, params: P, result: R) {
  return { access, params, result };
}
function gitOutput<S extends TSchema>(schema: S): S {
  return { ...schema, 'x-maxEncodedBytes': WORKSPACE_LIMITS.gitOutputBytes };
}

function deferMethods<const M extends Record<string, () => { access: WorkspaceAccess; params: TSchema; result: TSchema }>>(methods: M) {
  const definitions = {} as { [K in keyof M]: ReturnType<M[K]> };
  for (const [name, build] of Object.entries(methods)) {
    let value: ReturnType<typeof build> | undefined;
    Object.defineProperty(definitions, name, { get: () => value ??= build(), enumerable: true });
  }
  return Object.freeze(definitions);
}

export const WorkspaceMethods = deferMethods({
  'files.list': () => method('view', Type.Object(path), Type.Union([
    folderMissing, Type.Object({ available: Type.Literal(true), entries: Type.Array(WorkspaceDirectoryEntrySchema, directoryEntries) }),
  ])),
  'files.read': () => method('view', Type.Object(path), WorkspaceFileTextSchema),
  'files.find': () => method('view', Type.Object({ query: text(LIMITS.pathBytes) }), Type.Array(WorkspaceDirectoryEntrySchema, directoryEntries)),
  'files.resolve': () => method('view', Type.Object({ paths: Type.Array(WorkspacePathSchema, directoryEntries) }),
    Type.Array(Type.Object({ input: WorkspacePathSchema, ...path, kind: WorkspaceDirectoryEntrySchema.properties.type }), directoryEntries)),
  'git.repositories': () => method('view', empty, Type.Array(Type.Object({ path: repositoryPath, name: text(LIMITS.pathBytes, 1) }), {
    maxItems: WORKSPACE_LIMITS.gitRepositories,
  })),
  'git.status': () => method('view', gitScope, gitOutput(WorkspaceGitStatusSchema)),
  'git.diff': () => method('view', Type.Object({ ...gitRepository, ...path, staged: Type.Boolean() }), gitOutput(diff)),
  'git.log': () => method('view', Type.Object({ ...gitRepository, limit: Type.Integer({ minimum: 1, maximum: WORKSPACE_LIMITS.directoryEntries }) }), gitOutput(Type.Object({
    commits: Type.Array(Type.Object({ hash: revision, parents: Type.Array(revision), refs: Type.Array(Type.Object(gitRef)),
      subject: text(WORKSPACE_LIMITS.gitOutputBytes), message: text(WORKSPACE_LIMITS.gitOutputBytes), author: text(4096), time: CounterSchema,
      stats: Type.Optional(Type.Object({ files: CounterSchema, insertions: CounterSchema, deletions: CounterSchema })) })),
    more: Type.Boolean(), current: historyRef, upstream: historyRef, base: historyRef, mergeBase: Type.Optional(revision),
  }))),
  'git.branches': () => method('view', gitScope, gitOutput(Type.Array(Type.Object({ name: refName, current: Type.Boolean(), remote: Type.Optional(Type.Literal(true)) })))),
  'git.commitFiles': () => method('view', Type.Object({ ...gitRepository, commit: commitId }), gitOutput(Type.Array(Type.Object(gitFile)))),
  'git.commitDiff': () => method('view', Type.Object({ ...gitRepository, commit: commitId, ...path, ...oldPath }), gitOutput(diff)),
  'git.pullRequestUrl': () => method('view', gitScope, Type.Union([Type.String({ ...text(4096, 1), pattern: '^https?://[^\\s]+$' }), Type.Null()])),
  'git.commitMessage': () => method('control', gitScope, text(LIMITS.instructionsBytes)),
  'git.action': () => method('control', WorkspaceGitActionSchema, Type.Null()),
  'watch.start': () => method('view', empty, Type.Null()),
  'watch.stop': () => method('view', empty, Type.Null()),
  'terminal.open': () => method('control', Type.Object(terminalSize), WorkspaceTerminalInfoSchema),
  'terminal.list': () => method('control', empty, Type.Array(WorkspaceTerminalInfoSchema, { maxItems: WORKSPACE_LIMITS.terminalsPerSession })),
  'terminal.read': () => method('control', Type.Object({ id: IdSchema, inspectChild: Type.Optional(Type.Boolean()) }), Type.Union([
    Type.Object({ ...terminalInfo, output: text(WORKSPACE_LIMITS.scrollbackBytes), offset: CounterSchema, hasChild: Type.Optional(Type.Boolean()) }), Type.Null(),
  ])),
  'terminal.write': () => method('control', Type.Object({
    id: IdSchema, data: text(WORKSPACE_LIMITS.terminalWriteBytes), inlineOutput: Type.Optional(Type.Literal(true)),
  }), Type.Null()),
  'terminal.resize': () => method('control', Type.Object({ id: IdSchema, ...terminalSize }), Type.Null()),
  'terminal.close': () => method('control', Type.Object({ id: IdSchema }), Type.Null()),
  'browser.attach': () => method('view', Type.Object({ id: IdSchema }), Type.Null()),
  'browser.send': () => method('control', Type.Object({ id: IdSchema, data: text(WORKSPACE_LIMITS.browserInputBytes) }), Type.Null()),
  'browser.detach': () => method('view', Type.Object({ id: IdSchema }), Type.Null()),
  'browser.status': () => method('view', empty, WorkspaceBrowserStatusSchema),
});

export const WorkspaceEventSchemas = Object.freeze({
  'watch.changed': empty,
  // Terminal offsets count UTF-16 code units, as in the desktop terminal buffer.
  'terminal.data': Type.Object({ id: IdSchema, data: text(WORKSPACE_LIMITS.scrollbackBytes), offset: CounterSchema }),
  'terminal.exit': WorkspaceTerminalInfoSchema,
  'browser.event': WorkspaceBrowserEventSchema,
});
export type WorkspaceDirectoryEntry = Static<typeof WorkspaceDirectoryEntrySchema>;
export type WorkspaceFileText = Static<typeof WorkspaceFileTextSchema>;
export type WorkspaceGitStatus = Static<typeof WorkspaceGitStatusSchema>;
export type WorkspaceGitAction = Static<typeof WorkspaceGitActionSchema>;
export type WorkspaceTerminalInfo = Static<typeof WorkspaceTerminalInfoSchema>;
export type WorkspaceBrowserStatus = Static<typeof WorkspaceBrowserStatusSchema>;
export type WorkspaceBrowserEvent = Static<typeof WorkspaceBrowserEventSchema>;
export type WorkspaceMethod = keyof typeof WorkspaceMethods;
export type WorkspaceParams<M extends WorkspaceMethod> = Static<(typeof WorkspaceMethods)[M]['params']>;
export type WorkspaceResult<M extends WorkspaceMethod> = Static<(typeof WorkspaceMethods)[M]['result']>;
export type WorkspaceEventName = keyof typeof WorkspaceEventSchemas;
export type WorkspaceEventData<E extends WorkspaceEventName> = Static<(typeof WorkspaceEventSchemas)[E]>;

export function parseWorkspaceParams<M extends WorkspaceMethod>(method: M, value: unknown): WorkspaceParams<M> {
  return parseSchema<(typeof WorkspaceMethods)[M]['params']>(WorkspaceMethods[method].params, value);
}
export function parseWorkspaceResult<M extends WorkspaceMethod>(method: M, value: unknown): WorkspaceResult<M> {
  return parseSchema<(typeof WorkspaceMethods)[M]['result']>(WorkspaceMethods[method].result, value);
}

const error = Type.Object({ code: NameSchema, message: DiagnosticTextSchema, retryable: Type.Boolean() });
export type WorkspaceRequest<M extends WorkspaceMethod = WorkspaceMethod> = { [K in M]: {
  type: 'request'; id: string; method: K; params: WorkspaceParams<K>;
} }[M];
export type WorkspaceResponse<M extends WorkspaceMethod = WorkspaceMethod> = { [K in M]: {
  type: 'response'; re: string; method: K;
} & (
  | ({ outcome: 'accepted'; result: WorkspaceResult<K> } & (K extends 'terminal.write' ? { output?: WorkspaceEventData<'terminal.data'> } : unknown))
  | { outcome: 'rejected'; error: Static<typeof error> }
) }[M];
export type WorkspaceEvent<E extends WorkspaceEventName = WorkspaceEventName> = { [K in E]: {
  type: 'event'; event: K; data: WorkspaceEventData<K>;
} }[E];
export type WorkspaceFrame = WorkspaceRequest | WorkspaceResponse | WorkspaceEvent;

export const WorkspaceFrameSchema = deferredUnion<WorkspaceFrame>(3 * Object.keys(WorkspaceMethods).length + Object.keys(WorkspaceEventSchemas).length, () => [
  ...Object.entries(WorkspaceMethods).flatMap(([name, { params, result }]) => {
    const reply = { type: Type.Literal('response'), re: IdSchema, method: Type.Literal(name) };
    const accepted = { ...reply, outcome: Type.Literal('accepted'), result };
    return [Type.Object({ type: Type.Literal('request'), id: IdSchema, method: Type.Literal(name), params }),
      name === 'terminal.write' ? Type.Object({ ...accepted, output: Type.Optional(WorkspaceEventSchemas['terminal.data']) }) : Type.Object(accepted),
      Type.Object({ ...reply, outcome: Type.Literal('rejected'), error })];
  }),
  ...Object.entries(WorkspaceEventSchemas).map(([event, data]) => Type.Object({ type: Type.Literal('event'), event: Type.Literal(event), data })),
], { 'x-maxEncodedBytes': WORKSPACE_LIMITS.frameBytes });
export function parseWorkspaceFrame(value: unknown): WorkspaceFrame {
  return parseSchema(WorkspaceFrameSchema, value);
}

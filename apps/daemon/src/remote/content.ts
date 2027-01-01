import { homedir } from 'node:os';
import { basename, dirname, isAbsolute, relative, sep, win32 } from 'node:path';
import type { AgentRuntimeTask } from '@felan-ai/agent-core';
import type { TSchema } from 'typebox';
import { Value } from 'typebox/value';
import {
  KnownSessionChangeSchema, LIMITS, PUBLISHED_CHANGE_TYPES, PUBLISHED_TOOL_OUTPUT_CHARACTERS, PUBLICATION_LIMITS, PublishedSessionSchema, PublishedTaskDetailSchema, ROW_SCHEMA_VERSION,
  isPublishedChangeType, parsePublishedEvent, parsePublishedSession, parseSchema,
  type KnownSessionChange, type Process, type PublishedEvent, type PublishedProcess, type PublishedSession, type PublishedSkill, type PublishedTask, type PublishedTaskDetail, type SessionSnapshot,
} from '@felan-ai/session-protocol';
import { wellFormed } from '../daemon/message-sanitize.js';
import type { LoadedSkill } from '../daemon/projection.js';
import { redact } from '../logger.js';

export type PublishedChange = Extract<KnownSessionChange, { type: typeof PUBLISHED_CHANGE_TYPES[number] }>;
export interface PublicationEntry { seq: number; rev: number; occurredAt: number; change: PublishedChange }
export type PublishedSessionInput = Pick<SessionSnapshot, 'session' | 'parent' | 'cwd' | 'title' | 'state' | 'run' | 'git'> & {
  shared: boolean; lastActivity?: number; home?: string; skills?: readonly LoadedSkill[]; processes?: readonly Process[];
  tasks?: readonly AgentRuntimeTask[];
};

type Schema = TSchema & {
  anyOf?: Schema[]; properties?: Record<string, Schema>; items?: Schema; minLength?: number; maxLength?: number;
  enum?: unknown[]; const?: unknown; 'x-jsonValue'?: boolean; 'x-maxBytes'?: number;
  patternProperties?: Record<string, Schema>; additionalProperties?: boolean | Schema;
};
type ObjectValue = Record<string, unknown>;
interface TextLeaf { parent: ObjectValue; key: string; min: number; value: string; order: number }
const identityKeys = new Set(['id', 'entryId', 'parentEntryId', 'session', 'root', 'parent', 'message', 'turnId', 'toolCallId', 'optionId', 'choices', 'responder', 'attachment', 'user', 'command', 'source', 'actionId', 'dependency']);

function prefix(value: string, length: number): string {
  if (length > 0 && /[\uD800-\uDBFF]/u.test(value[length - 1]!)) length--;
  return value.slice(0, length);
}

function boundedPrefix(value: string, bytes: number, encoded = false): string {
  const size = (text: string) => Buffer.byteLength(encoded ? JSON.stringify(text) : text);
  if (size(value) <= bytes) return value;
  let low = 0; let high = value.length;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (size(prefix(value, middle)) <= bytes) low = middle;
    else high = middle - 1;
  }
  return prefix(value, low);
}

function publishedFolder(cwd: string): string {
  return boundedPrefix(redact(win32.basename(cwd)), 256);
}

export function publishedGitBranch(branch?: string): string | undefined {
  if (branch && !branch.startsWith('/') && !/[:\\\x00-\x20\x7f]/.test(branch) && Buffer.byteLength(branch) <= 1024 && redact(branch) === branch) {
    return branch;
  }
}

function publishedMove(change: PublishedChange): PublishedChange {
  if (change.type !== 'message.completed' || change.message.customType !== 'felan.session-moved.v1') return change;
  const { details, ...message } = change.message;
  const record = (value: unknown) => value && typeof value === 'object' && !Array.isArray(value) ? value as ObjectValue : undefined;
  const place = (value?: ObjectValue) => {
    if (!value || typeof value.cwd !== 'string') return;
    const branch = publishedGitBranch(typeof value.branch === 'string' ? value.branch : undefined);
    return { cwd: publishedFolder(value.cwd) || 'the root folder', ...(branch ? { branch } : {}) };
  };
  const move = record(details);
  const { by, from: originalFrom, to: originalTo } = move ?? {};
  const destination = record(originalTo);
  const from = place(record(originalFrom));
  const to = place(destination);
  const worktree = destination?.worktree;
  const text = from && to ? `Moved from ${from.cwd} to ${to.cwd}.` : 'The session moved to another folder.';
  return { ...change, message: { ...message, content: [{ type: 'text', text }],
    ...(from && to && typeof worktree === 'boolean' && (by === 'user' || by === 'agent') ? { details: { by, from, to: { ...to, worktree } } } : {}) } };
}

function branch(schema: Schema, value: unknown): Schema {
  return schema.anyOf?.find(candidate => Value.Check(candidate, value)) ?? schema;
}

function childSchema(schema: Schema, key: string): Schema {
  return schema.properties?.[key] ?? Object.entries(schema.patternProperties ?? {}).find(([pattern]) => new RegExp(pattern).test(key))?.[1]
    ?? (typeof schema.additionalProperties === 'object' ? schema.additionalProperties : schema);
}

function sanitize(schema: Schema, value: unknown, key = '', free = false): unknown {
  const node = branch(schema, value);
  free ||= node['x-jsonValue'] === true;
  if (typeof value === 'string') {
    const text = value.replaceAll('\0', '\uFFFD');
    if (!free && (Object.hasOwn(node, 'const') || node.enum)) return text;
    // Protocol identities must keep matching across requests, answers and later events.
    if (!free && node['x-maxBytes'] === 128 && identityKeys.has(key)) return boundedPrefix(text, node['x-maxBytes']);
    const secret = /^(?:[\w-]*(?:api[_-]?key|token|secret|password|authorization|credential)[\w-]*)$/iu.test(key);
    const redacted = secret ? '[redacted]' : redact(text);
    return prefix(boundedPrefix(redacted, node['x-maxBytes'] ?? Number.MAX_SAFE_INTEGER), node.maxLength ?? Number.MAX_SAFE_INTEGER);
  }
  if (Array.isArray(value)) return value.map(item => sanitize(node.items ?? node, item, key, free));
  if (value !== null && typeof value === 'object') {
    const record = value as ObjectValue;
    if (record.type === 'image' && typeof record.data === 'string') return { type: 'text', text: '[image omitted]' };
    return Object.fromEntries(Object.entries(record).map(([name, child]) => [name.replaceAll('\0', '\uFFFD'), sanitize(childSchema(node, name), child, name, free)]));
  }
  return value;
}

function textLeaves(schema: Schema, value: unknown, result: TextLeaf[] = [], free = false): TextLeaf[] {
  const node = branch(schema, value);
  free ||= node['x-jsonValue'] === true;
  if (value !== null && typeof value === 'object') {
    for (const [key, child] of Object.entries(value)) {
      const field = Array.isArray(value) ? node.items ?? node : childSchema(node, key);
      const selected = branch(field, child);
      if (typeof child === 'string' && (free || (!Object.hasOwn(selected, 'const') && !selected.enum && selected['x-maxBytes'] === undefined))) {
        result.push({ parent: value as ObjectValue, key, value: child, min: free ? 0 : selected.minLength ?? 0, order: result.length });
      } else textLeaves(field, child, result, free);
    }
  }
  return result;
}

function fit(change: PublishedChange): PublishedChange {
  let bytes = Buffer.byteLength(JSON.stringify(change));
  if (bytes <= PUBLICATION_LIMITS.changeBytes) return change;
  const leaves = textLeaves(KnownSessionChangeSchema as Schema, change)
    .sort((a, b) => Buffer.byteLength(JSON.stringify(b.value)) - Buffer.byteLength(JSON.stringify(a.value)) || a.order - b.order);
  for (const leaf of leaves) {
    const current = Buffer.byteLength(JSON.stringify(leaf.value));
    const minimum = Array.from(leaf.value).slice(0, leaf.min).join('');
    const budget = Math.max(Buffer.byteLength(JSON.stringify(minimum)), current - (bytes - PUBLICATION_LIMITS.changeBytes));
    const next = boundedPrefix(leaf.value, budget, true);
    leaf.parent[leaf.key] = next;
    bytes -= current - Buffer.byteLength(JSON.stringify(next));
    if (bytes <= PUBLICATION_LIMITS.changeBytes) return change;
  }
  // No schema-valid text reduction can represent arbitrarily large structural payloads.
  throw new Error('Published change has too much non-text structure to fit the publication limit.');
}

export function publishableChange(change: KnownSessionChange): PublishedChange | undefined {
  if (!isPublishedChangeType(change.type)) return undefined;
  const sanitized = sanitize(KnownSessionChangeSchema as Schema, publishedMove(change as PublishedChange)) as PublishedChange;
  if (sanitized.type === 'tool.updated') {
    const output = Array.from(sanitized.tool.output);
    if (output.length > PUBLISHED_TOOL_OUTPUT_CHARACTERS) {
      sanitized.tool.output = output.slice(0, PUBLISHED_TOOL_OUTPUT_CHARACTERS).join(''); sanitized.tool.truncated = true;
    }
  }
  return publishedEvent('00000000-0000-0000-0000-000000000000', { seq: 1, rev: 1, occurredAt: 0, change: fit(sanitized) }).change as PublishedChange;
}

export function publishedEvent(session: string, entry: PublicationEntry): PublishedEvent {
  let change = publishedMove(entry.change); let encoded = JSON.stringify(change);
  // Older outbox rows reach this boundary without passing through the current sanitizer.
  if (encoded.includes('\\u0000')) {
    change = sanitize(KnownSessionChangeSchema as Schema, change) as PublishedChange;
    encoded = JSON.stringify(change);
  }
  if (Buffer.byteLength(encoded) > PUBLICATION_LIMITS.changeBytes) throw new Error('Published change exceeds its byte limit.');
  return parsePublishedEvent({ schemaVersion: ROW_SCHEMA_VERSION, session, seq: entry.seq, rev: entry.rev, occurredAt: entry.occurredAt, change });
}

function within(base: string, path: string): string | undefined {
  const inner = relative(base, path);
  return inner && inner !== '..' && !inner.startsWith(`..${sep}`) && !isAbsolute(inner) ? inner.split(sep).join('/') : undefined;
}

// The web shows paths relative to the project or home; anything else keeps only the skill's own directory and file.
function skillPath(filePath: string, cwd: string, home: string): string {
  const project = within(cwd, filePath);
  if (project) return project;
  const user = within(home, filePath);
  return user ? `~/${user}` : `${basename(dirname(filePath))}/${basename(filePath)}`;
}

function publishedSkills(skills: readonly LoadedSkill[], cwd: string, home: string): PublishedSkill[] {
  return skills.slice(0, LIMITS.pageEntries).map(skill => ({ name: boundedPrefix(skill.name, 128), description: boundedPrefix(redact(skill.description), 1024),
    path: boundedPrefix(redact(skillPath(skill.filePath, cwd, home)), 512), scope: skill.scope }));
}

function publishedProcesses(session: string, processes: readonly Process[]): PublishedProcess[] {
  return processes.filter(process => process.session === session)
    .sort((a, b) => Number(b.state === 'running') - Number(a.state === 'running') || b.startedAt - a.startedAt)
    .slice(0, LIMITS.pageEntries)
    .map(process => ({ id: process.id, command: boundedPrefix(redact(process.command), 1024), kind: process.kind, state: process.state, startedAt: process.startedAt,
      ...(process.exitCode === undefined ? {} : { exitCode: process.exitCode }) }));
}

export function publishedTaskDetails(tasks: readonly AgentRuntimeTask[]): PublishedTaskDetail[] {
  const fields = ['description', 'acceptanceCriteria', 'notes', 'result', 'blockedReason'] as const;
  return tasks.slice(0, LIMITS.pageEntries).map(task => {
    const record: ObjectValue = { id: task.id };
    for (const field of fields) if (typeof task[field] === 'string' && task[field].length) record[field] = wellFormed(task[field]);
    const sanitized = sanitize(PublishedTaskDetailSchema as Schema, record) as ObjectValue;
    for (const field of fields) if (sanitized[field] === '') delete sanitized[field];
    return parseSchema(PublishedTaskDetailSchema, sanitized);
  });
}

export function publishedSession(input: PublishedSessionInput): PublishedSession {
  return parsePublishedSession(sanitize(PublishedSessionSchema as Schema, {
    schemaVersion: ROW_SCHEMA_VERSION, session: input.session, ...(input.parent ? { parent: input.parent } : {}),
    directory: publishedFolder(input.cwd), shared: input.shared,
    title: boundedPrefix(redact(input.title), 1024), state: input.state, runState: input.run.state,
    ...(input.lastActivity !== undefined ? { lastActivity: input.lastActivity } : {}),
    ...(input.git ? { git: input.git } : {}),
    ...(input.skills ? { skills: publishedSkills(input.skills, input.cwd, input.home ?? homedir()) } : {}),
    ...(input.processes ? { processes: publishedProcesses(input.session, input.processes) } : {}),
    ...(input.shared && input.tasks ? { tasks: input.tasks.slice(0, LIMITS.pageEntries).map(task => {
      const summary: PublishedTask = { id: task.id, title: wellFormed(task.title), status: task.status, blockedBy: task.blockedBy.slice(0, 32) };
      if (typeof task.priority === 'number' && Number.isSafeInteger(task.priority) && task.priority >= 0 && task.priority <= 4) summary.priority = task.priority;
      if (typeof task.ownerSessionId === 'string' && task.ownerSessionId.length) summary.ownerSessionId = task.ownerSessionId;
      for (const field of ['createdAt', 'updatedAt', 'claimedAt', 'completedAt'] as const) {
        const value = task[field];
        if (typeof value !== 'string') continue;
        const timestamp = Date.parse(value);
        if (Number.isSafeInteger(timestamp) && timestamp >= 0) summary[field] = timestamp;
      }
      return summary;
    }) } : {}),
  }));
}

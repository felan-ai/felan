import { isPublishedChangeType, type PUBLISHED_CHANGE_TYPES, type PublishedEvent } from './publication.js';

type SingletonPart = 'run' | 'queue' | 'model' | 'metadata';
type KeyedPart = 'interaction' | 'tool';
type Part = SingletonPart | KeyedPart;
type Path = readonly string[];
type EndCondition = { readonly path: Path; readonly unless: readonly string[] };
type EndRule = 'never' | 'always' | EndCondition;
type SnapshotRule =
  | { readonly part: null }
  | ({ readonly endsParts?: EndCondition & { readonly parts: readonly Part[] } } & (
    | { readonly part: SingletonPart; readonly end: 'never' }
    | { readonly part: KeyedPart; readonly keyPath: Path; readonly end: EndRule }
  ));
type SnapshotPart = { part: Part; key?: string; ended: boolean; endsParts?: readonly Part[] };

export const SNAPSHOT_RULES_VERSION = 1;

export const SNAPSHOT_RULES = deepFreeze({
  'message.completed': { part: null },
  'tool.updated': { part: 'tool', keyPath: ['tool', 'id'], end: { path: ['tool', 'state'], unless: ['running'] } },
  'run.updated': { part: 'run', end: 'never', endsParts: { parts: ['tool'], path: ['run', 'state'], unless: ['running', 'waiting', 'cancelling'] } },
  'queue.updated': { part: 'queue', end: 'never' },
  'interaction.requested': { part: 'interaction', keyPath: ['interaction', 'id'], end: 'never' },
  'interaction.resolved': { part: 'interaction', keyPath: ['interaction', 'id'], end: 'always' },
  'metadata.updated': { part: 'metadata', end: 'never' },
  'model.updated': { part: 'model', end: 'never' },
  'child.updated': { part: null },
  'stream.completion_only': { part: null },
} as const satisfies Record<(typeof PUBLISHED_CHANGE_TYPES)[number], SnapshotRule>);

export function snapshotPart(change: PublishedEvent['change']): SnapshotPart | undefined {
  if (!isPublishedChangeType(change.type)) return undefined;
  const rule: SnapshotRule = SNAPSHOT_RULES[change.type];
  if (rule.part === null) return undefined;
  const { part, end, endsParts } = rule;
  const result: SnapshotPart = { part, ended: end === 'always' || (typeof end === 'object' && matchesEnd(change, end)) };
  if ('keyPath' in rule) result.key = readString(change, rule.keyPath);
  if (endsParts && matchesEnd(change, endsParts)) result.endsParts = endsParts.parts;
  return result;
}

function matchesEnd(change: PublishedEvent['change'], condition: EndCondition): boolean {
  return !condition.unless.includes(readString(change, condition.path));
}

function readString(value: unknown, path: Path): string {
  for (const segment of path) {
    value = value !== null && typeof value === 'object' && Object.hasOwn(value, segment) ? Reflect.get(value, segment) : undefined;
  }
  if (typeof value !== 'string') throw new TypeError(`Expected a string at ${path.join('.')}`);
  return value;
}

function deepFreeze<T>(value: T): T {
  if (value !== null && typeof value === 'object') {
    for (const child of Object.values(value)) deepFreeze(child);
    Object.freeze(value);
  }
  return value;
}

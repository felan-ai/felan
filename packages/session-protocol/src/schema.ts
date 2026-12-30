import { Type, type Static, type TSchema } from 'typebox';
import { Value } from 'typebox/value';
import { LIMITS, ProtocolValidationError, codePointLength, utf8Bytes } from './limits.js';

export type JsonValue = null | boolean | number | string | JsonValue[] | { [key: string]: JsonValue };

export function enumOf<const T extends readonly [string, ...string[]]>(values: T) {
  return Type.Enum<[...T]>([...values]);
}

const LABEL = { minLength: 1, maxLength: 64, pattern: '^[a-z][a-z0-9_-]*$', 'x-maxBytes': 64 };
export const LabelSchema = Type.String(LABEL);

/**
 * An enum that a later version may extend. A reader takes a value it does not know as `fallback`, so a new value does not
 * make an older reader refuse the data around it.
 */
export function openEnumOf<const T extends readonly [string, ...string[]]>(values: T, fallback: T[number]) {
  return Type.Unsafe<T[number]>(Type.String({ ...LABEL, 'x-openEnum': { values, fallback } }));
}

export const text = (bytes: number, minLength = 0) => Type.String({ minLength, maxLength: bytes, 'x-maxBytes': bytes });
export const unboundedText = (minLength = 0) => Type.String({ minLength });
export const IdSchema = text(LIMITS.idBytes, 1);
export const NameSchema = text(LIMITS.commandBytes, 1);
export const PathSchema = Type.String({ minLength: 1, maxLength: LIMITS.pathBytes, pattern: '^[^\u0000]+$', 'x-maxBytes': LIMITS.pathBytes });
export const AbsolutePathSchema = Type.String({ ...PathSchema, pattern: '^(?:/|[a-zA-Z]:[\\\\/]|\\\\\\\\)[^\u0000]*$' });
export const CounterSchema = Type.Integer({ minimum: 0, maximum: Number.MAX_SAFE_INTEGER });
export const RevisionSchema = CounterSchema;
export const ClientKindSchema = openEnumOf(['tui', 'acp', 'headless', 'voice'] as const, 'headless');
export const ThinkingSchema = enumOf(['off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'] as const);
export const ModelSchema = Type.Object({ provider: IdSchema, id: IdSchema });
export const CursorSchema = text(4096, 1);
export const PageRequestSchema = Type.Object({ cursor: Type.Optional(CursorSchema), limit: Type.Optional(Type.Integer({ minimum: 1 })) });
export const DiagnosticTextSchema = Type.String({ ...text(4096), pattern: '^[^\u0000-\u001f\u007f-\u009f]*$' });
export const JsonValueSchema = Type.Unsafe<JsonValue>(Type.Unknown({ 'x-jsonValue': true }));

export const DaemonTargetSchema = Type.Union([
  Type.Object({ kind: Type.Literal('production') }),
  Type.Object({ kind: Type.Literal('isolated'), runtimeDir: AbsolutePathSchema, fixtureRoot: AbsolutePathSchema }),
]);
export const DaemonIdentitySchema = Type.Object({
  namespaceId: IdSchema, instanceId: IdSchema, agentDir: AbsolutePathSchema,
  rootSet: Type.Array(AbsolutePathSchema, { minItems: 1, uniqueItems: true }),
});
/**
 * Why a daemon stopped serving after an incomplete shutdown. A recoverable block can be retried with a forced stop or restart;
 * otherwise the daemon process (`pid`) must be terminated.
 */
export const HostBlockedSchema = Type.Object({
  recoverable: Type.Boolean(), since: CounterSchema, message: DiagnosticTextSchema,
  step: Type.Optional(NameSchema), session: Type.Optional(IdSchema), pid: Type.Optional(Type.Integer({ minimum: 1, maximum: 2 ** 31 - 1 })),
});
/**
 * A daemon that accepted a `hold` stop or restart while idle. Admission stays closed until a `drain` or `force` stop or
 * restart arrives, or until `until`, when the daemon reopens admission by itself.
 */
export const HostHeldSchema = Type.Object({ action: enumOf(['stop', 'restart'] as const), since: CounterSchema, until: CounterSchema,
  /** Runs held at a step end that the next daemon continues; absent from daemons that hold only while idle. */
  runs: Type.Optional(CounterSchema) });
/** How long a `hold` waits for active runs to reach a step end before the attempt is cancelled. */
export const StepTimeoutSchema = Type.Integer({ minimum: 1, maximum: 600_000 });
export const HostModeSchema = enumOf(['drain', 'force', 'hold'] as const);
export type DaemonTarget = Static<typeof DaemonTargetSchema>;
export type DaemonIdentity = Static<typeof DaemonIdentitySchema>;
export type HostBlocked = Static<typeof HostBlockedSchema>;
export type HostHeld = Static<typeof HostHeldSchema>;

export function assertJson(value: unknown, maxBytes?: number): asserts value is JsonValue {
  inspectJson(value, maxBytes);
}

/** Asserts JSON data and reports whether any array in it has holes. */
function inspectJson(value: unknown, maxBytes?: number): boolean {
  const ancestors = new Set<object>();
  let sparse = false;
  function visit(item: unknown, depth: number): void {
    if (depth > LIMITS.depth) throw new ProtocolValidationError('invalid_request', 'JSON nesting limit exceeded');
    if (item === null || typeof item === 'boolean') return;
    if (typeof item === 'string') {
      if (!wellFormed(item)) throw new ProtocolValidationError('invalid_request', 'Invalid Unicode string');
      return;
    }
    if (typeof item === 'number' && Number.isFinite(item)) return;
    if (typeof item !== 'object' || item === null || ancestors.has(item)) {
      throw new ProtocolValidationError('invalid_request', 'Expected finite, acyclic JSON data');
    }
    if (!Array.isArray(item) && Object.getPrototypeOf(item) !== Object.prototype && Object.getPrototypeOf(item) !== null) {
      throw new ProtocolValidationError('invalid_request', 'Expected plain JSON objects');
    }
    ancestors.add(item);
    const keys = Object.keys(item);
    if (Array.isArray(item) && !isDense(item, keys)) sparse = true;
    for (const key of keys) {
      if (!wellFormed(key) || key === '__proto__') {
        throw new ProtocolValidationError('invalid_request', 'Unsafe JSON property');
      }
      const property = Object.getOwnPropertyDescriptor(item, key)!;
      if (!('value' in property)) throw new ProtocolValidationError('invalid_request', 'Expected JSON data properties');
      visit(property.value, depth + 1);
    }
    ancestors.delete(item);
  }
  visit(value, 0);
  if (maxBytes !== undefined && utf8Bytes(JSON.stringify(value)) > maxBytes) throw new ProtocolValidationError('invalid_request', 'Encoded data limit exceeded');
  return sparse;
}

function isDense(value: readonly unknown[], keys: readonly string[]): boolean {
  return keys.length === value.length && (keys.length === 0 || keys[keys.length - 1] === String(value.length - 1));
}

/**
 * The schema library checks array items with `Array.prototype.every`, which skips holes. A hole reads as `undefined`, so it
 * must fail a typed item; validation sees this copy, and normalization still reads the original value.
 */
function holesAsUndefined(value: unknown): unknown {
  if (Array.isArray(value)) return Array.from(value, holesAsUndefined);
  if (value === null || typeof value !== 'object') return value;
  const result: Record<string, unknown> = {};
  for (const key of Object.keys(value)) result[key] = holesAsUndefined((value as Record<string, unknown>)[key]);
  return result;
}

function check(schema: SchemaNode, value: unknown, sparse: boolean): boolean {
  return Value.Check(schema, sparse ? holesAsUndefined(value) : value);
}

function wellFormed(value: string): boolean {
  return (value as string & { isWellFormed(): boolean }).isWellFormed();
}

type SchemaNode = TSchema & {
  type?: string; const?: unknown; enum?: unknown[]; required?: string[]; maxLength?: number;
  'x-jsonValue'?: boolean; 'x-openEnum'?: { values: readonly string[]; fallback: string }; 'x-maxBytes'?: number; 'x-maxEncodedBytes'?: number; anyOf?: SchemaNode[];
  items?: SchemaNode; properties?: Record<string, SchemaNode>; patternProperties?: Record<string, SchemaNode>;
  additionalProperties?: boolean | SchemaNode;
};

const patterns = new Map<string, RegExp>();

const customSerialization = Symbol('customSerialization');

function copyJson(value: JsonValue): JsonValue {
  if (value === null || typeof value !== 'object') return value === 0 ? 0 : value;
  if ('toJSON' in value) throw customSerialization;
  const keys = Object.keys(value);
  if (Array.isArray(value)) {
    if (!isDense(value, keys)) throw customSerialization;
    const result: JsonValue[] = [];
    for (let index = 0; index < value.length; index++) result.push(copyJson(value[index]!));
    return result;
  }
  const result: Record<string, JsonValue> = {};
  for (const key of keys) result[key] = copyJson(value[key]!);
  return result;
}

function cloneJson(value: JsonValue): JsonValue {
  try { return copyJson(value); }
  catch (error) {
    if (error !== customSerialization) throw error;
    // Sparse arrays and serialization hooks retain JSON.stringify's special handling.
    return JSON.parse(JSON.stringify(value)) as JsonValue;
  }
}

function matchesDiscriminants(schema: SchemaNode, value: unknown): boolean {
  if (schema.anyOf && !schema.anyOf.some(branch => matchesDiscriminants(branch, value))) return false;
  if (Object.hasOwn(schema, 'const') && schema.const !== value) return false;
  if (schema.enum && !schema.enum.includes(value)) return false;
  if (schema.type === 'array' && !Array.isArray(value)) return false;
  if (schema.type === 'object' && (value === null || typeof value !== 'object' || Array.isArray(value))) return false;
  if (schema.type === 'null' && value !== null) return false;
  if (['string', 'boolean', 'number'].includes(schema.type ?? '') && typeof value !== schema.type) return false;
  if (schema.properties && value !== null && typeof value === 'object') {
    if (schema.required?.some(key => !Object.hasOwn(value, key))) return false;
    for (const [key, child] of Object.entries(schema.properties)) {
      if (Object.hasOwn(value, key) && (Object.hasOwn(child, 'const') || child.enum) &&
        !matchesDiscriminants(child, (value as Record<string, unknown>)[key])) return false;
    }
  }
  return true;
}

function selectBranch(schema: SchemaNode, value: unknown, validated: boolean, sparse: boolean): SchemaNode {
  const candidates = (schema.anyOf ?? [schema]).filter(branch => matchesDiscriminants(branch, value));
  if (validated && candidates.length === 1) return candidates[0]!;
  const match = candidates.find(branch => check(branch, value, sparse));
  if (!match) throw new ProtocolValidationError('invalid_request', 'Schema validation failed');
  return match;
}

function enforceLimits(schema: SchemaNode, value: unknown): void {
  const maxBytes = schema['x-maxBytes'];
  if (typeof maxBytes === 'number' && typeof value === 'string') {
    if (utf8Bytes(value) > maxBytes) throw new ProtocolValidationError('invalid_request', 'UTF-8 field limit exceeded');
    // A byte limit above `maxLength` leaves room for multi-byte characters. The protocol counts them as code points, so the
    // result does not depend on how the schema library groups code points into visible characters.
    if (typeof schema.maxLength === 'number' && schema.maxLength < maxBytes && codePointLength(value) > schema.maxLength) {
      throw new ProtocolValidationError('invalid_request', 'Schema validation failed');
    }
  }
  if (typeof schema['x-maxEncodedBytes'] === 'number' && utf8Bytes(JSON.stringify(value)) > schema['x-maxEncodedBytes']) {
    throw new ProtocolValidationError('invalid_request', 'Encoded field limit exceeded');
  }
}

function normalize(schema: SchemaNode, value: unknown, sparse: boolean): unknown {
  enforceLimits(schema, value);
  if (schema['x-jsonValue']) return cloneJson(value as JsonValue);
  const open = schema['x-openEnum'];
  if (open && typeof value === 'string') return open.values.includes(value) ? value : open.fallback;
  if (schema.anyOf) return normalize(selectBranch(schema, value, true, sparse), value, sparse);
  if (Array.isArray(value) && schema.items) return value.map(item => normalize(schema.items!, item, sparse));
  if (schema.type === 'object' && value !== null && typeof value === 'object') {
    const result: Record<string, unknown> = {};
    const patternProperties = Object.entries(schema.patternProperties ?? {});
    for (const key of Object.keys(value)) {
      const child = (value as Record<string, unknown>)[key];
      let childSchema = schema.properties && Object.hasOwn(schema.properties, key) ? schema.properties[key] : undefined;
      for (const [pattern, candidate] of patternProperties) {
        let regex = patterns.get(pattern);
        if (!regex) { regex = new RegExp(pattern); patterns.set(pattern, regex); }
        if (regex.test(key)) { childSchema = candidate; break; }
      }
      if (childSchema) result[key] = normalize(childSchema, child, sparse);
      else if (typeof schema.additionalProperties === 'object') result[key] = normalize(schema.additionalProperties, child, sparse);
      else if (schema.additionalProperties === true) result[key] = cloneJson(child as JsonValue);
    }
    return result;
  }
  return value;
}

export function parseSchema<const S extends TSchema>(schema: S, value: unknown): Static<S> {
  const sparse = inspectJson(value);
  const node = schema as SchemaNode;
  const selected = node.anyOf ? selectBranch(node, value, false, sparse) : node;
  if (!node.anyOf && !check(node, value, sparse)) throw new ProtocolValidationError('invalid_request', 'Schema validation failed');
  if (node !== selected) enforceLimits(node, value);
  return normalize(selected, value, sparse) as Static<S>;
}

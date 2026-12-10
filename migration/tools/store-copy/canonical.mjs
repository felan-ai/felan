import { createHash } from 'node:crypto';

export const digest = value => createHash('sha256').update(value).digest('hex');

const clockFields = new Set([
  'activityAt', 'createdAt', 'updatedAt', 'lastActivity', 'lastAccessAt', 'admittedAt',
  'finishedAt', 'startedAt', 'interruptedAt', 'resolvedAt', 'closedAt', 'retainUntil',
  'expiresAt', 'publishedAt', 'completedAt', 'queuedAt', 'availableAt',
]);

const uuids = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;

/**
 * `names` belongs to one view. It numbers the identifiers that a daemon generates for the interface of an
 * attachment, in the order they appear, so that two daemons agree when they show the same items in the same order.
 */
export function canonical(value, mode, key, names) {
  if (value == null || typeof value !== 'object') {
    if (mode === 'view' && (key === 'cursor' || key === 'nextCursor') && typeof value === 'string') return '<cursor>';
    if (mode === 'view' && names && key === 'id' && typeof value === 'string' && value.startsWith('ui:')) {
      return value.replace(uuids, id => {
        if (!names.has(id)) names.set(id, names.size);
        return `<ui-${names.get(id)}>`;
      });
    }
    if (mode === 'row' && clockFields.has(key) && typeof value === 'number' && value >= 1e12 && value < 1e14) return '<clock>';
    return typeof value === 'bigint' ? { sqliteInteger: value.toString() } : value;
  }
  if (ArrayBuffer.isView(value)) return { sqliteBlob: Buffer.from(value).toString('base64') };
  if (Array.isArray(value)) return value.map(item => canonical(item, mode, undefined, names));
  if (mode === 'view' && (key === 'details' || key === 'data' || key === 'values' || key === 'extensions')) return canonical(value);
  return Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical(value[key], mode, key, names)]));
}

export function rowData(row) {
  let data = row.data;
  if (typeof data === 'string') {
    try { data = canonical(JSON.parse(data), 'row'); } catch { /* Keep malformed data in the comparison. */ }
  }
  return canonical('data' in row ? { ...row, data } : row);
}

const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i;
export const sessionLabel = value => typeof value === 'string'
  ? uuid.test(value) ? value : `id-${digest(value).slice(0, 16)}` : '_';

const types = value => value === undefined ? 'missing' : value === null ? 'null' : Array.isArray(value) ? 'array' : typeof value;
export function summary(value) {
  const type = types(value);
  if (type === 'missing') return 'missing';
  const length = type === 'string' ? Buffer.byteLength(value) : type === 'array' ? value.length
    : type === 'object' ? Object.keys(value).length : Buffer.byteLength(JSON.stringify(value));
  return `${type}, ${length}, ${digest(JSON.stringify(value)).slice(0, 8)}`;
}

const fields = new Set(`agentDir attachmentId available branch bytes catalog change children code command content controllable cwd cursor
 data details digest effective entries expiresAt error executionsGeneration exitCode frame format generation history id instanceId instructions interactions kind lastActivity
 leafId message messageClass messages mode model name namespace namespaceId nextOffset offset ord origin outcome output outputOffset parent
 parentEntryId path payload piPath policy presentation preview processes profile queue reference resourceId residency result rev revision role root rootSet run
 seq session snapshot startIdentity state stopReason storeId summary text thinking timestamp title tool tools type updatedAt value values v writable`.trim().split(/\s+/));

function pointerPart(key, array) {
  if (array || fields.has(key)) return key;
  return `~0key-${digest(key).slice(0, 12)}`;
}

/** Appends every differing value to `found`, in document order, until it holds `limit` of them. */
export function differences(left, right, pointer = '', found = [], limit = Infinity) {
  if (found.length >= limit || Object.is(left, right)) return found;
  const type = types(left);
  if (type !== types(right) || (type !== 'object' && type !== 'array')) { found.push({ pointer, left, right }); return found; }
  const keys = type === 'array' ? Array.from({ length: Math.max(left.length, right.length) }, (_, index) => String(index))
    : [...new Set([...Object.keys(left), ...Object.keys(right)])].sort();
  for (const key of keys) {
    differences(Object.hasOwn(left, key) ? left[key] : undefined, Object.hasOwn(right, key) ? right[key] : undefined,
      `${pointer}/${pointerPart(key, type === 'array')}`, found, limit);
    if (found.length >= limit) break;
  }
  return found;
}

export const firstDifference = (left, right, pointer = '') => differences(left, right, pointer, [], 1)[0];

/** The pointer with array positions and key digests replaced, so that the same field of many records counts as one kind. */
export const pointerKind = pointer => pointer.replace(/\/\d+(?=\/|$)/g, '/N').replace(/~0key-[0-9a-f]{12}/g, '~0key');

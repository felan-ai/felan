import { protocol as p, resolveSchema } from './reference.mjs';
import { encode } from './values.mjs';

const uuid = /^[a-f\d]{8}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{12}$/i;
const record = value => value !== null && typeof value === 'object' && !Array.isArray(value) && !Object.hasOwn(value, '$felan');
const string = value => typeof value === 'string' || ['repeat', 'utf16le', 'deflate-utf16le'].includes(value?.$felan?.[0]);
const object = properties => ({ type: 'object', properties, required: Object.keys(properties) });

function subjects(fn, args, local) {
  const [a, b] = args;
  if (fn === 'parseSchema') return [[1, resolveSchema(a, local)]];
  if (fn === 'parseOperationResult') return [[1, p.ResultSchemas[a]]];
  if (fn === 'parseServerEnvelope' && a?.outcome === 'accepted' && b) return [[0, object({ v: { const: 1 }, re: p.IdSchema, outcome: { const: 'accepted' }, result: p.ResultSchemas[b] })]];
  const byArgument = {
    compareRequestPayload: [[1, p.ClientEnvelopeSchema], [0, p.ClientEnvelopeSchema]],
    canonicalRequestPayload: [[0, p.ClientEnvelopeSchema]], classifyTextDelta: [[1, p.TextStreamEventSchema], [0, p.ActiveStreamSchema]],
    validateUiAction: [[1, p.UiActionRequestSchema], [0, p.UiPresentationSchema]],
    validateInteractionAnswer: [[1, p.InteractionAnswerSchema], [0, p.InteractionSchema]],
    validateUiFormAnswer: [[1, p.UiFormAnswerSchema], [0, p.UiFormSchema]],
    validatePrompt: [[0, p.PromptSchema]], readMessageDisplay: [[0, object({ [p.MESSAGE_DISPLAY_KEY]: p.MessageDisplaySchema })]],
    trimSnapshotLists: [[0, object({ tools: p.SessionSnapshotSchema.properties.tools, processes: p.SessionSnapshotSchema.properties.processes, children: p.SessionSnapshotSchema.properties.children })]],
    assertJson: [[0, p.JsonValueSchema]],
  };
  return byArgument[fn] ?? [[0, p[`${fn.replace(/^parse/, '')}Schema`]]];
}

function matchesLiteral(schema, value) {
  return (!Object.hasOwn(schema, 'const') || schema.const === value) && (!schema.enum || schema.enum.includes(value));
}

function matchesShape(schema, value) {
  if (!matchesLiteral(schema, value)) return false;
  if (schema.type === 'string') return string(value);
  if (schema.type === 'integer') return Number.isInteger(value);
  if (schema.type === 'array') return Array.isArray(value) || value?.$felan?.[0] === 'deflate-array';
  if (schema.type === 'null') return value === null;
  if (schema.type !== 'object') return !schema.type || typeof value === schema.type;
  if (!record(value) || schema.required?.some(k => !Object.hasOwn(value, k))) return false;
  return Object.entries(schema.properties ?? {}).every(([k, child]) => !Object.hasOwn(value, k) || matchesLiteral(child, value[k]));
}

function branch(schema, value) {
  if (!schema?.anyOf) return schema;
  for (const candidate of schema.anyOf) {
    const node = branch(candidate, value);
    if (node && matchesShape(node, value)) return node;
  }
}

function* walk(value, schema, path) {
  const node = branch(schema, value);
  yield { value, node, path };
  if (Array.isArray(value)) {
    for (const [i, child] of value.entries()) yield* walk(child, node?.items, [...path, i]);
  } else if (record(value)) {
    for (const [key, child] of Object.entries(value)) yield* walk(child, node?.properties?.[key], [...path, key]);
  }
}

function replace(value, [key, ...rest], change) {
  if (key === undefined) return change(value);
  const clone = Array.isArray(value) ? [...value] : { ...value };
  Object.defineProperty(clone, key, { value: replace(clone[key], rest, change), enumerable: true, writable: true, configurable: true });
  return clone;
}

function nested(depth) {
  let value = null;
  while (depth-- > 0) value = { x: value };
  return value;
}

const samples = new Map();
function atBytes(size, prefix) {
  const key = `${prefix}:${size}`;
  if (!samples.has(key)) {
    const n = size - prefix.length;
    samples.set(key, encode(prefix + 'é'.repeat(Math.floor(n / 2)) + 'a'.repeat(n % 2)));
  }
  return samples.get(key);
}

export function* derive({ fn, args, expect }, local) {
  if (fn === 'JsonLineDecoder') {
    if (!expect.value.every(step => step.ok)) return;
    for (const [label, raw] of [ ['type', '[]'], ['extra', '{"future":true}'], ['surrogate', '{"x":"\\ud800"}'],
      ['depth32', JSON.stringify(nested(32))], ['depth33', JSON.stringify(nested(33))] ]) {
      yield [label, [...args, ['push', encode(new TextEncoder().encode(`${raw}\n`))], ['finish']]];
    }
    return;
  }
  const fields = subjects(fn, args, local).flatMap(([i, schema]) => [...walk(args[i], schema, [i])]);
  const primary = fields[0];
  yield ['type', replace(args, primary.path, v => v === null ? false : null)];
  const obj = fields.find(f => record(f.value));
  if (obj) yield ['extra', replace(args, obj.path, v => ({ ...v, futureContractField: true }))];
  const required = fields.find(f => f.node?.required?.some(k => record(f.value) && Object.hasOwn(f.value, k)));
  if (required) {
    const key = required.node.required.find(k => Object.hasOwn(required.value, k));
    yield ['missing', replace(args, required.path, v => Object.fromEntries(Object.entries(v).filter(([k]) => k !== key)))];
  }
  const discriminator = fields.find(f => typeof f.value === 'string' && (f.node?.enum || typeof f.node?.const === 'string' || ['kind', 'op', 'outcome', 'type'].includes(f.path.at(-1))));
  if (discriminator) yield ['discriminator', replace(args, discriminator.path, () => 'future.unknown')];
  const text = fields.find(f => string(f.value));
  if (text) yield ['surrogate', replace(args, text.path, () => encode('\ud800'))];
  const testedLimits = new Set();
  for (const { path, value, node } of fields) {
    const limit = node?.['x-maxBytes'] ?? node?.maxLength;
    if (!string(value) || !Number.isSafeInteger(limit) || limit < 2 || testedLimits.has(limit)) continue;
    testedLimits.add(limit);
    const prefix = node.pattern?.startsWith('^(?:/') ? '/' : '';
    for (const size of [limit, limit + 1]) yield [`bytes${size}`, replace(args, path, () => atBytes(size, prefix))];
  }
  const id = fields.find(f => typeof f.value === 'string' && uuid.test(f.value));
  if (id) for (const [label, transform] of [['uuid-upper', s => s.toUpperCase()], ['uuid-lower', s => s.toLowerCase()]]) yield [label, replace(args, id.path, transform)];
  const version = fields.find(f => typeof f.value === 'number' && ['v', 'protocol', 'control', 'schemaVersion', 'rowSchemaVersion', 'supportedProtocol'].includes(f.path.at(-1)));
  if (version) yield ['version', replace(args, version.path, v => v + 1)];
  const json = fields.find(f => f.node?.['x-jsonValue']);
  if (json || obj || Array.isArray(primary.value)) {
    const parent = json ?? obj ?? primary;
    for (const depth of [32, 33]) {
      const shape = nested(depth - parent.path.length + (json ? 1 : 0));
      yield [`depth${depth}`, replace(args, parent.path, v => json ? shape : Array.isArray(v) ? [...v, shape] : { ...v, futureDepth: shape })];
    }
  }
}

export function* examples() {
  const args = {
    enumOf: [[['first', 'second']], [[]]], text: [[128], [3, 1]], unboundedText: [[], [1]],
    isPublishedChangeType: [['message.completed'], ['future.change']], stopReasonOf: [['stop'], ['future']],
    parseHostTokenRequest: [[{ installId: '01234567-abcd-7000-8000-0123456789ab', name: 'host', daemonVersion: '1', protocol: 1, rowSchemaVersion: 1 }], [{}]],
    validatePrompt: [[{ text: '', attachments: [{ type: 'image', mimeType: 'image/png', data: 'YQ==' }] }], [{ attachments: [{ type: 'image', mimeType: 'image/png', data: 'bad' }] }]],
    validateUiMarkdown: [['[example](https://example.test)'], ['[bad](relative)'], ['<b>bad</b>']],
    assertJson: [['é', 4], ['éa', 4]], validateBase64: [['YQ==', 1], ['YWI=', 1]],
  };
  for (const [fn, examples] of Object.entries(args)) for (const values of examples) yield [fn, values];
}

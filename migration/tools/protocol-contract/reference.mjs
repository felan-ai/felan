import { createHash } from 'node:crypto';
import * as protocol from '../../../original/packages/session-protocol/dist/index.js';
import { decode, encode, tag } from './values.mjs';

export { protocol };
export const functions = Object.keys(protocol).filter(k => typeof protocol[k] === 'function');
export const schemas = Object.keys(protocol).filter(k => k.endsWith('Schema') && !functions.includes(k));
export const operations = Object.keys(protocol.OPERATION_CATALOG);
export const hash = data => createHash('sha256').update(data).digest('hex');
const schemaRefs = new Map();
const byName = new Map();
for (const [name, schema] of [...schemas.map(k => [k, protocol[k]]), ...['OperationSchemas', 'ResultSchemas'].flatMap(table => operations.map(op => [`${table}.${op}`, protocol[table][op]]))]) {
  if (!schemaRefs.has(schema)) schemaRefs.set(schema, name);
  byName.set(name, schema);
}

const equivalent = new Map([...byName].reverse().map(([name, schema]) => [JSON.stringify(schema), name]));

export function registerSchema(schema, local) {
  let name = schemaRefs.get(schema);
  if (!name) {
    const json = JSON.stringify(schema);
    if (equivalent.has(json)) return tag('schema', equivalent.get(json));
    name = `test.${hash(json).slice(0, 16)}`;
    local[name] = JSON.parse(json);
  }
  return tag('schema', name);
}

export function resolveSchema(ref, local) {
  const name = ref.$felan?.[1];
  if (ref.$felan?.[0] !== 'schema' || !byName.has(name) && !Object.hasOwn(local, name)) throw new Error(`Unknown schema ${name}`);
  return byName.get(name) ?? local[name];
}

export function errorFields(error) {
  return { name: error.name, code: encode(error.code), message: error.message };
}

export function observe(action, convert = encode) {
  let value;
  try { value = action(); } catch (error) { return { ok: false, error: errorFields(error) }; }
  return { ok: true, value: convert(value) };
}

export function resultValue(fn, value) {
  if (fn === 'ProtocolValidationError') return errorFields(value);
  if (['text', 'unboundedText', 'enumOf'].includes(fn)) return encode(JSON.parse(JSON.stringify(value)));
  return encode(value);
}

export function replay(fn, args, local) {
  if (fn === 'JsonLineDecoder') {
    const decoder = new protocol.JsonLineDecoder();
    const results = args.map(([method, ...values]) => {
      if (!['push', 'finish'].includes(method)) throw new Error(`Unknown decoder method ${method}`);
      const input = values.map(v => decode(v));
      const step = observe(() => decoder[method](...input));
      if (method === 'push') input[0].fill(0);
      return step;
    });
    return { ok: true, value: results };
  }
  const input = args.map((v, i) => i === 0 && fn === 'parseSchema' ? resolveSchema(v, local) : decode(v));
  return observe(() => fn === 'ProtocolValidationError' ? new protocol.ProtocolValidationError(...input) : protocol[fn](...input), v => resultValue(fn, v));
}

import { fileURLToPath } from 'node:url';
import { functions, operations, protocol, schemas } from './reference.mjs';

export const contract = fileURLToPath(new URL('../../../contract/protocol-v1', import.meta.url));
export const original = fileURLToPath(new URL('../../../original/', import.meta.url));
export const inventory = Object.fromEntries([
  ...schemas.map(name => [`schema/${name}.json`, protocol[name]]),
  ['schema/operations.json', Object.fromEntries(operations.map(op => [op, {
    catalog: protocol.OPERATION_CATALOG[op], params: protocol.OperationSchemas[op], result: protocol.ResultSchemas[op],
  }]))],
  ['constants.json', Object.fromEntries(Object.entries(protocol).filter(([k]) => !schemas.includes(k) && !functions.includes(k)))],
]);

export function checkCoverage(cases) {
  for (const fn of functions) if (!cases.get(fn)?.length) throw new Error(`Missing cases: ${fn}`);
  for (const fn of ['parseClientEnvelope', 'parseServerEnvelope', 'parseOperationResult']) {
    const found = new Set(cases.get(fn).map(({ args, expect }) => {
      const op = fn === 'parseClientEnvelope' ? args[0]?.op : fn === 'parseServerEnvelope' ? args[1] : args[0];
      return `${op}/${expect.ok}`;
    }));
    for (const op of operations) for (const ok of [true, false]) if (!found.has(`${op}/${ok}`)) throw new Error(`Missing ${fn} ${op} ok=${ok}`);
  }
}

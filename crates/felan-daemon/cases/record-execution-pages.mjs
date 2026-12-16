import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { createSessionExecutions } from '../../../original/apps/daemon/dist/daemon/session-executions.js';

const row = (id, minute) => ({ executionId: id, sessionId: id, parentSessionId: 'root', status: 'running', createdAt: `2026-08-24T00:0${minute}:00.000Z` });
const original = [row('a', 1), row('b', 2), row('c', 3), row('d', 4)];
const changed = [original[0], {
  ...original[1], status: 'completed', completedAt: '2026-08-24T00:06:00.000Z',
  usage: { input: 9, output: 9, cacheRead: 0, cacheWrite: 0, cacheWrite1h: 0, cost: 1 },
}, ...original.slice(2), row('e', 5)];

async function capture() {
  let rows = original;
  const service = createSessionExecutions({ listExecutions: () => rows }, { id: 'root', root: 'root' });
  const list = (cursor, includeDescendants = true) => service.executions({ limit: 2, cursor, includeDescendants });
  const outcome = async (result) => {
    try {
      const { items, nextCursor } = await result;
      return { ids: items.map(item => item.id), hasMore: nextCursor !== undefined };
    } catch (error) {
      return { error: error.code };
    }
  };
  const first = await list();
  assert(first.nextCursor);
  const firstResult = await outcome(Promise.resolve(first));
  rows = changed;
  const second = await list(first.nextCursor);
  assert(second.nextCursor);
  const secondResult = await outcome(Promise.resolve(second));
  const third = await outcome(list(second.nextCursor));
  const wrongScope = await outcome(list(first.nextCursor, false));
  const [body, signature] = first.nextCursor.split('.');
  const tampered = await outcome(list(`${body}.${signature[0] === 'A' ? 'B' : 'A'}${signature.slice(1)}`));
  rows = rows.filter(item => item.executionId !== 'b');
  const missing = await outcome(list(first.nextCursor));
  return { original, changed, expected: { first: firstResult, second: secondResult, third, wrongScope, tampered, missing } };
}

const [action, flag, daemon, ...extra] = process.argv.slice(2);
assert(!extra.length && ['record', 'compare'].includes(action) && flag === '--daemon' && daemon === 'ts');
const reference = new URL('../tests/executions/page-reference.json', import.meta.url);
const actual = await capture();
if (action === 'record') {
  assert.deepEqual(actual, await capture());
  writeFileSync(reference, JSON.stringify(actual, null, 2) + '\n', { flag: 'wx' });
} else {
  assert.deepEqual(actual, JSON.parse(readFileSync(reference, 'utf8')));
}
console.log(`execution-pages ${action === 'record' ? 'verified twice' : 'matched'}`);

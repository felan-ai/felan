import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { contract, inventory, checkCoverage } from './inventory.mjs';
import { functions, hash, operations, replay } from './reference.mjs';

const read = name => readFileSync(join(contract, name), 'utf8');
assert.deepEqual(readdirSync(join(contract, 'schema')).sort(), Object.keys(inventory).filter(k => k.startsWith('schema/')).map(k => k.slice(7)).sort());
for (const [name, value] of Object.entries(inventory)) assert.equal(read(name), JSON.stringify(value, null, 2) + '\n', `Stale ${name}`);
assert.deepEqual(readdirSync(join(contract, 'cases')).sort(), functions.map(f => `${f}.jsonl`).sort());
const local = JSON.parse(read('test-schemas.json'));
const cases = new Map();
let total = 0;
for (const fn of functions) {
  const ids = new Set();
  const rows = read(`cases/${fn}.jsonl`).trimEnd().split('\n').map(line => JSON.parse(line));
  for (const row of rows) {
    const key = hash(JSON.stringify(row.args)).slice(0, 20);
    assert(row.fn === fn && row.id.startsWith(`${fn}/`) && row.id.endsWith(`/${key}`) && !ids.has(key), `Invalid case ID: ${row.id}`);
    ids.add(key);
    const actual = replay(fn, row.args, local);
    assert.equal(JSON.stringify(actual) === JSON.stringify(row.expect), true, `Reference result differs: ${row.id}`);
    total++;
  }
  cases.set(fn, rows);
}
checkCoverage(cases);
console.log(`Passed ${total}/${total} cases for ${functions.length} functions. Valid and invalid requests, responses and results cover all ${operations.length} operations.`);

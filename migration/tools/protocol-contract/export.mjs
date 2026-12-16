import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { derive, examples } from './derive.mjs';
import { contract, checkCoverage, inventory, original } from './inventory.mjs';
import { functions, hash, operations, protocol, replay, schemas } from './reference.mjs';

function capture() {
  const dir = mkdtempSync('/tmp/felan-protocol-contract-');
  try {
    const child = spawnSync(process.execPath, [join(original, 'node_modules/vitest/vitest.mjs'), 'run', '--config', join(import.meta.dirname, 'capture.config.mjs'), '--configLoader', 'native', '--reporter', 'dot'], {
      cwd: original, env: { ...process.env, FELAN_PROTOCOL_CAPTURE: dir }, stdio: 'inherit',
    });
    if (child.error) throw child.error;
    if (child.status !== 0) throw new Error(`Capture failed: ${child.status ?? child.signal}`);
    const files = readdirSync(dir).filter(p => p.endsWith('.jsonl')).sort();
    const rows = [];
    const local = {};
    for (const file of files) {
      Object.assign(local, JSON.parse(readFileSync(join(dir, file.replace(/\.jsonl$/, '.schemas')), 'utf8')));
      for (const line of readFileSync(join(dir, file), 'utf8').trim().split('\n').filter(Boolean)) {
        rows.push({ ...JSON.parse(line), source: `suite/${file.replace('.test.ts.jsonl', '')}` });
      }
    }
    return { rows, local, fileCount: files.length };
  } finally { rmSync(dir, { recursive: true, force: true }); }
}

const { rows, local, fileCount } = capture();
const seen = new Map(functions.map(fn => [fn, new Map()]));
function add(source, fn, args, expected) {
  const key = hash(JSON.stringify(args)).slice(0, 20);
  const prior = seen.get(fn).get(key);
  if (prior) {
    assert.deepEqual(prior.args, args);
    if (expected) assert.equal(JSON.stringify(prior.expect), JSON.stringify(expected));
    return prior;
  }
  const expect = replay(fn, args, local);
  const id = `${fn}/${source}/${key}`;
  if (expected) assert.equal(JSON.stringify(expect), JSON.stringify(expected), `Replay differs from captured call ${id}`);
  const row = { id, fn, args, expect };
  seen.get(fn).set(key, row);
  return row;
}

for (const { source, fn, args, expect } of rows) add(source, fn, args, expect);
for (const [fn, args] of examples()) add('example', fn, args);
for (const op of operations) {
  const request = rows.find(row => row.fn === 'parseClientEnvelope' && row.expect.ok && row.args[0]?.op === op)?.args[0];
  const result = rows.find(row => row.fn === 'parseOperationResult' && row.expect.ok && row.args[0] === op)?.args[1];
  assert(request && result !== undefined, `No suite fixture for ${op}`);
  for (const valid of [true, false]) {
    const label = `operation/${op}/${valid ? 'valid' : 'invalid'}`;
    const body = valid ? result : null;
    const cases = [
      ['parseClientEnvelope', [valid ? request : { ...request, params: null }]],
      ['parseOperationResult', [op, body]],
      ['parseServerEnvelope', [{ v: protocol.PROTOCOL_VERSION, re: request.id, outcome: 'accepted', result: body }, op]],
    ];
    for (const [fn, args] of cases) assert.equal(add(label, fn, args).expect.ok, valid, `${fn}: ${label}`);
  }
}
for (const cases of seen.values()) {
  for (const row of [...cases.values()]) {
    if (row.expect.ok) for (const [label, args] of derive(row, local)) add(`derived/${label}/${row.id.split('/').at(-1)}`, row.fn, args);
  }
}

const cases = new Map([...seen].map(([fn, records]) => [fn, [...records.values()].sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0)]));
checkCoverage(cases);
const write = (name, data) => writeFileSync(join(contract, name), data);
mkdirSync(join(contract, 'schema'), { recursive: true });
mkdirSync(join(contract, 'cases'), { recursive: true });
for (const [name, value] of Object.entries({ ...inventory, 'test-schemas.json': local })) write(name, JSON.stringify(value, null, 2) + '\n');
const counts = [['Function', 'Suite inputs', 'All cases'], ['---', '---:', '---:']];
let captured = 0, total = 0;
for (const [fn, records] of cases) {
  write(`cases/${fn}.jsonl`, records.map(row => JSON.stringify(row)).join('\n') + '\n');
  const suite = records.filter(r => r.id.startsWith(`${fn}/suite/`)).length;
  counts.push([`\`${fn}\``, suite, records.length]);
  captured += suite; total += records.length;
}
counts.push(['Total', captured, total]);
const template = readFileSync(join(import.meta.dirname, 'format.md'), 'utf8');
write('README.md', template + `\n## Counts\n\nThe ${fileCount} test files supplied ${captured} distinct calls or decoder sequences. The export contains ${schemas.length} schemas, ${operations.length} operations and ${total} cases.\n\n` + counts.map(row => `| ${row.join(' | ')} |`).join('\n') + '\n');
console.log(`Exported ${total} cases for ${cases.size} functions.`);

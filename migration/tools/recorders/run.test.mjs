import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { compareOutputs, conflicts, createScratch, execute, firstDifference, missingInputs, normalize, repo, schedule, validateManifest, withSlot, main } from './run.mjs';
import { checkInventory } from './inventory.mjs';

function fixture(t) {
  const root = realpathSync(mkdtempSync('/tmp/felan-recorder-test-'));
  t.after(() => rmSync(root, { force: true, recursive: true }));
  const write = (path, text) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  mkdirSync(join(root, 'original'));
  return { root, write };
}

const entry = (overrides = {}) => ({ id: 'example/record', crate: 'example', script: 'crates/example/tests/record.mjs', args: [], cwd: '.', needs: ['node'], writes: ['crates/example/tests/data.json'], replays: [{ crate: 'example', target: 'recorded' }], resources: [], values: [], ...overrides });

test('every crate script has a manifest entry', () => {
  const manifest = JSON.parse(readFileSync(new URL('manifest.json', import.meta.url)));
  assert.ok(validateManifest(repo, manifest) > 150);
});

test('the README lists the current recordings and their replay targets', () => {
  checkInventory();
});

test('a new writer cannot be forgotten', t => {
  const { root, write } = fixture(t);
  write('crates/example/tests/record.mjs', '');
  write('crates/example/tests/new.py', '');
  assert.throws(() => validateManifest(root, { version: 1, recorders: [entry()], supportScripts: [] }), /Scripts absent from manifest:\ncrates\/example\/tests\/new.py/);
});

test('manifest rejects repeated scripts, escaping output and dependency cycles', t => {
  const { root, write } = fixture(t);
  write('crates/example/tests/record.mjs', '');
  const manifest = recorders => ({ version: 1, recorders, supportScripts: [] });
  assert.throws(() => validateManifest(root, { ...manifest([entry()]), supportScripts: [{ script: entry().script }] }), /repeated script/);
  assert.throws(() => validateManifest(root, manifest([entry({ writes: ['../outside'] })])), /Invalid output/);
  write('crates/example/tests/other.mjs', '');
  assert.throws(() => validateManifest(root, manifest([entry({ after: ['other'] }), entry({ id: 'other', script: 'crates/example/tests/other.mjs', after: [entry().id] })])), /dependency cycle/);
});

test('scratch imports resolve into original while writes stay in the copy', async t => {
  const { root, write } = fixture(t);
  write('original/reference.mjs', 'export const original = import.meta.url;\n');
  write(entry().script, `import { writeFileSync } from 'node:fs';
import { original } from '../../../original/reference.mjs';
writeFileSync(new URL('data.json', import.meta.url), JSON.stringify({ original, recorder: import.meta.url }));
`);
  write(entry().writes[0], '{"checkedIn":true}\n');
  write('untracked.txt', 'not copied');
  const scratch = createScratch(root, [entry().script, ...entry().writes]);
  t.after(scratch.cleanup);
  const result = await execute(scratch.copy, scratch.directory, entry());
  assert.equal(result.class, undefined);
  const recorded = JSON.parse(readFileSync(join(scratch.copy, entry().writes[0])));
  assert.equal(recorded.original, `file://${root}/original/reference.mjs`);
  assert.ok(recorded.recorder.startsWith(`file://${scratch.copy}/`));
  assert.equal(readFileSync(join(root, entry().writes[0]), 'utf8'), '{"checkedIn":true}\n');
  assert.equal(existsSync(join(scratch.copy, 'untracked.txt')), false);
});

test('a planted change reports the file and first changed line and column', t => {
  const { root, write } = fixture(t);
  write('crates/example/tests/data.json', '{\n  "value": 10\n}\n');
  const scratch = createScratch(root, entry().writes);
  t.after(scratch.cleanup);
  assert.equal(compareOutputs(root, scratch.copy, entry()).class, 'reproduces');
  writeFileSync(join(scratch.copy, entry().writes[0]), '{\n  "value": 11\n}\n');
  const result = compareOutputs(root, scratch.copy, entry());
  assert.equal(result.class, 'differs');
  assert.equal(result.differences[0].file, entry().writes[0]);
  assert.equal(result.differences[0].line, 2);
  assert.equal(result.differences[0].column, 13);
});

test('declared run fields do not hide an unrelated change', t => {
  const { root, write } = fixture(t);
  const recorder = entry({ values: [{ kind: 'json', file: entry().writes[0], path: ['elapsed'], reason: 'Wall-clock observation' }] });
  write(recorder.writes[0], '{"elapsed":10,"exit":0}\n');
  const scratch = createScratch(root, recorder.writes);
  t.after(scratch.cleanup);
  writeFileSync(join(scratch.copy, recorder.writes[0]), '{"elapsed":90,"exit":0}\n');
  assert.equal(compareOutputs(root, scratch.copy, recorder).class, 'run-values');
  writeFileSync(join(scratch.copy, recorder.writes[0]), '{"elapsed":90,"exit":1}\n');
  assert.equal(compareOutputs(root, scratch.copy, recorder).class, 'differs');
  writeFileSync(join(scratch.copy, recorder.writes[0]), '{"elapsed":90, "exit":0}\n');
  assert.equal(compareOutputs(root, scratch.copy, recorder).class, 'differs');
});

test('invalid UTF-8 bytes cannot become equal through text decoding', t => {
  const { root, write } = fixture(t);
  write(entry().writes[0], Buffer.from([255]));
  const scratch = createScratch(root, entry().writes);
  t.after(scratch.cleanup);
  writeFileSync(join(scratch.copy, entry().writes[0]), Buffer.from([254]));
  const result = compareOutputs(root, scratch.copy, entry());
  assert.equal(result.class, 'differs');
  assert.equal(result.differences[0].column, 1);
});

test('new and deleted output files are differences', t => {
  const { root, write } = fixture(t);
  write(entry().writes[0], '{}');
  const scratch = createScratch(root, entry().writes);
  t.after(scratch.cleanup);
  rmSync(join(scratch.copy, entry().writes[0]));
  assert.equal(compareOutputs(root, scratch.copy, entry()).differences[0].detail, 'deleted file');
  writeFileSync(join(scratch.copy, 'crates/example/tests/new.json'), '{}');
  assert.ok(compareOutputs(root, scratch.copy, entry({ writes: ['crates/example/tests'] })).differences.some(diff => diff.detail === 'new file'));
});

test('text rules preserve all bytes outside the declared run value', () => {
  const rule = { kind: 'text', file: 'data.jsonl', pattern: '/tmp/fixture-[A-Za-z0-9]+', replacement: '<root>', reason: 'Temporary directory' };
  assert.equal(normalize(Buffer.from('{"path":"/tmp/fixture-ab12/x"}\n'), 'data.jsonl', [rule]), '{"path":"<root>/x"}\n');
  assert.deepEqual(firstDifference(Buffer.from('a\nb'), Buffer.from('a\nc')), { line: 2, column: 1, before: 'b', after: 'c' });
});

test('a recorder with an external input that is absent is named and does not run', t => {
  const root = realpathSync(mkdtempSync('/tmp/felan-recorders-test-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const needy = entry({ needs: ['node', 'external-input:data.txt'], args: ['migration/tools/recorders/inputs/data.txt', '--flag'] });
  assert.deepEqual(missingInputs(root, needy), ['migration/tools/recorders/inputs/data.txt']);
  mkdirSync(join(root, 'migration/tools/recorders/inputs'), { recursive: true });
  writeFileSync(join(root, 'migration/tools/recorders/inputs/data.txt'), '');
  assert.deepEqual(missingInputs(root, needy), []);
  assert.deepEqual(missingInputs(root, entry({ args: ['migration/tools/recorders/inputs/absent.txt'] })), []);
});

test('resources and overlapping output directories serialize jobs', async () => {
  const a = entry({ id: 'a', resources: ['port:39179'] });
  const b = entry({ id: 'b', writes: ['crates/other/data'], resources: ['port:39179'] });
  const c = entry({ id: 'c', writes: ['crates/another/data'] });
  assert.equal(conflicts(a, b), true);
  assert.equal(conflicts(a, c), false);
  assert.equal(conflicts(a, entry({ writes: ['crates/example/tests'] })), true);
  const active = new Set(), release = new Map(), started = [];
  const running = schedule([a, b, c], 3, async item => {
    for (const other of active) assert.equal(conflicts(item, other), false);
    active.add(item);
    started.push(item.id);
    await new Promise(resolve => release.set(item.id, resolve));
    active.delete(item);
    return { id: item.id, class: 'reproduces' };
  });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(started, ['a', 'c']);
  release.get('a')();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(started, ['a', 'c', 'b']);
  release.get('b')();
  release.get('c')();
  assert.equal((await running).length, 3);
});

test('an assigned slot overrides manifest pins and serializes comparison roots', async t => {
  const { root, write } = fixture(t);
  write(entry().script, 'console.log(process.env.FELAN_COMPARE_SLOT);');
  const a = withSlot(entry({ env: { FELAN_COMPARE_SLOT: '8' } }), 6);
  const b = withSlot(entry({ id: 'b', resources: ['/tmp/felan-session-compare-m1'], writes: ['crates/other/data'] }), 6);
  const c = withSlot(entry({ id: 'c', writes: ['crates/another/data'] }), 6);
  assert.equal(a.env.FELAN_COMPARE_SLOT, '6');
  assert.equal(conflicts(a, b), true);
  assert.equal(conflicts(a, c), false);
  const scratch = createScratch(root, [entry().script]);
  t.after(scratch.cleanup);
  assert.equal((await execute(scratch.copy, scratch.directory, a)).stdout.trim(), '6');
  for (const slot of ['', '0', '10', '01', 'x']) await assert.rejects(main(['--slot', slot, '--list']), /--slot must be an integer from 1 to 9/);
});

test('prerequisites finish before their consumer starts', async () => {
  const order = [];
  const results = await schedule([entry({ id: 'consumer', after: ['producer'] }), entry({ id: 'producer' })], 2, async item => {
    order.push(item.id);
    return { id: item.id, class: 'reproduces' };
  });
  assert.deepEqual(order, ['producer', 'consumer']);
  assert.equal(results.length, 2);
});

test('exit failures and skipped recordings are not successes', async t => {
  const { root, write } = fixture(t);
  write(entry().script, 'console.log("Skipping missing original");\n');
  const scratch = createScratch(root, [entry().script]);
  t.after(scratch.cleanup);
  assert.equal((await execute(scratch.copy, scratch.directory, entry())).class, 'failed');
  writeFileSync(join(scratch.copy, entry().script), 'console.error("broken fixture"); process.exit(9);\n');
  const failed = await execute(scratch.copy, scratch.directory, entry());
  assert.equal(failed.class, 'failed');
  assert.equal(failed.error, 'Exit 9');
  assert.match(failed.stderr, /broken fixture/);
});

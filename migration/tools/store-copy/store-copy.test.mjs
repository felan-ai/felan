import assert from 'node:assert/strict';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { test } from 'node:test';
import { canonical, digest, firstDifference, rowData, sessionLabel, valueAt } from './canonical.mjs';
import { capture } from './capture.mjs';
import { compare } from './compare.mjs';
import { files, rows, withDatabase } from './state.mjs';

const session = '3fbab418-7aa4-461c-bde3-cba1ea336bf7';
const secret = 'PLANTED_STORE_COPY_SECRET';
const path = '/home/PLANTED_STORE_COPY_HOME';

function scratch(test) {
  const dir = mkdtempSync(join(tmpdir(), 'f0-node-test-'));
  test.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test('canonical JSON sorts keys and normalizes only cursors and designated row clocks', () => {
  const view = { text: 'untouched', nextCursor: 'random-2', cursor: 'random-1', details: { cursor: 'user data' } };
  assert.equal(JSON.stringify(canonical(view, 'view')), '{"cursor":"<cursor>","details":{"cursor":"user data"},"nextCursor":"<cursor>","text":"untouched"}');
  assert.deepEqual(rowData({ data: '{"createdAt":1730000000000,"timestamp":1730000000000,"offset":7}' }),
    { data: { createdAt: '<clock>', offset: 7, timestamp: 1730000000000 } });
  assert.deepEqual(rowData({ data: 'invalid' }), { data: 'invalid' });
});

test('digests hash the canonical sequence rather than its file representation', t => {
  const root = scratch(t), records = capture(root), view = records.view(session, 'history');
  view.add({ z: 3, a: ['two words'] });
  view.add({ cursor: 'random' });
  view.close();
  records.close();
  assert.deepEqual(JSON.parse(readFileSync(join(root, 'digests.jsonl'), 'utf8')), {
    session, view: 'history', count: 2, sha256: digest('[{"a":["two words"],"z":3},{"cursor":"<cursor>"}]'),
  });
});

test('first difference keeps public pointer fields and masks unknown keys', () => {
  assert.deepEqual(firstDifference({ result: { entries: [{ text: 1 }] } }, { result: { entries: [{ text: 2 }] } }),
    { pointer: '/result/entries/0/text', left: 1, right: 2 });
  const unknown = firstDifference({ [path]: { text: secret } }, {});
  assert.equal(unknown.pointer, `/~0key-${digest(path).slice(0, 12)}`);
  assert.equal(unknown.right, undefined);
  assert.match(sessionLabel(path), /^id-[0-9a-f]{16}$/);
});

function simulate(dir, text, data, startedAt) {
  const records = capture(dir), view = records.view(session, 'history');
  view.add({ result: { entries: [{ content: [{ text }] }] } });
  view.close();
  records.close();
  writeFileSync(join(dir, 'run.json'), JSON.stringify({ phase: 'complete', startedAt }));
  writeFileSync(join(dir, 'rows.jsonl'), `${JSON.stringify({ table: 'sessions', id: digest(session), session, value: { data } })}\n`);
  writeFileSync(join(dir, 'files.jsonl'), '');
}

test('an explained difference is not one, and nothing else in those texts is excused', () => {
  const docs = place => `Run JavaScript in a sandbox.\nWhen a script does not work as described: ${place}/docs/codemode.md.`;
  const original = docs('/work/node_modules/pi'), port = docs('https://example.invalid/pi@1.10.0');
  assert.equal(firstDifference({ description: original }, { description: port }), undefined);
  assert.equal(firstDifference({ description: original }, { description: port.replace('sandbox', 'box') }).pointer, '/~0key-c9046f7a37ad');
  assert.equal(firstDifference({ description: original }, { description: 'Run JavaScript in a sandbox.' }).pointer, '/~0key-c9046f7a37ad');
  const module = '/work/apps/felan/dist/providers/llama/extension.js', inline = '<inline:@felan-ai/felan/providers/llama>';
  assert.equal(firstDifference({ source: module }, { source: inline }), undefined);
  assert.equal(firstDifference({ source: module.replace('llama', 'other') }, { source: inline }).pointer, '/~0key-41cf6794ba42');
  const notice = run => `Memory processing automatically disabled for this project: Three attempts failed. Run: ${run}. Open /memory.`;
  const one = '01a26da6-49d9-75d9-bd4e-db8422d9edd0', other = '01a26ea5-436d-72a0-a50c-05ff60180093';
  assert.equal(firstDifference({ text: notice(one) }, { text: notice(other) }), undefined);
  assert.equal(firstDifference({ text: notice(one) }, { text: notice(other).replace('Three', 'Two') }).pointer, '/text');
  assert.equal(firstDifference({ text: `Run: ${one}. ` }, { text: `Run: ${other}. ` }).pointer, '/text');
});

test('a pointer of the report finds its value again', () => {
  const records = [{ result: { entries: [{ text: 1 }, { private: { text: 2 } }] } }];
  const { pointer } = firstDifference(records, [{ result: { entries: [{ text: 1 }, { private: { text: 3 } }] } }]);
  assert.match(pointer, /^\/0\/result\/entries\/1\/~0key-[0-9a-f]{12}\/text$/);
  assert.equal(valueAt(records, pointer), 2);
  assert.deepEqual(valueAt(records, '/0/result/entries'), records[0].result.entries);
  assert.equal(valueAt(records, '/0/result/absent/0'), undefined);
});

test('report identifies the transcript and SQLite differences without revealing either planted value', async t => {
  const root = scratch(t), dirs = { left: join(root, 'left'), right: join(root, 'right') }, report = join(root, 'report.md');
  simulate(dirs.left, 'old', { profile: { instructions: 'old' } });
  simulate(dirs.right, secret, { profile: { instructions: path } });
  assert.equal(await compare(dirs, report, undefined, [['left', 'right']], { left: 'left', right: 'left' }), 1);
  const text = readFileSync(report, 'utf8');
  assert.ok(text.includes(`Session \`${session}\`, view \`history\`, pointer \`/0/result/entries/0/content/0/text\``));
  assert.ok(text.includes('view `database.sessions`, pointer `/data/profile/instructions`'));
  assert.ok(!text.includes(secret));
  assert.ok(!text.includes(path));
});

test('equal captures exit zero and failed or skipped captures exit two', async t => {
  const root = scratch(t), dirs = { first: join(root, 'first'), second: join(root, 'second') }, report = join(root, 'report.md');
  simulate(dirs.first, 'same', {});
  simulate(dirs.second, 'same', {});
  const check = () => compare(dirs, report, undefined, [['first', 'second']], { first: 'first', second: 'first' });
  assert.equal(await check(), 0);
  rmSync(join(dirs.second, 'run.json'));
  assert.equal(await check(), 2);
});

test('report says when two runs started far apart, because retention then differs', async t => {
  const root = scratch(t), dirs = { first: join(root, 'first'), second: join(root, 'second') }, report = join(root, 'report.md');
  simulate(dirs.first, 'same', {}, '2026-12-10T12:18:54.000Z');
  simulate(dirs.second, 'same', {}, '2026-12-10T21:47:22.000Z');
  const check = () => compare(dirs, report, undefined, [['first', 'second']], { first: 'first', second: 'first' });
  assert.equal(await check(), 0);
  assert.ok(readFileSync(report, 'utf8').includes('These two runs started 9 h 28 min apart.'));
  writeFileSync(join(dirs.second, 'run.json'), JSON.stringify({ phase: 'complete', startedAt: '2026-12-10T12:40:00.000Z' }));
  assert.equal(await check(), 0);
  assert.ok(!readFileSync(report, 'utf8').includes('apart'));
});

test('reading SQLite preserves the source and includes committed WAL rows', t => {
  const root = scratch(t), store = join(root, 'source'), copy = join(root, 'copy');
  const database = base => join(base, 'daemon-control/control.sqlite');
  mkdirSync(dirname(database(store)), { recursive: true });
  mkdirSync(dirname(database(copy)), { recursive: true });
  const db = new DatabaseSync(database(store));
  try {
    db.exec('PRAGMA journal_mode=WAL; CREATE TABLE sessions(id TEXT PRIMARY KEY, data TEXT NOT NULL);');
    db.prepare('INSERT INTO sessions VALUES (?, ?)').run(session, JSON.stringify({ title: secret }));
    for (const suffix of ['', '-wal']) copyFileSync(database(store) + suffix, database(copy) + suffix);
    const before = readFileSync(database(copy) + '-wal');
    const text = withDatabase(copy, isolated => isolated.prepare('SELECT data FROM sessions').get().data);
    assert.equal(JSON.parse(text).title, secret);
    const output = join(root, 'rows');
    rows(copy, output);
    assert.ok(readFileSync(output, 'utf8').includes(secret));
    assert.deepEqual(readFileSync(database(copy) + '-wal'), before);
    assert.equal(existsSync(database(copy) + '-shm'), false);
  } finally { db.close(); }
});

test('file differences detect additions, removals and byte changes without recording names', async t => {
  const root = scratch(t), left = join(root, 'left'), right = join(root, 'right');
  for (const side of [left, right]) mkdirSync(side);
  writeFileSync(join(left, 'removed'), 'same size');
  writeFileSync(join(left, 'changed'), 'different');
  writeFileSync(join(right, 'changed'), 'same size');
  writeFileSync(join(right, secret), 'new');
  for (const side of [left, right]) await files(side, side + '.jsonl');
  const l = readFileSync(left + '.jsonl', 'utf8');
  const r = readFileSync(right + '.jsonl', 'utf8');
  assert.notEqual(l, r);
  assert.match(l, new RegExp(digest('removed')));
  assert.ok(!r.includes(secret));
  assert.match(r, new RegExp(digest(secret)));
});

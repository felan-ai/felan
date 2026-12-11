import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { fastSweepSizes, registerChildren, registerRoots, seed } from './fixture.mjs';

for (const [kib, payload] of [[32, 65536], [100, 16384], [1024, 1024], [51200, 16384]]) {
  test(`writes exactly ${kib} KiB with valid ordered transcript IDs`, () => {
    const root = mkdtempSync('/tmp/pf4-test-');
    const agent = join(root, 'agent'), work = join(root, 'work');
    try {
      const seedSize = kib * 1024;
      const generated = seed({ agent, work }, 'test', seedSize, payload);
      const file = join(agent, 'sessions', `--${work.slice(1).replaceAll('/', '-')}--`, 'test.jsonl');
      const bytes = readFileSync(file);
      assert.equal(bytes.length, seedSize);
      const [header, ...entries] = bytes.toString().trimEnd().split('\n').map(line => JSON.parse(line));
      assert.equal(header.cwd, work);
      assert.equal(entries.length, generated.entries);
      assert.equal(entries.filter(entry => entry.type === 'message').length, generated.messages);
      for (let i = 0; i < entries.length; i++) {
        assert.equal(entries[i].id, (i + 1).toString(16).padStart(8, '0'));
        assert.equal(entries[i].parentId, entries[i - 1]?.id ?? null);
      }
      assert.equal(entries.at(-1).id, generated.branch);
    } finally { rmSync(root, { recursive: true }); }
  });
}

test('registers children against the same root in the transcript and control store', async () => {
  const scratch = mkdtempSync('/tmp/pf5-fixture-');
  const fixture = { agent: join(scratch, 'agent'), work: join(scratch, 'work') };
  try {
    const root = seed(fixture, 'root', 32768, 4096);
    const child = seed(fixture, 'child', 32768, 4096, root);
    const control = join(fixture.agent, 'daemon-control');
    mkdirSync(control);
    const db = new DatabaseSync(join(control, 'control.sqlite'));
    try {
      db.exec('CREATE TABLE sessions (id TEXT PRIMARY KEY, ord INTEGER NOT NULL, data TEXT NOT NULL) STRICT');
      await registerChildren(fixture, root, [child]);
      const rows = db.prepare('SELECT data FROM sessions ORDER BY ord').all().map(row => JSON.parse(row.data));
      const header = JSON.parse(readFileSync(child.path, 'utf8').split('\n', 1)[0]);
      assert.equal(rows.length, 2);
      assert.equal(rows[1].parent, rows[0].id);
      assert.equal(rows[1].root, rows[0].root);
      assert.equal(rows[1].piPath, child.path);
      assert.equal(header.parentSession, rows[0].piPath);
    } finally { db.close(); }
  } finally { rmSync(scratch, { recursive: true }); }
});

test('shuffles exactly 400 transcript sizes in the same order each time', () => {
  const sizes = fastSweepSizes();
  assert.deepEqual(sizes, fastSweepSizes());
  assert.equal(sizes.length, 400);
  for (const [kib, count] of [[300, 280], [2048, 100], [10240, 20]]) {
    assert.equal(sizes.filter(size => size === kib).length, count);
    assert(sizes.slice(0, 100).includes(kib));
  }
});

test('registers independent version 3 roots in descending activity order', async () => {
  const scratch = mkdtempSync('/tmp/fast-sweep-fixture-');
  const fixture = { agent: join(scratch, 'agent'), work: join(scratch, 'work') };
  try {
    const roots = ['z', 'a', 'm'].map(name => seed(fixture, name, 32 * 1024, 4096));
    const control = join(fixture.agent, 'daemon-control');
    mkdirSync(control);
    const db = new DatabaseSync(join(control, 'control.sqlite'));
    try {
      db.exec('CREATE TABLE sessions (id TEXT PRIMARY KEY, ord INTEGER NOT NULL, data TEXT NOT NULL) STRICT');
      await registerRoots(fixture, roots);
      const rows = db.prepare('SELECT data FROM sessions ORDER BY ord').all().map(row => JSON.parse(row.data));
      assert.deepEqual(rows.map(row => row.id), roots.map(root => root.name));
      assert(rows[0].activityAt > rows[1].activityAt && rows[1].activityAt > rows[2].activityAt);
      for (const [index, root] of roots.entries()) {
        const row = rows[index];
        const header = JSON.parse(readFileSync(root.path, 'utf8').split('\n', 1)[0]);
        assert.equal(header.version, 3);
        assert.equal(row.root, row.id);
        assert.equal(row.piPath, root.path);
        assert.equal(row.residency, 'evicted');
        assert.equal(header.parentSession, undefined);
        assert.equal(row.parent, undefined);
      }
    } finally { db.close(); }
  } finally { rmSync(scratch, { recursive: true }); }
});

test('rejects short scans and a reordered listing even when compared digests match', () => {
  const scratch = mkdtempSync('/tmp/fast-sweep-compare-');
  const reference = join(scratch, 'reference.json'), candidate = join(scratch, 'candidate.json');
  const compare = fileURLToPath(new URL('./compare.mjs', import.meta.url));
  const sessions = [{ name: 'memory-000', kib: 300 }, { name: 'memory-001', kib: 2048 }];
  const scans = [{ history: {}, tree: {}, catalog: {} }, { history: {}, tree: {}, catalog: {} }];
  const report = round => JSON.stringify({ cases: [{ name: 'fast-sweep', count: 2, rounds: [round] }] });
  try {
    writeFileSync(reference, report({ sessions, scans }));
    for (const round of [{ sessions, scans: scans.slice(0, 1) }, { sessions: [...sessions].reverse(), scans }]) {
      writeFileSync(candidate, report(round));
      const result = spawnSync(process.execPath, [compare, reference, candidate], { encoding: 'utf8', timeout: 5000 });
      assert.ifError(result.error);
      assert.equal(result.status, 1);
      assert.match(result.stdout, /scan count or listing order differs/);
    }
  } finally { rmSync(scratch, { recursive: true }); }
});

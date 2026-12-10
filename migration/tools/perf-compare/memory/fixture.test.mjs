import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { test } from 'node:test';
import { registerChildren, seed } from './fixture.mjs';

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

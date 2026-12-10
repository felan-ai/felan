import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { seed } from './fixture.mjs';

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

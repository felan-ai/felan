import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const [file, ...others] = process.argv.slice(2);
assert(file, 'Pass the original report, then optional candidate reports.');
const read = path => JSON.parse(readFileSync(path, 'utf8')).cases;
const cases = read(file);
const expected = new Map((others.length ? cases : cases.filter(row => row.engine === 'ts'))
  .map(row => [`${row.name}:${row.count}:${row.kib}`, row]));
const candidates = others.length ? others.flatMap(read) : cases.filter(row => row.engine === 'rust');
let matched = 0, differed = 0, missing = 0;
for (const row of candidates) {
  const key = `${row.name}:${row.count}:${row.kib}`;
  const ref = expected.get(key);
  if (!ref || ref.error || row.error || ref.rounds.length !== row.rounds.length) {
    console.log(`${key}: missing comparable case`);
    missing++;
    continue;
  }
  for (const [round, result] of row.rounds.entries()) {
    const expectedRound = ref.rounds[round];
    if (result.scans.length !== expectedRound.scans.length ||
        JSON.stringify(result.sessions?.map(({ name, kib }) => [name, kib])) !==
        JSON.stringify(expectedRound.sessions?.map(({ name, kib }) => [name, kib]))) {
      console.log(`${key} round ${round + 1}: scan count or listing order differs`);
      differed++;
      continue;
    }
    for (const [session, scan] of result.scans.entries()) {
      const exp = expectedRound.scans[session];
      try {
        assert.deepEqual(scan, exp);
        matched++;
      } catch {
        const differing = ['history', 'tree', 'catalog'].flatMap(part =>
          Object.keys(scan[part]).filter(key => JSON.stringify(scan[part][key]) !== JSON.stringify(exp?.[part]?.[key]))
            .map(key => `${part}.${key}`));
        console.log(`${key} round ${round + 1} session ${session + 1}: ${differing.join(', ') || 'scan shape'}`);
        differed++;
      }
    }
  }
}
console.log(`${matched} session scans match, ${differed} differ, ${missing} cases missing`);
if (differed || missing || matched === 0) process.exitCode = 1;

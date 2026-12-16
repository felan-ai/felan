import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { capture } from '../../tools/session-compare/capture.mjs';
import { cases } from '../../tools/session-compare/isolation.mjs';
import { differences } from '../../tools/session-compare/normalize.mjs';

const names = ['catalog-refresh-login', 'catalog-refresh-failure', 'catalog-refresh-offline'];
const requested = process.argv.slice(2);
for (const name of requested) assert(names.includes(name), `Unknown catalog scenario ${name}`);
for (const name of requested.length ? requested : names) {
  const processes = execFileSync('ps', ['-Ao', 'pid,comm,args'], { encoding: 'utf8', maxBuffer: 64 << 20 });
  const compare = /^\s*(\d+)\s+(?:\S*\/)?node\s+.*(?:session-compare\/run|session-cases\/(?:k10|k12|k14)\/record)\.mjs/;
  assert(!processes.split('\n').some(line => {
    const match = compare.exec(line);
    return match && Number(match[1]) !== process.pid;
  }), 'Another session comparison is running');
  const reference = join(cases, 'reference-k7b', name);
  assert(!existsSync(reference), `Recording already exists for ${name}; use compare to check it`);
  const actual = await capture(name, undefined, 'k7b', true);
  const second = await capture(name, undefined, 'k7b', true);
  assert.deepEqual(differences(actual, second), [], 'Unclassified difference between TypeScript runs');
  for (const [file, contents] of Object.entries(actual)) {
    const path = join(reference, file);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, contents, { flag: 'wx' });
  }
  console.log(`${name} recorded twice`);
}

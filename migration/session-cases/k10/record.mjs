import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { cases } from '../../tools/session-compare/isolation.mjs';
import { capture } from '../../tools/session-compare/capture.mjs';
import { differences } from '../../tools/session-compare/normalize.mjs';

const names = ['adapter-credentials-missing', 'bedrock-converse-stream', 'google-generative-ai', 'google-vertex', 'mistral-conversations'];
const requested = process.argv.slice(2);
for (const name of requested) assert(names.includes(name), `Unknown adapter scenario: ${name}`);
const processes = execFileSync('ps', ['-Ao', 'pid,comm,args'], { encoding: 'utf8', maxBuffer: 64 << 20 });
const commands = /^(\d+)\s+(?:\S*\/)?node\s+.*(?:session-compare\/run|session-cases\/k10\/record)\.mjs/;
assert(!processes.split('\n').some(line => {
  const match = commands.exec(line.trimStart());
  return match && Number(match[1]) !== process.pid;
}), 'Another session comparison is running');
for (const name of requested.length ? requested : names) {
  try {
    const first = await capture(name, undefined, 'k7');
    const second = await capture(name, undefined, 'k7');
    assert.deepEqual(differences(first, second), [], 'TypeScript executions differ');
    const dir = join(cases, 'reference-k7', name);
    if (existsSync(dir)) {
      const existing = Object.fromEntries(Object.keys(first).map(path => [path, readFileSync(join(dir, path), 'utf8')]));
      assert.deepEqual(differences(existing, first), [], 'TypeScript does not match the existing reference');
    } else {
      const staging = mkdtempSync(join(dirname(dir), '.adapter-record-'));
      try {
        for (const [path, content] of Object.entries(first)) {
          const file = join(staging, path);
          mkdirSync(dirname(file), { recursive: true });
          writeFileSync(file, content, { flag: 'wx' });
        }
        renameSync(staging, dir);
      } finally {
        rmSync(staging, { recursive: true, force: true });
      }
    }
    console.log(`${name} verified twice`);
  } catch (error) {
    console.error(`${name}: ${error.message}`);
    process.exitCode = 1;
  }
}

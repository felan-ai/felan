import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const cases = [
  'k12-classifier-error', 'k12-classifier-offered', 'k12-classifier-unavailable',
  'k12-image-list', 'k12-image-offered',
];
const requested = process.argv.slice(2);
for (const name of requested) assert(cases.includes(name), `No stable recording for ${name}`);
const processes = execFileSync('ps', ['-Ao', 'pid,comm,args'], { encoding: 'utf8', maxBuffer: 64 << 20 });
const compare = /^\s*(\d+)\s+(?:\S*\/)?node\s+.*(?:session-compare\/run|session-cases\/(?:k10|k12)\/record)\.mjs/;
assert(!processes.split('\n').some(line => {
  const match = compare.exec(line);
  return match && Number(match[1]) !== process.pid;
}), 'Another session comparison is running');

const tool = fileURLToPath(new URL('../../tools/session-compare/run.mjs', import.meta.url));
const result = spawnSync(process.execPath, [tool, 'record', '--daemon', 'ts'], {
  env: { ...process.env, FELAN_COMPARE_HOST: 'k12', FELAN_COMPARE_ONLY: (requested.length ? requested : cases).join(',') },
  stdio: 'inherit',
});
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;

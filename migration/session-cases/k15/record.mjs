import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { captureScenario } from '../../tools/session-compare/capture.mjs';
import { cases } from '../../tools/session-compare/isolation.mjs';
import { differences } from '../../tools/session-compare/normalize.mjs';

const [mode, flag, daemon, ...extra] = process.argv.slice(2);
assert(!extra.length && ((mode === 'record' || mode === 'compare') && flag === '--daemon' && daemon === 'ts' ||
  ['compare', 'probe'].includes(mode) && flag === '--daemon-cmd' && daemon),
'Usage: record.mjs (record | compare) --daemon ts | (compare | probe) --daemon-cmd <executable>');

const cmd = flag === '--daemon-cmd' ? realpathSync(daemon) : undefined;
const id = 'codemode-nested-read';
const dir = join(cases, 'reference-k15', id);
const scenario = JSON.parse(readFileSync(join(cases, 'scenarios-k15', `${id}.json`), 'utf8'));
scenario.model.hostConfig = new URL('../host.k15.json', import.meta.url);

async function run(binary = cmd) {
  const rows = execFileSync('ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8' });
  const runners = /^\s*(\d+)\s+(?:\S*\/)?node\s+.*(?:session-compare\/run|session-cases\/k\d+\/record)\.mjs(?:\s|$)/;
  const other = rows.split('\n').map(line => runners.exec(line)).find(match => match && Number(match[1]) !== process.pid);
  assert(!other, `Another session comparison is running: PID ${other?.[1]}`);
  const files = await captureScenario(scenario, binary ?? undefined, 'm1', true);
  const requests = files['provider-requests.jsonl'].trim().split('\n').map(line => JSON.parse(JSON.parse(line).body));
  assert.equal(requests.length, 2);
  assert(requests[0].tools.some(tool => tool.function?.name === 'codemode'));
  assert(requests[1].messages.some(message => message.role === 'tool' && JSON.stringify(message.content).includes('A violet bicycle.')));
  const transcript = files['transcripts/1.jsonl'].trim().split('\n').map(JSON.parse);
  const result = transcript.find(entry => entry.message?.toolCallId === 'call_script')?.message;
  assert.equal(result.isError, false);
  assert.equal(result.nestedCalls.calls[0].name, 'read');
  assert.equal(result.nestedCalls.calls[0].status, 'ok');
  return files;
}

function check(expected, actual) {
  const diff = differences(expected, actual);
  assert.equal(diff.length, 0, diff.join('\n'));
}

if (mode === 'probe') {
  const original = await run(null);
  const rust = await run(cmd);
  console.log(`${id} completed with a successful nested read on both daemons`);
  check(original, rust);
  process.exit(0);
}
const first = await run();
if (mode === 'record') check(first, await run());
if (mode === 'record' && !existsSync(dir)) {
  mkdirSync(dir, { recursive: true });
  for (const [name, text] of Object.entries(first)) {
    const path = join(dir, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text, { flag: 'wx' });
  }
} else {
  const entries = readdirSync(dir, { recursive: true, withFileTypes: true });
  check(Object.fromEntries(entries.filter(entry => entry.isFile()).map(entry => {
    const path = join(entry.parentPath, entry.name);
    return [relative(dir, path), readFileSync(path, 'utf8')];
  })), first);
}
console.log(`${id} ${mode === 'record' ? 'verified twice' : 'matched'}`);

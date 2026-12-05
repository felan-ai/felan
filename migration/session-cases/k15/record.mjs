import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { captureScenario } from '../../tools/session-compare/capture.mjs';
import { cases } from '../../tools/session-compare/isolation.mjs';
import { comparisonNormalizationRules, differences } from '../../tools/session-compare/normalize.mjs';
import { withWorkerGates } from './gates.mjs';

const [mode, flag, daemon, ...extra] = process.argv.slice(2);
assert(!extra.length && ((mode === 'record' || mode === 'compare') && flag === '--daemon' && daemon === 'ts' ||
  ['compare', 'probe'].includes(mode) && flag === '--daemon-cmd' && daemon),
'Usage: record.mjs (record | compare) --daemon ts | (compare | probe) --daemon-cmd <executable>');

const cmd = flag === '--daemon-cmd' ? realpathSync(daemon) : undefined;
const scenarios = [
  { id: 'codemode-nested-read', calls: ['read', 'bash'], text: 'A violet bicycle.', declaration: 'tools: { read(args:' },
  { id: 'codemode-nested-bash', calls: ['bash'], text: 'A violet bicycle.', declaration: 'tools: { bash(args:' },
  { id: 'codemode-only', calls: ['ls', 'bash'], text: 'fixture.txt' },
];

async function run({ id, calls, text, declaration }, binary) {
  const rows = execFileSync('ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8' });
  const runners = /^\s*(\d+)\s+(?:\S*\/)?node\s+.*(?:session-compare\/run|session-cases\/k\d+\/record)\.mjs(?:\s|$)/;
  const other = rows.split('\n').map(line => runners.exec(line)).find(match => match && Number(match[1]) !== process.pid);
  assert(!other, `Another session comparison is running: PID ${other?.[1]}`);
  const scenario = JSON.parse(readFileSync(join(cases, 'scenarios-k15', `${id}.json`), 'utf8'));
  scenario.model.hostConfig = new URL('../host.k15.json', import.meta.url);
  const files = await captureScenario(withWorkerGates(scenario), binary, 'm1', true);
  const requests = files['provider-requests.jsonl'].trim().split('\n').map(line => JSON.parse(JSON.parse(line).body));
  assert.equal(requests.length, 6);
  for (const request of requests) {
    const names = request.tools.map(tool => tool.function.name);
    if (scenario.model.settings.codemode.mode === 'only') assert.deepEqual(names, ['codemode']);
    else for (const name of ['codemode', 'bash', 'read']) assert(names.includes(name), `Missing ${name}`);
  }
  assert(requests[4].messages.some(message => message.role === 'tool' && JSON.stringify(message.content).includes(text)));
  const transcript = files['transcripts/3.jsonl'].trim().split('\n').map(JSON.parse);
  const result = transcript.find(entry => entry.message?.toolCallId === 'call_script')?.message;
  assert.equal(result?.isError, false, JSON.stringify(result));
  assert.deepEqual(result.nestedCalls.calls.map(call => [call.name, call.status]), calls.map(name => [name, 'ok']));
  if (declaration) assert(result.content.some(item => item.type === 'text' && item.text.includes(declaration)));
  if (id === 'codemode-nested-bash') {
    const value = JSON.parse(result.content.at(-1).text.trimEnd().split('\n').at(-1));
    assert.equal(value.type, 'string');
    assert.equal(value.hasOutput, false);
  }
  return files;
}

function check(expected, actual) {
  const diff = differences(expected, actual);
  assert.equal(diff.length, 0, diff.join('\n'));
}

for (const rule of comparisonNormalizationRules) console.log(rule);
const pending = [];
for (const scenario of scenarios) {
  const { id } = scenario;
  if (mode === 'probe') {
    check(await run(scenario), await run(scenario, cmd));
    console.log(`${id} matched`);
    continue;
  }
  const dir = join(cases, 'reference-k15', id);
  const first = await run(scenario, cmd);
  if (mode === 'record') {
    check(first, await run(scenario));
    if (!existsSync(dir)) {
      pending.push([dir, first]);
      console.log(`${id} verified twice`);
      continue;
    }
  }
  const entries = readdirSync(dir, { recursive: true, withFileTypes: true });
  check(Object.fromEntries(entries.filter(entry => entry.isFile()).map(entry => {
    const path = join(entry.parentPath, entry.name);
    return [relative(dir, path), readFileSync(path, 'utf8')];
  })), first);
  console.log(`${id} ${mode === 'record' ? 'verified twice' : 'matched'}`);
}
for (const [dir, files] of pending) {
  mkdirSync(dir, { recursive: true });
  for (const [name, text] of Object.entries(files)) {
    const path = join(dir, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text, { flag: 'wx' });
  }
}

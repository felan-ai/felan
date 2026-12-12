import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { cases } from '../../tools/session-compare/isolation.mjs';
import { comparisonNormalizationRules, differences } from '../../tools/session-compare/normalize.mjs';
import { withWorkerGates } from './gates.mjs';
import { captureOffline, codemodeDocsLine, portableCodemodeDocs, rustCodemodeDocs, tsCodemodeDocs } from './recording.mjs';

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

async function run(scenario, binary) {
  const raw = await captureOffline(withWorkerGates(scenario), binary, true);
  const docs = binary ? rustCodemodeDocs : tsCodemodeDocs();
  return { raw, docs, files: portableCodemodeDocs(raw, docs) };
}

function verify({ id, calls, text, declaration }, scenario, { raw, docs, files }) {
  const requests = raw['provider-requests.jsonl'].trim().split('\n').map(line => JSON.parse(JSON.parse(line).body));
  assert.equal(requests.length, 6);
  for (const request of requests) {
    const names = request.tools.map(tool => tool.function.name);
    if (scenario.model.settings.codemode.mode === 'only') assert.deepEqual(names, ['codemode']);
    else for (const name of ['codemode', 'bash', 'read']) assert(names.includes(name), `Missing ${name}`);
    assert(request.tools.find(tool => tool.function.name === 'codemode')?.function.description?.endsWith(codemodeDocsLine(docs)),
      'Expected the original documentation pointer in the codemode tool description');
  }
  const escape = value => JSON.stringify(value).slice(1, -1);
  const pointer = escape(docs);
  for (const [name, content] of Object.entries(files)) {
    assert(![docs, pointer, escape(pointer)].some(value => content.includes(value)),
      `${name}: documentation pointer outside the matched codemode description`);
  }
  assert(requests[4].messages.some(message => message.role === 'tool' && JSON.stringify(message.content).includes(text)));
  const transcript = raw['transcripts/3.jsonl'].trim().split('\n').map(JSON.parse);
  const result = transcript.find(entry => entry.message?.toolCallId === 'call_script')?.message;
  assert.equal(result?.isError, false, JSON.stringify(result));
  assert.deepEqual(result.nestedCalls.calls.map(call => [call.name, call.status]), calls.map(name => [name, 'ok']));
  if (declaration) assert(result.content.some(item => item.type === 'text' && item.text.includes(declaration)));
  if (id === 'codemode-nested-bash') {
    const value = JSON.parse(result.content.at(-1).text.trimEnd().split('\n').at(-1));
    assert.equal(value.type, 'string');
    assert.equal(value.hasOutput, false);
  }
}

function check(expected, actual) {
  const [first] = differences(expected, actual);
  if (first) throw Error(first);
}

function readReference(dir) {
  const entries = readdirSync(dir, { recursive: true, withFileTypes: true });
  return Object.fromEntries(entries.filter(entry => entry.isFile()).map(entry => {
    const path = join(entry.parentPath, entry.name);
    return [relative(dir, path), readFileSync(path, 'utf8')];
  }));
}

for (const rule of comparisonNormalizationRules) console.log(rule);
console.log('normalization: exact Pi docs path or pinned Rust URL in the codemode tool description becomes <codemode-docs>');
const pending = [];
for (const spec of scenarios) {
  const { id } = spec;
  try {
    const scenario = JSON.parse(readFileSync(join(cases, 'scenarios-k15', `${id}.json`), 'utf8'));
    scenario.model.hostConfig = new URL('../host.k15.json', import.meta.url);
    if (mode === 'probe') {
      const expected = await run(scenario), actual = await run(scenario, cmd);
      check(expected.files, actual.files);
      verify(spec, scenario, expected);
      verify(spec, scenario, actual);
      console.log(`${id} matched`);
      continue;
    }
    const dir = join(cases, 'reference-k15', id);
    const first = await run(scenario, cmd);
    if (mode === 'record') {
      const second = await run(scenario);
      check(first.files, second.files);
      verify(spec, scenario, second);
    }
    if (mode === 'record' && !existsSync(dir)) {
      pending.push([dir, first.files]);
    } else {
      check(readReference(dir), first.files);
    }
    verify(spec, scenario, first);
    console.log(`${id} ${mode === 'record' ? 'verified twice' : 'matched'}`);
  } catch (error) {
    console.error(`${id}: ${error.message}`);
    process.exitCode = 1;
  }
}
if (process.exitCode) process.exit(process.exitCode);
for (const [dir, files] of pending) {
  mkdirSync(dir, { recursive: true });
  for (const [name, text] of Object.entries(files)) {
    const path = join(dir, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text, { flag: 'wx' });
  }
}

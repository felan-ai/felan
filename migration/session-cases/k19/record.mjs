import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { captureScenario, keepCapture } from '../../tools/session-compare/capture.mjs';
import { cases } from '../../tools/session-compare/isolation.mjs';
import { differences } from '../../tools/session-compare/normalize.mjs';
import { compareSlot } from '../../tools/compare-slot.mjs';

const [mode, flag, daemon, ...requested] = process.argv.slice(2);
assert((mode === 'record' || mode === 'compare') &&
  ((flag === '--daemon' && daemon === 'ts') || (mode === 'compare' && flag === '--daemon-cmd' && daemon)),
'Usage: record.mjs (record | compare) --daemon ts [case ...] | compare --daemon-cmd <executable> [case ...]');
const cmd = flag === '--daemon-cmd' ? realpathSync(daemon) : undefined;
const declared = cmd ? readJson(join(cases, 'declared-differences.json')) : undefined;
const used = new Set();
const catalog = join(cases, 'scenarios-k19');
const root = join(cases, 'reference-k19');
const names = readdirSync(catalog).filter(name => name.endsWith('.json')).map(name => name.slice(0, -5)).sort();
for (const name of requested) assert(names.includes(name), `Unknown dynamic thinking case: ${name}`);

function readJson(path) {
  return JSON.parse(readFileSync(path, 'utf8'));
}

function assertExclusive() {
  if (compareSlot()) return;
  let rows;
  try {
    rows = execFileSync('ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8', maxBuffer: 64 << 20 });
  } catch (error) {
    if (process.platform === 'darwin' && error.code === 'EPERM' && process.env.FELAN_COMPARE_EXTERNAL_PS === '1') return;
    throw error;
  }
  const runners = /^\s*(\d+)\s+(?:\S*\/)?node\s+.*(?:session-compare\/run|session-cases\/k[^\/]*\/record)\.mjs(?:\s|$)/;
  const other = rows.split('\n').map(line => runners.exec(line)).find(match => match && Number(match[1]) !== process.pid);
  assert(!other, `Another session comparison is running: PID ${other?.[1]}`);
}

async function run(scenario) {
  assertExclusive();
  const files = await captureScenario(scenario, cmd, 'm1', true);
  const requests = files['provider-requests.jsonl'].trim().split('\n').map(JSON.parse);
  assert.equal(requests.length, scenario.provider.length);
  for (const [index, { path, body }] of requests.entries()) {
    const expected = scenario.provider[index];
    const request = JSON.parse(body);
    assert.equal(request.model, expected.model, `Model for request ${index + 1}`);
    if (expected.classifies !== undefined) {
      assert.equal(path, '/v1/systemone');
      assert.deepEqual(Object.keys(request.questions), ['thinking:effort']);
      assert.equal(request.state.request, expected.classifies);
    } else {
      assert.equal(path, '/v1/messages?beta=true');
      assert.equal(request.messages.at(-1)?.output_config?.effort, expected.effort);
    }
  }
  return files;
}

function readReference(dir) {
  const entries = readdirSync(dir, { recursive: true, withFileTypes: true });
  return Object.fromEntries(entries.filter(entry => entry.isFile()).map(entry => {
    const path = join(entry.parentPath, entry.name);
    return [relative(dir, path), readFileSync(path, 'utf8')];
  }));
}

function check(expected, actual, label) {
  const diff = differences(expected, actual, declared, used);
  if (diff.length) throw Error(`${label}:\n${diff.join('\n')}`);
}

const pending = new Map();
for (const name of new Set(requested.length ? requested : names)) {
  const scenario = readJson(join(catalog, `${name}.json`));
  scenario.model = {
    hostConfig: new URL('../host.k19.json', import.meta.url),
    providerName: 'anthropic', modelId: 'fixture-thinking', api: 'anthropic-messages',
    reasoning: true, compat: { supportsMidConvoEffort: true, forceAdaptiveThinking: true },
    extraProviders: { typesafe: { api: 'typesafe-system-one', models: [] } },
    settings: { defaultThinkingLevel: 'medium', felanClassifier: { model: 'typesafe/jev-latest' }, ...scenario.settings },
  };
  try {
    const first = await run(scenario);
    if (mode === 'compare') keepCapture(process.env.FELAN_COMPARE_KEEP, name, first);
    if (mode === 'record') check(first, await run(scenario), 'TypeScript executions differ');
    const dir = join(root, name);
    if (mode === 'record' && !existsSync(dir)) pending.set(dir, first);
    else check(readReference(dir), first, 'Does not match reference');
    console.log(`${name} ${mode === 'record' ? 'verified twice' : 'matched'}`);
  } catch (error) {
    console.error(`${name}: ${error.message}`);
    process.exitCode = 1;
  }
}

if (!process.exitCode && pending.size) {
  mkdirSync(root, { recursive: true });
  for (const [dir, files] of pending) {
    const staging = mkdtempSync(join(root, '.record-'));
    try {
      for (const [path, content] of Object.entries(files)) {
        const file = join(staging, path);
        mkdirSync(dirname(file), { recursive: true });
        writeFileSync(file, content, { flag: 'wx' });
      }
      renameSync(staging, dir);
    } finally {
      rmSync(staging, { recursive: true, force: true });
    }
  }
}
if (declared) {
  for (const entry of Object.values(declared).flat().filter(entry => used.has(entry.name))) {
    console.log(`declared difference applied (${entry.status}): ${entry.name}: ${entry.reason}`);
  }
}

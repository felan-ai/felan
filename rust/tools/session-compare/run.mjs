import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { capture } from './capture.mjs';
import { cases } from './isolation.mjs';
import { differences } from './normalize.mjs';

const [mode, flag, arg, ...extra] = process.argv.slice(2);
if (
  !['record', 'compare'].includes(mode) || extra.length ||
  !(flag === '--daemon' && arg === 'ts' || mode === 'compare' && flag === '--daemon-cmd' && arg)
) {
  throw Error('Usage: run.mjs record --daemon ts | compare (--daemon ts | --daemon-cmd <executable>)');
}
const cmd = flag === '--daemon-cmd' ? realpathSync(arg) : undefined;
const declared = cmd ? JSON.parse(readFileSync(join(cases, 'declared-differences.json'), 'utf8')) : undefined;
const declaredUsed = new Set();
const host = process.env.FELAN_COMPARE_HOST ?? 'm1';
assert(['m1', 'k4'].includes(host), 'Unknown comparison host');
const root = join(cases, host === 'm1' ? 'reference' : 'reference-k4');
function readReference(id) {
  const dir = join(root, id), files = {};
  for (const entry of readdirSync(dir, { recursive: true, withFileTypes: true }).filter((e) => e.isFile())) {
    const path = join(entry.parentPath, entry.name);
    files[relative(dir, path)] = readFileSync(path, 'utf8');
  }
  return files;
}
function classify(before, after) {
  const counts = {};
  for (const [name, text] of Object.entries(before)) {
    const a = text.split('\n'), b = after[name].split('\n');
    assert.equal(a.length, b.length, `${name}: unclassified line-count difference`);
    counts[name] = { value: a.filter((v, k) => v !== b[k]).length, order: 0, lineCount: 0 };
  }
  return counts;
}
const pending = new Map();
const noisePath = join(cases, host === 'm1' ? 'record-noise.json' : 'record-noise-k4.json');
const noise = existsSync(noisePath) && mode === 'record' ? JSON.parse(readFileSync(noisePath, 'utf8')) : {};
const catalogs = ['scenarios'];
if (host === 'k4' && existsSync(join(cases, 'scenarios-k4'))) catalogs.push('scenarios-k4');
const scenarios = catalogs.flatMap(dir => readdirSync(join(cases, dir)).filter(f => f.endsWith('.json')).map(f => f.slice(0, -5))).sort();
assert.equal(new Set(scenarios).size, scenarios.length, 'Duplicate scenario name');
const only = process.env.FELAN_COMPARE_ONLY ? new Set(process.env.FELAN_COMPARE_ONLY.split(',')) : undefined;
for (const id of only ?? []) assert(scenarios.includes(id), `Unknown scenario: ${id}`);
const keep = mode === 'compare' ? process.env.FELAN_COMPARE_KEEP : undefined;
for (const id of scenarios) {
  if (only && !only.has(id)) continue;
  try {
    const actual = await capture(id, cmd, host);
    if (keep) {
      for (const [name, text] of Object.entries(actual)) {
        const path = join(keep, id, name);
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, text);
      }
    }
    if (mode === 'record') {
      const second = await capture(id, cmd, host), diff = differences(actual, second);
      if (diff.length) throw Error('Unclassified difference between TypeScript runs:\n' + diff.join('\n'));
      if (!existsSync(join(root, id))) {
        noise[id] = classify(actual, second);
        pending.set(id, actual);
      }
    }
    if (!pending.has(id)) {
      const diff = differences(readReference(id), actual, declared, declaredUsed);
      if (diff.length) throw Error('\n' + diff.join('\n'));
    }
    console.log(`${id} ${mode === 'record' ? 'verified twice' : 'matched'}`);
  } catch (e) {
    console.error(`${id}: ${e.message}`);
    process.exitCode = 1;
  }
}
if (!process.exitCode && pending.size) {
  for (const [id, files] of pending) {
    for (const [name, text] of Object.entries(files)) {
      const path = join(root, id, name);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, text, { flag: 'wx' });
    }
  }
  writeFileSync(noisePath, JSON.stringify(noise, null, 2) + '\n');
}
if (declared) {
  for (const item of [...declared.serverFrames, ...(declared.clientFrames ?? []), ...(declared.nativeEvents ?? [])].filter((d) => declaredUsed.has(d.name))) {
    console.log(`declared difference applied (${item.status}): ${item.name}: ${item.reason}`);
  }
}

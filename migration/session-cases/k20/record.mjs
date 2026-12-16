import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { captureScenario, keepCapture } from '../../tools/session-compare/capture.mjs';
import { differences } from '../../tools/session-compare/normalize.mjs';
import { compareSlot } from '../../tools/compare-slot.mjs';

const [mode, flag, daemon, ...requested] = process.argv.slice(2);
assert((mode === 'record' || mode === 'compare') &&
  ((flag === '--daemon' && daemon === 'ts') || (mode === 'compare' && flag === '--daemon-cmd' && daemon)),
'Usage: record.mjs (record | compare) --daemon ts [case ...] | compare --daemon-cmd <executable> [case ...]');
const cmd = flag === '--daemon-cmd' ? realpathSync(daemon) : undefined;
const declared = cmd ? JSON.parse(readFileSync(new URL('../declared-differences.json', import.meta.url))) : undefined;
const used = new Set();
const cases = {
  'queued-image-switch': { host: 'm1', file: new URL('./queued-image-switch.json', import.meta.url) },
  'discretestack-overlay': { host: 'm1', model: { discreteStackOverlay: true } },
  'cloudflare-workers-ai': { host: 'm1', model: { providerName: 'cloudflare-workers-ai', cloudflareChat: true } },
  'cloudflare-ai-gateway': { host: 'm1', model: { providerName: 'cloudflare-ai-gateway', cloudflareChat: true } },
};

function scenario({ host, model, file }) {
  if (file) return { ...JSON.parse(readFileSync(file, 'utf8')), host };
  const provider = model.providerName ?? 'm1';
  const steps = [
    { send: { op: 'hello', params: { clientVersion: '$version', protocol: 1, kind: 'headless', interactionKinds: ['form'], capabilities: [], target: '$target' } } },
    { send: { op: 'sessions.create', params: { cwd: '$cwd', model: { provider, id: 'script' } } }, save: { session: 'result.sessionId' } },
    { send: { op: 'attach', session: '$session', params: { expected: '$identity' } } },
  ];
  if (model.discreteStackOverlay) {
    steps.push({ send: { op: 'set_model', session: '$session', params: { provider: 'discretestack', id: 'fixture-overlay' } }, expect: { outcome: 'accepted' } });
    steps.push({ send: { op: 'set_model', session: '$session', params: { provider, id: 'script' } }, expect: { outcome: 'accepted' } });
  }
  steps.push(
    { send: { op: 'prompt', session: '$session', params: { text: 'Name one violet thing.' } }, save: { run: 'result.runId' } },
    { wait: { 'change.type': 'message.completed', 'change.message.role': 'user' } },
    { release: 'reply' },
    { wait: { 'change.type': 'message.completed', 'change.message.role': 'assistant' } },
    { wait: { 'change.type': 'run.updated', 'change.run.state': 'idle', 'change.run.id': '$run' } },
  );
  return { host, steps, model, provider: [{ startAfter: 'reply', parts: [{ text: 'A violet bicycle.' }] }] };
}

async function capture(test) {
  if (!compareSlot()) {
    const rows = execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8', maxBuffer: 64 << 20 });
    const runner = /^\s*(\d+)\s+(?:\S*\/)?node\s+.*(?:session-compare\/run|session-cases\/k[^\/]*\/record)\.mjs(?:\s|$)/;
    const other = rows.split('\n').map(line => runner.exec(line)).find(match => match && Number(match[1]) !== process.pid);
    assert(!other, `Another session comparison is running: PID ${other?.[1]}`);
  }
  const input = scenario(test);
  const files = await captureScenario(input, cmd, input.host, true);
  if (input.model.discreteStackOverlay) {
    const snapshot = files['server-frames.jsonl'].trim().split('\n').map(JSON.parse)
      .find(row => row.frame.result?.snapshot)?.frame.result.snapshot;
    const names = snapshot.catalog.models.filter(model => model.provider === 'discretestack').map(model => model.label);
    assert.deepEqual(names, ['Overlay Max', 'DiscreteStack Compact', 'Overlay Model']);
  }
  return files;
}

const pending = new Map();
for (const name of new Set(requested.length ? requested : Object.keys(cases))) {
  assert(Object.hasOwn(cases, name), `Unknown case: ${name}`);
  try {
    const actual = await capture(cases[name]);
    if (mode === 'compare') keepCapture(process.env.FELAN_COMPARE_KEEP, name, actual);
    if (mode === 'record') {
      const diff = differences(actual, await capture(cases[name]));
      assert(!diff.length, `TypeScript executions differ:\n${diff.join('\n')}`);
    }
    const dir = fileURLToPath(new URL(`reference/${name}`, import.meta.url));
    if (mode === 'record' && !existsSync(dir)) pending.set(dir, actual);
    else {
      const reference = Object.fromEntries(readdirSync(dir, { recursive: true, withFileTypes: true })
        .filter(entry => entry.isFile()).map(entry => {
          const path = join(entry.parentPath, entry.name);
          return [relative(dir, path), readFileSync(path, 'utf8')];
        }));
      const diff = differences(reference, actual, declared, used);
      assert(!diff.length, diff.join('\n'));
    }
    console.log(`${name} ${mode === 'record' ? 'verified twice' : 'matched'}`);
  } catch (error) {
    console.error(`${name}: ${error.message}`);
    process.exitCode = 1;
  }
}
if (!process.exitCode) {
  for (const [dir, files] of pending) {
    for (const [name, content] of Object.entries(files)) {
      const path = join(dir, name);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, content, { flag: 'wx' });
    }
  }
}
if (declared) {
  for (const entry of Object.values(declared).flat().filter(entry => used.has(entry.name))) {
    console.log(`declared difference applied (${entry.status}): ${entry.name}: ${entry.reason}`);
  }
}

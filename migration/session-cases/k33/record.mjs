import assert from 'node:assert/strict';
import { existsSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { captureScenario } from '../../tools/session-compare/capture.mjs';

const [action, flag, daemon, ...extra] = process.argv.slice(2);
assert(!extra.length && (['record', 'compare'].includes(action) && flag === '--daemon' && daemon === 'ts' ||
  action === 'compare' && flag === '--daemon-cmd' && daemon),
'Usage: record.mjs (record | compare) --daemon ts | compare --daemon-cmd <executable>');
const binary = flag === '--daemon-cmd' ? realpathSync(daemon) : undefined;

const hello = { send: { op: 'hello', params: {
  clientVersion: '$version', protocol: 1, kind: 'headless', interactionKinds: ['form'], capabilities: [], target: '$target',
} } };
const attach = { send: { op: 'attach', session: '$session', params: { expected: '$identity' } } };

async function capture(mode) {
  const files = await captureScenario({
    tools: {},
    model: { settings: { builtinExtensions: { powerline: false, sessionTitle: false }, codemode: { mode } } },
    steps: [
      hello,
      { send: { op: 'sessions.create', params: { cwd: '$cwd' } }, save: { session: 'result.sessionId' } },
      attach,
      { send: { op: 'prompt', session: '$session', params: { text: 'Say violet.' } }, save: { run: 'result.runId' } },
      { wait: { 'change.type': 'run.updated', 'change.run.state': 'idle', 'change.run.id': '$run' } },
      { restart: true },
      hello,
      attach,
    ],
    provider: [{ startDelay: 100, parts: [{ text: 'Violet.' }] }],
  }, binary, 'packaged');
  const snapshots = lines(files['server-frames.jsonl']).flatMap(({ frame }) =>
    frame.result?.snapshot?.catalog ? [frame.result.snapshot] : []);
  assert.equal(snapshots.length, 2);
  assert.equal(snapshots[0].session, snapshots[1].session);
  const requests = lines(files['provider-requests.jsonl']);
  assert.equal(requests.length, 1);
  return {
    newCatalog: snapshots[0].catalog.tools.map(tool => tool.name),
    restoredCatalog: snapshots[1].catalog.tools.map(tool => tool.name),
    providerTools: JSON.parse(requests[0].body).tools.map(tool => tool.function.name),
  };
}

function lines(text) {
  return text.trim().split('\n').map(line => JSON.parse(line));
}

function compare(id, expected, actual) {
  let matches = 0;
  for (const [view, names] of Object.entries(actual)) {
    const wanted = expected[view];
    const length = Math.max(wanted.length, names.length);
    const at = Array.from({ length }, (_, i) => i).find(i => names[i] !== wanted[i]);
    if (at === undefined) {
      matches++;
    } else {
      console.error(`${id} ${view}: tool ${at + 1} expected ${wanted[at] ?? '(end)'}, got ${names[at] ?? '(end)'}`);
    }
  }
  console.log(`${id}: ${matches}/3 views matched`);
  return matches === 3;
}

const scenarios = ['on', 'only'].map(mode => ({ mode, id: `packaged-codemode-${mode}` }));
const only = process.env.FELAN_COMPARE_ONLY?.split(',');
for (const id of only ?? []) assert(scenarios.some(scenario => scenario.id === id), `Unknown scenario: ${id}`);
const pending = [];
for (const { id, mode } of scenarios) {
  if (only && !only.includes(id)) continue;
  const reference = new URL(`${id}.json`, import.meta.url);
  const actual = await capture(mode);
  if (action === 'record') {
    if (!compare(id, actual, await capture(mode))) {
      process.exitCode = 1;
      continue;
    }
    if (!existsSync(reference)) {
      pending.push([reference, JSON.stringify(actual, null, 2) + '\n']);
      console.log(`${id} verified twice`);
      continue;
    }
  }
  if (!compare(id, JSON.parse(readFileSync(reference, 'utf8')), actual)) process.exitCode = 1;
}
if (!process.exitCode) {
  for (const [reference, contents] of pending) writeFileSync(reference, contents, { flag: 'wx' });
}

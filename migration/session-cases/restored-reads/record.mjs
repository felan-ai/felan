import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { cleanup, daemon, isolate, stop } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected, only] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || mode === 'compare' && selected,
  'Use record ts or compare ts|<binary>, followed by an optional case name.');
const bin = selected === 'ts' ? undefined : realpathSync(selected);
const accepted = (frame, operation) => {
  assert.equal(frame.outcome, 'accepted', `${operation}: ${JSON.stringify(frame.error)}`);
  return frame.result;
};
const outcome = ({ outcome, error }) => ({ outcome, ...(error ? { error } : {}) });

async function until(description, check) {
  const deadline = performance.now() + 20000;
  for (;;) {
    const result = await check();
    if (result) return result;
    assert(performance.now() < deadline, `Timed out waiting for ${description}`);
    await sleep(50);
  }
}

async function peer(i, d, notifications) {
  const c = await connect(i.resolved.endpoint, AbortSignal.timeout(60000), notifications);
  try {
    const hello = await c.request('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
    assert.deepEqual(accepted(hello, 'hello').identity, d.identity);
    return c;
  } catch (error) { c.close(); throw error; }
}

async function treeAndHistory() {
  const i = isolate('jsonl', 'm1', {});
  let model, d, c;
  try {
    const rows = readFileSync(new URL('../fixtures/insights-blue.jsonl', import.meta.url), 'utf8').trimEnd().split('\n');
    const header = JSON.parse(rows[0]);
    header.cwd = i.work;
    const transcripts = join(i.agent, 'sessions', `--${i.work.slice(1).replaceAll('/', '-')}--`);
    mkdirSync(transcripts, { recursive: true, mode: 0o700 });
    writeFileSync(join(transcripts, `${header.id}.jsonl`), [JSON.stringify(header), ...rows.slice(1), ''].join('\n'), { mode: 0o600 });
    model = await provider(i, [], []);
    d = await daemon(i, bin);
    c = await peer(i, d);
    const ask = (op, params) => c.request(op, params, header.id);
    const get = async (op, params) => accepted(await ask(op, params), op);
    const { attachmentId } = await get('attach', { expected: d.identity });
    const first = await get('session.tree', { limit: 1 });
    assert(first.cursor);
    const historyParams = { limit: 1, revision: first.revision, branch: first.branch };
    const history = await get('session.history', historyParams);
    assert(history.cursor);
    const command = 'touch started-tree; for ((i=0; i<200; i++)); do [ ! -f release-tree ] || break; sleep 0.1; done';
    await get('shell.execute', { command, includeInContext: false });
    await until('the foreground command to start', () => existsSync(join(i.work, 'started-tree')));
    const staleTree = await ask('session.tree', { limit: 1, cursor: first.cursor });
    const staleHistory = await ask('session.history', historyParams);
    const olderHistory = await get('session.history', { ...historyParams, cursor: history.cursor });
    const fresh = await get('session.tree', { limit: 1 });
    const stableEntries = [...fresh.entries];
    for (let cursor = fresh.cursor; cursor;) {
      const page = await get('session.tree', { limit: 1, cursor });
      stableEntries.push(...page.entries);
      cursor = page.cursor;
    }
    await get('detach', { attachmentId });
    model.verify();
    return { sameBranch: fresh.branch === first.branch, revisionAdvanced: fresh.revision > first.revision,
      treeCursor: outcome(staleTree), newestHistory: outcome(staleHistory),
      historyCursor: { revisionAdvanced: olderHistory.revision > history.revision, ids: olderHistory.entries.map(m => m.entryId) },
      firstPage: first.entries, freshPages: stableEntries };
  } finally {
    writeFileSync(join(i.work, 'release-tree'), '');
    c?.close();
    model?.close();
    try { await stop(d?.child); } finally { await cleanup(i); }
  }
}

const finishedCommand = 'printf child-first';
const failedCommand = 'printf child-second; exit 7';
const runningCommand = 'printf still-running; for ((i=0; i<200; i++)); do [ ! -f release-running ] || break; sleep 0.1; done; touch running-done';
const foregroundCommand = 'printf foreground; for ((i=0; i<200; i++)); do [ ! -f release-foreground ] || break; sleep 0.1; done; touch foreground-done';
const background = (id, command) => ({ tool: 'bash', id, args: { command, background: true, tty: false } });
const scripts = [
  { parts: [{ tool: 'Agent', id: 'call_agent', args: { prompt: 'Start the fixture processes.', description: 'Start fixture processes', subagent_type: 'general' } },
    { tool: 'ask_user', id: 'call_wait', args: { question: 'Wait here?' } }], finish: 'tool_calls' },
  { startDelay: 100, parts: [background('call_first', finishedCommand), background('call_second', failedCommand),
    background('call_running', runningCommand)], finish: 'tool_calls' },
  { startAfter: 'never-released', parts: [{ text: 'The fixture processes started.' }] },
];

async function list(c, root) {
  const rows = [];
  let cursor;
  do {
    const page = accepted(await c.request('processes.list', { root, limit: 2, ...(cursor ? { cursor } : {}) }, root), 'processes.list');
    rows.push(...page.entries);
    assert(cursor === undefined || cursor !== page.cursor);
    cursor = page.cursor;
  } while (cursor);
  const ids = rows.map(row => row.id);
  assert.deepEqual(ids, [...new Set(ids)].sort());
  return rows;
}

async function readProcess(c, root, row) {
  const reads = [];
  let offset = 0;
  do {
    const limit = Math.max(1, Math.min(64 * 1024, row.outputOffset - offset));
    const frame = await c.request('processes.read', { root, resourceId: row.id, offset, limit }, root);
    if (frame.outcome !== 'accepted') { reads.push(outcome(frame)); break; }
    const result = { ...frame.result };
    assert.equal(result.resourceId, row.id);
    delete result.resourceId;
    reads.push({ ...outcome(frame), result });
    if (result.nextOffset <= offset) break;
    offset = result.nextOffset;
  } while (offset < row.outputOffset);
  return reads;
}

async function restoredProcesses() {
  const i = isolate('jsonl', 'k4', {});
  let model, d, c;
  try {
    model = await provider(i, scripts, [], 'k4', [], { settings: { builtinExtensions: { powerline: false } } });
    d = await daemon(i);
    c = await peer(i, d);
    const get = async (op, params, session) => accepted(await c.request(op, params, session), op);
    const { sessionId: root } = await get('sessions.create', { cwd: i.work });
    await get('attach', { expected: d.identity }, root);
    await get('prompt', { text: 'Start the fixture processes, then wait.' }, root);
    const match = rows => rows.some(r => r.command === finishedCommand && r.state === 'exited') &&
      rows.some(r => r.command === failedCommand && r.state === 'exited') &&
      rows.some(r => r.command === runningCommand && r.state === 'running');
    const jobs = await until('two detached exits and one running job', async () => {
      const rows = await list(c, root);
      return match(rows) && rows;
    });
    const child = jobs.find(row => row.command === finishedCommand).session;
    assert.notEqual(child, root);
    await get('shell.execute', { command: foregroundCommand, includeInContext: false }, root);
    const before = await until('foreground output', async () => {
      const rows = await list(c, root);
      return rows.some(r => r.command === foregroundCommand && r.outputOffset > 0) && rows;
    });
    assert.equal(before.find(row => row.command === finishedCommand)?.session, child);
    assert.equal(before.find(row => row.command === failedCommand)?.session, child);
    c.close(); c = undefined;
    assert(d.child.kill('SIGKILL'));
    assert.equal((await d.child.done).signal, 'SIGKILL');
    d = undefined;
    d = await daemon(i, bin);
    c = await peer(i, d);
    const { attachmentId } = await get('attach', { expected: d.identity }, root);
    const rows = await list(c, root);
    assert.deepEqual(rows.map(row => row.id), before.map(row => row.id));
    const output = [];
    for (const row of rows) {
      const { kind, state, command, outputOffset, exitCode, controllable } = row;
      output.push({ command, kind, creator: row.session === root ? 'root' : row.session === child ? 'child' : row.session,
        state, outputOffset, exitCode, controllable, reads: await readProcess(c, root, row) });
    }
    await get('detach', { attachmentId }, root);
    return output.sort((a, b) => a.command < b.command ? -1 : a.command > b.command ? 1 : 0);
  } finally {
    for (const name of ['running', 'foreground']) writeFileSync(join(i.work, `release-${name}`), '');
    c?.close();
    model?.close();
    await cleanup(i);
  }
}

const cases = { 'tree-and-history': treeAndHistory, 'restored-processes': restoredProcesses };
assert(only === undefined || Object.hasOwn(cases, only), `Unknown case: ${only}`);
for (const [name, run] of Object.entries(cases)) {
  if (only && only !== name) continue;
  const file = new URL(`${name}.json`, import.meta.url);
  const actual = JSON.stringify(await run(), null, 2) + '\n';
  if (mode === 'record' && !existsSync(file)) {
    assert.equal(JSON.stringify(await run(), null, 2) + '\n', actual, `${name} did not reproduce on TypeScript`);
    writeFileSync(file, actual, { flag: 'wx' });
    console.log(`${name} recorded and reproduced on TypeScript`);
  } else {
    assert.deepEqual(JSON.parse(actual), JSON.parse(readFileSync(file, 'utf8')), name);
    console.log(`${name} matched`);
  }
}

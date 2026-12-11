import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { FELAN_VERSION } from '../../../apps/felan/dist/version.js';
import { protocolTarget } from '../../../apps/daemon/dist/daemon/target.js';
import { cleanup, daemon, isolate } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || mode === 'compare' && selected,
  'Use record ts or compare ts|<binary>.');
assert.equal(process.versions.node, '22.23.4');
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const command = role => `while [ ! -f release-${role} ]; do sleep 0.05; done; printf ${role}`;
const completion = 'felan-execution-completion';
const processNotice = 'felan-background-bash-completion';
const answer = (model, text, gate) => ({ model, parts: [{ text }], ...(gate && { startAfter: gate }), ...(gate === 'after-restart' && { startDelay: 250 }) });
const toolCall = (model, ...parts) => ({ model, parts, finish: 'tool_calls', startDelay: 100 });
const agent = role => ({ tool: 'Agent', args: {
  prompt: `Start ${role}.`, description: role, subagent_type: 'general', model: `m1/${role}`,
} });
const job = role => ({ tool: 'bash', args: { command: command(role), background: true, tty: false } });
const scenarios = [
  { name: 'acknowledge-finished-child', kind: 'finished' },
  { name: 'interrupted-tree', kind: 'tree' },
  { name: 'interrupted-tree-unreachable', kind: 'tree', unreachable: true },
  { name: 'finish-notice', kind: 'process' },
  { name: 'finish-notice-unreachable', kind: 'process', unreachable: true },
];

async function waitForRequests(requests, count, daemon, i) {
  await until(() => `${count} provider requests, got ${requests.length}. ${i ? stored(i) : ''} Daemon diagnostics: ${daemon.child.stderrText}`,
    () => requests.length >= count);
}
function jobFiles(i) {
  const files = [];
  const walk = dir => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (entry.name === 'info.json' || entry.name === 'completion.json') {
        const text = readFileSync(path, 'utf8');
        let valid = true;
        try { JSON.parse(text); } catch { valid = false; }
        files.push({ name: entry.name, text, valid });
      }
    }
  };
  walk(i.agent);
  return files;
}
// What a timeout reports: the runs, the process rows, and whether each job file can be read.
function stored(i) {
  let files;
  try { files = jobFiles(i).map(file => `${file.name} ${file.text.length} bytes ${file.valid ? 'valid' : 'not valid JSON'}`); }
  catch (error) { files = [String(error.code ?? error.message)]; }
  return `Runs: ${rows(i).map(row => row.run.state).join(', ')}. Process rows: ${rows(i, 'resources').map(row =>
    `${row.state} notice ${row.notice ?? 'none'} exit ${row.exitCode ?? 'none'}`).join(', ')}. Job files: ${files.join('; ') || 'none'}.`;
}

function db(i, readOnly = false) {
  return new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly });
}
function rows(i, table = 'sessions') {
  const store = db(i, true);
  try { return store.prepare(`SELECT data FROM ${table} ORDER BY ${table === 'held_runs' ? 'rowid' : 'ord'}`).all().map(row => JSON.parse(row.data)); }
  finally { store.close(); }
}
function transcript(row) {
  return readFileSync(row.piPath, 'utf8').trimEnd().split('\n').map(JSON.parse);
}
function role(row) {
  return row.execution?.request.description ?? 'root';
}
function resource(row) {
  return { state: row.state, notice: row.notice, exitCode: row.exitCode };
}
function session(row) {
  return { name: role(row), run: row.run.state, residency: row.residency, outcome: row.execution?.outcome,
    completed: row.execution && !!row.execution.completedAt, pending: row.execution?.completionPending };
}
function summarizeExecution(row, names) {
  return { name: names.get(row.id), status: row.state, completionPending: row.completionPending,
    errorCode: row.result?.error?.code };
}
function entry(row, names) {
  const type = row.customType ?? row.type;
  const out = { type, role: row.message?.role };
  if (type === completion) out.notices = (row.details.notices ?? [row.details.notice]).map(n => ({
    name: names.get(n.executionId), status: n.status, summary: n.summary, errorCode: n.error?.code,
  }));
  if (type === processNotice) out.job = { command: row.details.job.command, status: row.details.job.status };
  if (row.message?.role === 'system' && Object.hasOwn(row.message.sections ?? {}, 'child_instructions')) {
    out.childInstructions = row.message.sections.child_instructions === null ? 'removed' : 'set';
  }
  if (row.message?.role === 'assistant') {
    out.stopReason = row.message.stopReason;
    out.text = row.message.content.filter(part => part.type === 'text').map(part => part.text);
  }
  return out;
}
async function until(description, check) {
  const deadline = performance.now() + 12000;
  for (;;) {
    const result = await check();
    if (result) return result;
    assert(performance.now() < deadline, `Timed out waiting for ${typeof description === 'function' ? description() : description}`);
    await sleep(20);
  }
}
async function peer(i, d, notify) {
  const c = await connect(i.resolved.endpoint, AbortSignal.timeout(60000), notify);
  const get = async (op, params, session) => {
    const reply = await c.request(op, params, session);
    assert.equal(reply.outcome, 'accepted', `${op}: ${JSON.stringify(reply.error)}`);
    return reply.result;
  };
  try {
    const hello = await get('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
    assert.deepEqual(hello.identity, d.identity);
    return { get, close: c.close };
  } catch (error) { c.close(); throw error; }
}
async function crash(child) {
  assert(child.kill('SIGKILL'));
  assert.equal((await child.done).signal, 'SIGKILL');
}

function scriptsFor(kind, unreachable) {
  if (kind === 'finished') return [
    toolCall('script', agent('finished')), answer('script', 'Root idle.'),
    answer('finished', 'Finished child.', 'finish-child'), answer('script', 'Root read completion.'),
  ];
  if (kind === 'process') return [
    toolCall('script', job('root')), answer('script', 'Waiting before restart.', 'before-restart'),
    ...unreachable ? [] : [answer('script', 'Root read process notice.', 'after-restart')],
  ];
  return [
    toolCall('script', agent('middle'), agent('sibling')),
    toolCall('middle', agent('first'), agent('second')),
    toolCall('sibling', job('sibling')),
    ...['script', 'middle', 'first', 'second', 'sibling'].map(model => answer(model, 'Unfinished.', 'before-restart')),
    ...unreachable ? [] : [
      answer('script', 'Root read completion.', 'after-restart'),
      answer('middle', 'Middle read completions.', 'after-restart'),
      answer('sibling', 'Sibling read process notice.', 'after-restart'),
    ],
  ];
}

async function waitForComparisonSlot() {
  const runner = /^\s*(\d+)\s+\S+\s+(?:\S*\/)?(?:node|bash|sh)\s+(?:--?\S+\s+)*\S*migration\/(?:tools\/(?:(?:session|cli|acp|tui)-compare\/run\.mjs|(?:verify|linux-check)\/run\.sh)|session-cases\/[^ ]+\/[^ ]+\.mjs)(?:\s|$)/;
  const deadline = performance.now() + 45000;
  for (;;) {
    const processes = execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8' });
    const busy = processes.split('\n').map(line => runner.exec(line)).some(match => match && Number(match[1]) !== process.pid);
    if (!busy && !existsSync('/tmp/felan-session-compare-m1')) return;
    assert(performance.now() < deadline, 'The shared comparison runtime is still in use');
    await sleep(1000);
  }
}

async function capture({ kind, unreachable }) {
  await waitForComparisonSlot();
  const i = isolate('jsonl', 'm1', {});
  let fixture, client;
  try {
    const host = JSON.parse(readFileSync(i.host, 'utf8'));
    host.extensions.push({ package: '@felan-ai/ext-subagents' });
    writeFileSync(i.host, JSON.stringify(host));
    const requests = [];
    fixture = await provider(i, scriptsFor(kind, unreachable), requests, 'm1', [], {
      extraModels: ['finished', 'middle', 'sibling', 'first', 'second'].map(id => ({ id })),
      settings: { retry: { enabled: false }, builtinExtensions: { powerline: false, sessionTitle: false } },
    });
    const first = await daemon(i);
    client = await peer(i, first);
    const { sessionId: root } = await client.get('sessions.create', { cwd: i.work });
    await client.get('attach', { expected: first.identity }, root);
    await client.get('prompt', { text: 'Start the restart fixture.' }, root);
    const count = { finished: 4, process: 2, tree: 8 }[kind];
    if (kind === 'finished') {
      await fixture.waitForRequests(3);
      await until('root to become idle', () => rows(i).find(r => r.id === root)?.run.state === 'idle');
      fixture.release('finish-child');
    }
    await fixture.waitForRequests(count);
    if (kind === 'finished') {
      await until('the child notice and root reply to persist', () => rows(i).every(r => r.run.state === 'idle') &&
        rows(i).some(r => r.execution?.outcome === 'completed' && !r.execution.completionPending));
    } else if (kind === 'process') {
      writeFileSync(join(i.work, 'release-root'), '');
      await until('the job to exit before its notice can persist', () => rows(i, 'resources')
        .some(r => r.command === command('root') && r.state === 'exited' && r.notice === 'pending'));
      // The daemon rewrites a job's record in place. A kill between the truncation and the write leaves an empty
      // record, and then neither daemon delivers the notice after the restart.
      await until(() => `the job's record to be written completely. ${stored(i)}`, async () => {
        const before = jobFiles(i);
        if (!before.some(file => file.name === 'info.json') || before.some(file => !file.valid)) return false;
        await sleep(200);
        return JSON.stringify(jobFiles(i)) === JSON.stringify(before);
      });
    }
    client.close();
    await crash(first.child);
    if (kind === 'finished') {
      const store = db(i);
      try {
        const [parent, child] = rows(i);
        assert(transcript(parent).some(e => e.customType === completion && e.details.notice.deliveryId === child.execution.deliveryId));
        parent.residency = 'evicted';
        child.execution.completionPending = true;
        for (const row of [parent, child]) {
          assert.equal(store.prepare('UPDATE sessions SET data = ? WHERE id = ?').run(JSON.stringify(row), row.id).changes, 1);
        }
      } finally { store.close(); }
    }
    assert.equal(rows(i, 'held_runs').length, 0);
    assert.equal(rows(i, 'continuations').length, 0);
    const before = rows(i);
    if (kind === 'tree') {
      assert(before.length === 5 && before.every(row => row.run.state === 'running'));
      writeFileSync(join(i.agent, 'APPEND_SYSTEM.md'), 'Use the restart fixture.\n', { flag: 'wx' });
    }
    const sizes = new Map(before.map(row => [row.id, transcript(row).length]));
    const names = new Map(before.map(row => [row.id, role(row)]));
    const resourceBefore = rows(i, 'resources').map(resource);
    if (unreachable) fixture.close();

    const second = await daemon(i, binary);
    const frames = [];
    client = await peer(i, second, frame => frames.push(frame));
    const firstRead = [];
    const processList = [];
    for (const name of ['root', 'middle', 'first', 'second', 'sibling', 'finished']) {
      const row = before.find(r => role(r) === name);
      if (!row) continue;
      if (kind === 'process') {
        if (unreachable) await until(() => `the unavailable-provider run and notice to settle. ${stored(i)} Daemon diagnostics: ${second.child.stderrText}`, () =>
          rows(i).find(r => r.id === row.id).run.state === 'idle' && rows(i, 'resources').every(r => !r.notice));
        else await waitForRequests(requests, count + 1, second, i);
      }
      const ask = (op, params) => client.get(op, params, row.id);
      if (kind === 'tree' && ['root', 'middle'].includes(name)) {
        const start = await peer(i, second);
        try {
          const { attachmentId } = await start.get('attach', { expected: second.identity }, row.id);
          await start.get('detach', { attachmentId }, row.id);
        } finally { start.close(); }
        await until(`${name} to receive its children's notices`, () => {
          const state = rows(i);
          return state.filter(r => r.parent === row.id).every(r => !r.execution.completionPending)
            && state.find(r => r.id === row.id).run.state === (unreachable ? 'idle' : 'running');
        });
      }
      const { attachmentId, snapshot } = await ask('attach', { expected: second.identity });
      const history = await ask('session.history', { branch: snapshot.history.branch, revision: snapshot.history.revision, limit: 100 });
      const tree = await ask('session.tree', { limit: 100 });
      for (const scope of ['session', 'project', 'global']) await ask('config.get', { scope });
      const listed = await ask('executions.list', { includeDescendants: true });
      const executions = listed.items.map(e => summarizeExecution(e, names));
      const reads = [];
      for (const e of listed.items) {
        if (e.parent === row.id) reads.push(summarizeExecution(await ask('executions.read', { executionId: e.id }), names));
      }
      firstRead.push({ name, run: snapshot.run.state, model: snapshot.model?.id,
        history: history.entries.map(e => e.customType ?? e.role), treeOnHistoryBranch: tree.branch === snapshot.history.branch,
        executions, reads });
      if (name === 'root') {
        const { entries } = await ask('processes.list', { root: row.id });
        for (const p of entries) {
          try { await ask('processes.read', { root: row.id, resourceId: p.id, offset: 0, limit: 4096 }); }
          catch (error) {
            const current = rows(i, 'resources').find(r => r.id === p.id);
            let readable = false;
            try { readable = JSON.parse(readFileSync(current.reference, 'utf8')).id === p.id; } catch {}
            throw new Error(`${error.message}. Stored state: ${JSON.stringify(resource(current))}. Job record readable: ${readable}. Daemon diagnostics: ${second.child.stderrText}`);
          }
          processList.push({ name: names.get(p.session), state: p.state });
        }
      }
      if (name === 'sibling') {
        writeFileSync(join(i.work, 'release-sibling'), '');
        if (!unreachable) {
          await waitForRequests(requests, count + 3, second);
          await until('the sibling notice projection before the scripted reply', () => frames.some(f =>
            f.session === row.id && f.change?.message?.customType === processNotice));
        }
        fixture.release('after-restart');
        await until('the sibling process notice and turn', () => transcript(row).slice(sizes.get(row.id))
          .some(e => e.type === 'message' && e.message?.role === 'assistant') &&
          rows(i).find(r => r.id === row.id).run.state === 'idle');
        await until('the sibling completed-run notification', () => frames.some(f => f.session === row.id && f.change?.type === 'run.updated' && f.change?.run?.state === 'idle'));
        if (!unreachable) await until('the sibling projected reply', () => frames.some(f =>
          f.session === row.id && f.change?.type === 'message.completed' && f.change?.message?.role === 'assistant'));
        await until('the sibling job notice to clear', () => rows(i, 'resources').every(r => !r.notice));
        await until('the sibling notice projection', () => frames.some(f =>
          f.session === row.id && f.change?.message?.customType === processNotice));
      }
      await ask('detach', { attachmentId });
    }
    fixture.release('after-restart');
    if (kind !== 'finished') {
      await until('restart notices and runs to settle', () => rows(i).every(r => !r.execution?.completionPending && r.run.state !== 'running') &&
        rows(i, 'resources').every(r => !r.notice));
    }
    fixture.verify();
    const normalize = value => JSON.parse(JSON.stringify(value));
    return normalize({
      before: before.map(session), resourceBefore, snapshots: firstRead, processList,
      notifications: frames.map(f => ({ name: names.get(f.session), type: f.change?.type ?? (f.stream && `stream.${f.stream.kind}`),
        state: f.change?.run?.state ?? f.change?.process?.state, role: f.change?.message?.role, customType: f.change?.message?.customType })),
      after: rows(i).map(r => ({ ...session(r), entries: transcript(r).slice(sizes.get(r.id)).map(e => entry(e, names)) })),
      resources: rows(i, 'resources').map(resource),
    });
  } finally {
    client?.close();
    fixture?.close();
    await cleanup(i);
  }
}

let matches = 0;
const only = process.env.FELAN_COMPARE_ONLY?.split(',');
const cases = scenarios.filter(scenario => !only || only.includes(scenario.name));
assert(cases.length, 'Unknown case.');
for (const scenario of cases) {
  const path = new URL(`${scenario.name}.json`, import.meta.url);
  try {
    const actual = await capture(scenario);
    if (mode === 'record') {
      assert.deepEqual(await capture(scenario), actual, 'The original did not reproduce its first result.');
      writeFileSync(path, `${JSON.stringify(actual, null, 2)}\n`, { flag: 'wx' });
    } else {
      const expected = JSON.parse(readFileSync(path, 'utf8'));
      try { assert.deepEqual(actual, expected); }
      catch (error) {
        console.error(`${scenario.name} actual notifications: ${JSON.stringify(actual.notifications)}`);
        console.error(`${scenario.name} recorded notifications: ${JSON.stringify(expected.notifications)}`);
        throw error;
      }
    }
    matches++;
    console.log(`${scenario.name}: ${mode === 'record' ? 'recorded twice' : 'matched'}`);
  } catch (error) {
    process.exitCode = 1;
    console.error(`${scenario.name}: ${error.stack}`);
  }
}
console.log(`${matches}/${cases.length} cases ${mode === 'record' ? 'recorded' : 'matched'}.`);

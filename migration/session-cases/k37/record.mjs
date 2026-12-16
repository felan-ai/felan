import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { ownProcesses } from '../own-processes.mjs';
import { compareSlot } from '../../tools/compare-slot.mjs';
import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { isDeepStrictEqual } from 'node:util';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { connectLocalIpc } from '../../../original/apps/daemon/dist/daemon/ipc.js';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { cleanup, daemon, isolate } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';

const [mode, flag, binary] = process.argv.slice(2);
assert((mode === 'record' || mode === 'compare') &&
  ((flag === '--daemon' && binary === 'ts') || (mode === 'compare' && flag === '--daemon-cmd' && binary)),
'Usage: record.mjs (record | compare) --daemon ts | compare --daemon-cmd <executable>');
assert.equal(process.versions.node, '22.23.4');
const cmd = flag === '--daemon-cmd' ? realpathSync(binary) : undefined;
const finishedCommand = 'while [ ! -f finish-job ]; do sleep 0.05; done; printf finished';
const runningCommand = 'while [ ! -f finish-last-job ]; do sleep 0.05; done; printf last';
const continued = 'felan-daemon-run-continued';
const executionNotice = 'felan-execution-completion';
const bashNotice = 'felan-background-bash-completion';

async function until(label, read) {
  const deadline = performance.now() + 12000;
  for (;;) {
    const value = await read();
    if (value) return value;
    assert(performance.now() < deadline, `Timed out waiting for ${label}`);
    await sleep(20);
  }
}

async function checkRunners() {
  if (compareSlot()) return;
  const runner = /^\s*(\d+)\s+\S+\s+.*migration\/(?:tools\/(?:(?:(?:session|cli|acp|tui)-compare|verify)\/run\.mjs|(?:verify|linux-check)\/run\.sh|tui-compare\/scenarios\/restart\/run\.mjs)|cli-cases\/restart\/run\.mjs|session-cases\/[^ ]+\/[^ ]+\.mjs)(?:\s|$)/;
  const deadline = performance.now() + 45000;
  for (;;) {
    const processes = execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8', maxBuffer: 64 << 20 });
    const own = ownProcesses();
    const other = processes.split('\n').map(line => runner.exec(line)).find(match => match && !own.has(Number(match[1])));
    if (!other && !existsSync('/tmp/felan-session-compare-m1')) return;
    assert(performance.now() < deadline, 'The shared comparison runtime is still in use');
    await sleep(1000);
  }
}

async function connect(i, control = false) {
  const socket = await connectLocalIpc(i.resolved);
  const replies = new Map();
  socket.on('error', () => socket.destroy());
  const lines = createInterface({ input: socket });
  lines.on('line', line => {
    const frame = JSON.parse(line);
    if (frame.re) replies.set(frame.re, frame);
  });
  const request = async (op, params, session) => {
    const bytes = randomBytes(16);
    bytes.writeUIntBE(Date.now(), 0, 6);
    bytes[6] = 0x70 | (bytes[6] & 15);
    bytes[8] = 0x80 | (bytes[8] & 63);
    const id = bytes.toString('hex').replace(/^(........)(....)(....)(....)/, '$1-$2-$3-$4-');
    socket.write(JSON.stringify({ ...(control ? { control: 1 } : { v: 1 }), id, op, session, params }) + '\n');
    const reply = await until(op, () => replies.get(id));
    replies.delete(id);
    return reply;
  };
  const send = async (...args) => {
    const reply = await request(...args);
    assert.equal(reply.outcome, 'accepted', `${args[0]}: ${JSON.stringify(reply.error)}`);
    return reply.result;
  };
  try {
    if (!control) await send('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
  } catch (error) {
    socket.destroy();
    throw error;
  }
  return { request, send, close: () => socket.destroy() };
}

function sessionRows(i, table) {
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly: true });
  try {
    assert(['sessions', 'resources', 'held_runs'].includes(table));
    return db.prepare(`SELECT data FROM ${table}`).all().map(row => JSON.parse(row.data));
  } finally { db.close(); }
}

function transcript(row) {
  return readFileSync(row.piPath, 'utf8').trimEnd().split('\n').map(JSON.parse);
}

function entriesAfter(entries, leaf) {
  const index = entries.findIndex(entry => entry.id === leaf);
  assert.notEqual(index, -1, 'The restart lost the held leaf');
  return entries.slice(index + 1);
}

function describeMessage(entry, childNames, commands) {
  const customType = entry.customType ?? entry.message?.customType;
  const details = entry.details ?? entry.message?.details;
  if (customType === continued) return { type: customType };
  if (customType === executionNotice) return { type: customType, notices: (details.notices ?? [details.notice]).map(n => {
    assert(childNames.has(n.executionId));
    return { child: childNames.get(n.executionId), status: n.status, summary: n.summary, errorCode: n.error?.code };
  }) };
  if (customType === bashNotice) {
    assert(commands.has(details.job.command));
    return { type: customType, job: commands.get(details.job.command), status: details.job.status };
  }
  if (entry.message?.role === 'assistant') return {
    type: entry.type, role: 'assistant', stopReason: entry.message.stopReason,
    text: entry.message.content.filter(part => part.type === 'text').map(part => part.text),
  };
  return { type: customType ?? entry.type, role: entry.message?.role ?? entry.role };
}

async function capture(unreachable) {
  await checkRunners();
  const i = isolate('jsonl', 'm1', {});
  let model, client, admin;
  try {
    const host = JSON.parse(readFileSync(i.host, 'utf8'));
    host.extensions.push({ package: '@felan-ai/ext-subagents' });
    writeFileSync(i.host, JSON.stringify(host));
    const request = (name, id) => ({ tool: 'Agent', args: {
      prompt: `${name} fixture child.`, description: name, subagent_type: 'general', model: `m1/${id}`,
    } });
    const read = { tool: 'read', args: { path: 'fixture.txt' } };
    const scripts = [
      { model: 'script', parts: [
        { tool: 'bash', args: { command: finishedCommand, background: true } },
        { tool: 'bash', args: { command: runningCommand, background: true } },
        request('Finished', 'finished'), request('Running', 'running'),
      ] },
      { model: 'script', startAfter: 'park', parts: [read] },
      { model: 'running', startAfter: 'park', parts: [read] },
      { model: 'finished', startAfter: 'finish-child', parts: [{ text: 'Finished before restart.' }] },
    ];
    if (!unreachable) scripts.push(
      { model: 'script', startAfter: 'after-restart', parts: [{ text: 'Root first reply after restart.' }] },
      { model: 'running', startAfter: 'finish-running-child', parts: [{ text: 'Child finished after restart.' }] },
      { model: 'script', startAfter: 'finish-root', parts: [{ text: 'Root second reply after restart.' }] },
      { model: 'script', startAfter: 'finish-root', parts: [{ text: 'Root third reply after restart.' }] },
    );
    const requests = [];
    model = await provider(i, scripts, requests, 'm1', [], {
      extraModels: ['finished', 'running'].map(id => ({ id })), settings: { retry: { enabled: false } },
    });
    const first = await daemon(i);
    client = await connect(i);
    admin = await connect(i, true);
    const { sessionId: root } = await client.send('sessions.create', { cwd: i.work });
    await client.send('attach', { expected: first.identity }, root);
    await client.send('prompt', { text: 'Start both children and both jobs.' }, root);
    await model.waitForRequests(4);
    const hold = client.send('host.restart', { expected: first.identity, mode: 'hold', stepTimeoutMs: 10000 });
    hold.catch(() => {});
    await until('hold to close admission', async () => (await admin.request('host.status', { expected: first.identity })).state === 'draining');
    model.release('finish-child');
    const finished = await until('the first child to finish undelivered', () => sessionRows(i, 'sessions')
      .find(row => row.execution?.outcome === 'completed' && row.execution.completionPending));
    model.release('park');
    assert.equal((await hold).held.runs, 2);
    const held = sessionRows(i, 'held_runs');
    const before = sessionRows(i, 'sessions');
    const parent = before.find(row => row.id === root);
    const running = before.find(row => row.execution?.request.description === 'Running');
    assert(running.execution.startedAt && !running.execution.completedAt);
    const rootLeaf = held.find(r => r.session === root).leaf;
    const childLeaf = held.find(r => r.session === running.id).leaf;
    const jobs = sessionRows(i, 'resources').filter(row => row.kind === 'detached');
    assert.equal(jobs.length, 2);
    assert(jobs.every(row => row.state === 'running' && row.notice === 'pending'));

    writeFileSync(join(i.work, 'finish-job'), '');
    const completionFiles = () => readdirSync(i.agent, { recursive: true })
      .filter(path => path.endsWith('/completion.json'));
    await until('the first detached command to finish undelivered', () => completionFiles().length === 1 &&
      sessionRows(i, 'resources').some(row => row.command === finishedCommand && row.state === 'exited' && row.notice === 'pending'));
    assert.equal(completionFiles().length, 1);
    assert(!entriesAfter(transcript(parent), rootLeaf).length);
    assert(before.find(row => row.id === finished.id).execution.completionPending);
    assert(first.child.kill('SIGKILL'));
    assert.equal((await first.child.done).signal, 'SIGKILL');
    client.close();
    admin.close();
    if (unreachable) model.close();

    const second = await daemon(i, cmd);
    client = await connect(i);
    if (!unreachable) {
      await model.waitForRequests(6);
      model.release('finish-running-child');
      await until('the running child to finish', () => sessionRows(i, 'sessions')
        .find(row => row.id === running.id && row.execution.completedAt));
      model.release('after-restart');
      model.release('finish-root');
    }
    let settlement;
    const after = await until('both runs and the detached completion to settle', () => {
      const rows = sessionRows(i, 'sessions');
      const p = rows.find(row => row.id === root);
      const child = rows.find(row => row.id === running.id);
      const f = rows.find(row => row.id === finished.id);
      const resources = sessionRows(i, 'resources');
      const finishedJob = resources.find(row => row.command === finishedCommand);
      settlement = { root: p.run.state, child: {
        state: child.run.state, residency: child.residency, outcome: child.execution.outcome,
        completionPending: child.execution.completionPending,
      }, finishedChildPending: f.execution.completionPending,
      finishedJob: { state: finishedJob?.state, notice: finishedJob?.notice },
      runningJob: resources.find(row => row.command === runningCommand)?.state };
      if (p.run.state === 'idle' && child.execution.completedAt && !child.execution.completionPending &&
          !f.execution.completionPending && finishedJob?.state === 'exited' && !finishedJob.notice &&
          resources.some(row => row.command === runningCommand && row.state === 'running') &&
          entriesAfter(transcript(p), rootLeaf).some(entry => entry.customType === bashNotice)) {
        return { parent: p, child };
      }
    }).catch(error => {
      error.message += `. Last settlement state: ${JSON.stringify(settlement)}`;
      throw error;
    });
    const { snapshot } = await client.send('attach', { expected: second.identity }, root);
    const reply = await client.send('session.history', { revision: snapshot.revision, branch: snapshot.branch, limit: 100 }, root);
    assert.equal(reply.revision, snapshot.revision);
    const childNames = new Map([[finished.id, 'finished'], [running.id, 'running']]);
    const commands = new Map([[finishedCommand, 'finished'], [runningCommand, 'running']]);
    const describe = row => describeMessage(row, childNames, commands);
    const rootEntries = entriesAfter(transcript(parent), rootLeaf);
    const childEntries = entriesAfter(transcript(after.child), childLeaf);
    const appended = new Set(rootEntries.map(row => row.id));
    try { model.verify(); } catch (error) {
      error.message += `. Root revision advance ${snapshot.revision - parent.revision}. Appended entries: ` +
        JSON.stringify(rootEntries.map(describe));
      throw error;
    }
    return {
      root: {
        priorRevision: parent.revision, attachmentRevision: snapshot.revision, advance: snapshot.revision - parent.revision,
        state: snapshot.run.state, keptRunId: snapshot.run.id === parent.run.id,
        entries: rootEntries.map(describe),
        history: reply.entries.filter(row => appended.has(row.entryId)).map(row => ({ role: row.role, customType: row.customType })),
      },
      child: { priorRevision: running.revision, finalRevision: after.child.revision,
        status: after.child.execution.outcome, entries: childEntries.map(describe) },
      requests: requests.map(({ body }) => JSON.parse(body).model),
    };
  } finally {
    writeFileSync(join(i.work, 'finish-job'), '');
    writeFileSync(join(i.work, 'finish-last-job'), '');
    client?.close();
    admin?.close();
    model?.close();
    await cleanup(i);
    assert(!existsSync(i.root));
  }
}

for (const [name, unreachable] of [['held-work-resumes', false], ['held-work-provider-unreachable', true]]) {
  if (process.env.FELAN_COMPARE_ONLY && !process.env.FELAN_COMPARE_ONLY.split(',').includes(name)) continue;
  try {
    const path = new URL(`./${name}.json`, import.meta.url);
    const actual = JSON.stringify(await capture(unreachable), null, 2) + '\n';
    if (mode === 'record') {
      assert.equal(JSON.stringify(await capture(unreachable), null, 2) + '\n', actual, 'TypeScript executions differ');
      if (!existsSync(path)) writeFileSync(path, actual, { flag: 'wx' });
    }
    const expected = readFileSync(path, 'utf8');
    if (actual !== expected) {
      const a = JSON.parse(actual), e = JSON.parse(expected);
      const notices = result => result.root.entries.filter(row => [executionNotice, bashNotice].includes(row.type));
      console.error(`${name}: notices ${isDeepStrictEqual(notices(a), notices(e)) ? 'match' : 'differ'}; ` +
        `child ${isDeepStrictEqual(a.child, e.child) ? 'matches' : 'differs'}; ` +
        `root revision advance ${a.root.advance} vs ${e.root.advance}`);
      assert.deepEqual(a, e);
      assert.equal(actual, expected);
    }
    console.log(`${name}: ${mode === 'record' ? 'verified twice' : 'matched'}`);
  } catch (error) {
    console.error(`${name}: ${error.stack}`);
    process.exitCode = 1;
  }
}

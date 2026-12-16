import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { ownProcesses } from '../own-processes.mjs';
import { compareSlot } from '../../tools/compare-slot.mjs';
import { existsSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { isDeepStrictEqual } from 'node:util';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { cleanup, daemon, isolate, stop } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || mode === 'compare' && selected,
  'Use record ts or compare ts|<binary>.');
assert.equal(process.versions.node, '22.23.4');
setTimeout(() => {
  console.error('The comparison exceeded 180 seconds.');
  process.exit(124);
}, 180000).unref();
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const scenarios = [
  { name: 'allowed-openai', allowed: true },
  { name: 'allowed-edit-write', allowed: true, ordinary: true },
  { name: 'reviewer-finished', reviewer: true, maxTurns: 1 },
  { name: 'reviewer-finished-after-tool', reviewer: true, maxTurns: 2 },
  { name: 'reviewer-held', reviewer: true, held: true },
  { name: 'general-finished', maxTurns: 1 },
  { name: 'general-finished-after-tool', maxTurns: 2 },
];

async function until(label, read, timeout = 10000) {
  const deadline = performance.now() + timeout;
  for (;;) {
    const value = await read();
    if (value) return value;
    assert(performance.now() < deadline, `Timed out waiting for ${label}.`);
    await sleep(30);
  }
}

async function waitForComparisonSlot() {
  if (compareSlot()) return;
  await until('other comparisons to finish', () => {
    const ps = execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8', maxBuffer: 64 << 20 });
    const runner = /^\s*(\d+)\s+\S*(?:node|bash)\s+.*migration\/tools\/(?:(?:(?:session|cli|acp|tui)-compare|verify)\/run\.mjs|(?:verify|linux-check)\/run\.sh)(?:\s|$)/gm;
    const own = ownProcesses();
    return !Array.from(ps.matchAll(runner)).some(([, pid]) => !own.has(Number(pid))) && !existsSync('/tmp/felan-session-compare-m1');
  }, 90000);
}

function sessionDb(i, readOnly, run) {
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly });
  try { return run(db); } finally { db.close(); }
}
function rows(i, table = 'sessions') {
  assert(['sessions', 'held_runs'].includes(table));
  return sessionDb(i, true, db => db.prepare(`SELECT data FROM ${table}`).all().map(row => JSON.parse(row.data)));
}
function setClosedProfile(i, child) {
  const { execution, ...row } = child;
  assert(execution.completedAt);
  const profile = { allowedTools: ['read', 'ls', 'grep', 'edit', 'write', 'remove_memory_page'] };
  sessionDb(i, false, db => {
    assert.equal(db.prepare('UPDATE sessions SET data = ? WHERE id = ?')
      .run(JSON.stringify({ ...row, state: 'closed', residency: 'evicted', profile }), row.id).changes, 1);
  });
}

async function peer(i) {
  const c = await connect(i.resolved.endpoint, AbortSignal.timeout(60000));
  async function send(op, params, session) {
    const reply = await c.request(op, params, session);
    assert.equal(reply.outcome, 'accepted', `${op}: ${JSON.stringify(reply.error)}`);
    return reply.result;
  }
  try {
    await send('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
  } catch (error) { c.close(); throw error; }
  return { send, close: c.close };
}

function requestTools(body) {
  return (body.tools ?? []).map(tool => tool.function?.name ?? tool.name).sort();
}
function catalogTools(snapshot) {
  return snapshot.catalog.tools.map(({ name, active }) => ({ name, active })).sort((a, b) => a.name.localeCompare(b.name, 'en'));
}

async function capture({ allowed, ordinary, reviewer, maxTurns, held }) {
  await waitForComparisonSlot();
  const i = isolate('jsonl', 'packaged', {});
  let fixture, client, admin;
  try {
    const childProvider = ordinary ? 'm1' : 'openai';
    const childModel = ordinary ? 'fixture-ordinary' : 'gpt-5.5-sol-k40';
    const description = 'Inspect the synthetic bicycle';
    const answer = { text: 'The fixture is a violet bicycle.' };
    const read = { tool: 'read', args: { path: 'fixture.txt' } };
    const rootAnswer = { model: 'script', startDelay: 100, parts: [{ text: 'Child queued.' }] };
    const rootNotice = { model: 'script', startDelay: 100, parts: [{ text: 'Child result received.' }] };
    const requests = [];
    const scripts = [
      { model: 'script', parts: [{ tool: 'Agent', args: {
        prompt: 'Read about the fixture and report its color.', description,
        subagent_type: reviewer ? 'reviewer' : 'general',
        ...(reviewer ? {} : { model: `${childProvider}/${childModel}` }),
        ...(maxTurns ? { max_turns: maxTurns } : {}),
      } }] },
      rootAnswer,
      { model: childModel, startDelay: 100, ...(held ? { startAfter: 'park' } : {}),
        ...(maxTurns === 2 ? { finish: 'tool_calls' } : {}), parts: [held || maxTurns === 2 ? read : answer] },
      ...(maxTurns === 2 ? [{ model: childModel, parts: [answer] }] : []),
      ...(held ? [{ model: childModel, startAfter: 'inspect', parts: [answer] }, rootNotice] : [rootNotice, { model: childModel, parts: [answer] }]),
    ];
    fixture = await provider(i, scripts, requests, 'packaged', [], {
      ...(ordinary ? { extraModels: [{ id: childModel }] } : {
        extraProviders: { openai: { api: 'openai-completions', models: [{ id: childModel }] } },
      }),
      settings: { ...(reviewer ? { enabledModels: ['m1/script', `openai/${childModel}`] } : {}),
        retry: { enabled: false }, builtinExtensions: { powerline: false, memory: false,
        rtkOptimizer: false, sessionTitle: false } },
    });
    const first = await daemon(i);
    client = await peer(i);
    const { sessionId: root } = await client.send('sessions.create', { cwd: i.work });
    await client.send('attach', { expected: first.identity }, root);
    await client.send('prompt', { text: 'Start a synthetic child session.' }, root);
    await fixture.waitForRequests(3);
    const parentIdle = () => rows(i).find(row => row.id === root)?.run.state === 'idle';
    await until('parent to settle', parentIdle);
    const childRow = () => rows(i).find(row => row.execution?.request.description === description);
    let child = await until('child start', () => childRow()?.execution.startedAt && childRow());
    const { request } = child.execution;
    assert.deepEqual(request.model, { provider: childProvider, id: childModel });
    if (reviewer) {
      assert.equal(request.allowChildren, false);
      assert(request.excludedTools.includes('bash') && request.excludedTools.includes('apply_patch'));
    } else assert.equal(request.excludedTools, undefined);

    if (held) {
      admin = await peer(i);
      const holding = client.send('host.restart', { expected: first.identity, mode: 'hold', stepTimeoutMs: 10000 });
      holding.catch(() => {});
      await until('daemon to drain', async () => (await admin.send('host.status', {})).state === 'draining');
      fixture.release('park');
      assert.equal((await holding).held.runs, 1);
      assert(rows(i, 'held_runs').some(row => row.session === child.id));
      assert(!childRow().execution.completedAt);
      assert(first.child.kill('SIGKILL'));
      assert.equal((await first.child.done).signal, 'SIGKILL');
    } else {
      child = await until('child completion delivery', () => {
        const row = childRow();
        return row?.execution.outcome === 'completed' && !row.execution.completionPending && parentIdle() && row;
      });
      if (allowed) {
        await client.send('attach', { expected: first.identity }, child.id);
        await client.send('close', {}, child.id);
        child = childRow();
        assert.equal(child.state, 'closed');
      }
      await stop(first.child);
      if (allowed) setClosedProfile(i, child);
    }
    client.close();
    admin?.close();

    const second = await daemon(i, binary);
    client = await peer(i);
    if (held) await fixture.waitForRequests(4);
    const { snapshot } = await client.send('attach', { expected: second.identity }, child.id);
    if (held) fixture.release('inspect');
    else await client.send('prompt', { text: 'Report the color again after reopening.' }, child.id);
    await fixture.waitForRequests(scripts.length);
    await until('restored child to settle', () => {
      const row = rows(i).find(row => row.id === child.id);
      return row?.run.state === 'idle' && (!held || row.execution.outcome === 'completed');
    });
    const childRequests = requests.map(record => JSON.parse(record.body)).filter(body => body.model === childModel);
    assert.equal(childRequests.length, maxTurns === 2 ? 3 : 2);
    fixture.verify();
    return { label: request.label, allowChildren: request.allowChildren, excludedTools: request.excludedTools ?? [],
      initialRequest: requestTools(childRequests[0]),
      ...(maxTurns === 2 ? { finalExecutionRequest: requestTools(childRequests[1]) } : {}),
      catalog: catalogTools(snapshot), restoredRequest: requestTools(childRequests.at(-1)) };
  } finally {
    client?.close();
    admin?.close();
    fixture?.close();
    await cleanup(i);
  }
}

function describe(c) {
  return `${c.catalog.filter(tool => tool.active).length}/${c.catalog.length} active, ` +
      `${c.initialRequest.length} initial provider tools, ` +
      `${c.finalExecutionRequest ? `${c.finalExecutionRequest.length} final execution tools, ` : ''}` +
      `${c.restoredRequest.length} restored provider tools`;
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
      console.log(`${scenario.name}: recorded (${describe(actual)})`);
    } else {
      const expected = JSON.parse(readFileSync(path, 'utf8'));
      if (!isDeepStrictEqual(actual, expected)) {
        console.error(`${scenario.name}: expected ${describe(expected)}, got ${describe(actual)}`);
        const active = catalog => catalog.filter(tool => tool.active).map(tool => tool.name);
        for (const [label, got, want] of [
          ['active catalog', active(actual.catalog), active(expected.catalog)],
          ['restored request', actual.restoredRequest, expected.restoredRequest],
        ]) {
          console.error(`${label}: extra [${got.filter(name => !want.includes(name))}], missing [${want.filter(name => !got.includes(name))}]`);
        }
        throw new Error('The capture differs from the original recording.');
      }
      console.log(`${scenario.name}: matched (${describe(actual)})`);
    }
    matches++;
  } catch (error) {
    console.error(`${scenario.name}: ${error.stack}`);
    process.exitCode = 1;
  }
}
console.log(`${matches}/${cases.length} cases ${mode === 'record' ? 'recorded' : 'matched'}.`);

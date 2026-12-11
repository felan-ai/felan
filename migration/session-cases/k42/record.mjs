import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, realpathSync, utimesSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { protocolTarget } from '../../../apps/daemon/dist/daemon/target.js';
import { FELAN_VERSION } from '../../../apps/felan/dist/version.js';
import { cleanup, daemon, isolate, stop } from '../../tools/session-compare/isolation.mjs';
import { memoryDirectory, retainedMemoryManifest } from '../../tools/session-compare/memory-fixture.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected] = process.argv.slice(2);
assert((mode === 'record' || mode === 'inspect') && selected === 'ts' || ['compare', 'inspect'].includes(mode) && selected,
  'Use record ts, compare ts|<binary>, or inspect ts|<binary>.');
assert.equal(process.versions.node, '22.23.4');
setTimeout(() => process.exit(124), 215000).unref();
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const model = 'gpt-6-luna';
const evidenceCount = 5;
const cases = ['provider-reachable', 'provider-unreachable', 'host-startup'].filter(name =>
  !process.env.FELAN_COMPARE_ONLY || process.env.FELAN_COMPARE_ONLY.split(',').includes(name));
assert(cases.length, 'Unknown case.');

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
  await until('other comparisons to finish', () => {
    const ps = execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,comm=,args='], { encoding: 'utf8' });
    const runner = /^\s*(\d+)\s+\S*(?:node|bash)\s+.*migration\/(?:session-cases\/\S+\.mjs|tools\/(?:(?:session|cli|acp|tui)-compare\/run\.mjs|(?:verify|linux-check)\/run\.sh))(?:\s|$)/gm;
    return !Array.from(ps.matchAll(runner)).some(([, pid]) => Number(pid) !== process.pid) &&
      !existsSync('/tmp/felan-session-compare-m1');
  }, 90000);
}

function sessionDb(i, readOnly, run) {
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly });
  try { return run(db); } finally { db.close(); }
}
function rows(i) {
  return sessionDb(i, true, db => db.prepare('SELECT data FROM sessions ORDER BY ord').all().map(row => JSON.parse(row.data)));
}
function ageEvidence(i, ids) {
  const at = Date.parse('2022-01-03T03:04:09.000Z');
  const evidence = rows(i).filter(row => ids.includes(row.id));
  assert.equal(evidence.length, ids.length);
  sessionDb(i, false, db => {
    const update = db.prepare('UPDATE sessions SET data = ? WHERE id = ?');
    for (const row of evidence) {
      assert.equal(update.run(JSON.stringify({ ...row, updatedAt: at }), row.id).changes, 1);
      utimesSync(row.piPath, at / 1000, at / 1000);
    }
  });
}

async function peer(i, notifications = []) {
  const c = await connect(i.resolved.endpoint, AbortSignal.timeout(60000), frame => notifications.push(frame));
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

function captureRequests(requests, workspace) {
  return requests.map(({ method, path, body, connection, upgrade }) => {
    if (body === undefined) return { method, path, connection, upgrade };
    const request = JSON.parse(body);
    const input = request.input ?? request.messages;
    return { method, path, connection, model: request.model, reasoning: request.reasoning,
      input: input?.map(({ role, content }) => ({ role, content: typeof content === 'string'
        ? content.replaceAll(workspace, '$workspace') : content })),
      tools: request.tools?.map(tool => tool.function?.name ?? tool.name) };
  });
}

async function capture(name) {
  await waitForComparisonSlot();
  const i = isolate('jsonl', 'packaged', { git: { script: 'exit 1' } });
  let fixture, client, observer;
  try {
    const offline = name === 'provider-unreachable';
    const startup = name === 'host-startup';
    const cwd = join(i.work, 'bikes');
    mkdirSync(cwd);
    const requests = [];
    const setup = Array.from({ length: evidenceCount + 1 }, (_, index) => ({
      model: 'script', startDelay: 100, parts: [{ text: `Fixture answer ${index + 1}.` }],
    }));
    fixture = await provider(i, [...setup, ...(offline ? [] : [{ model, connection: 1, startAfter: 'answer',
      parts: [{ text: 'I reviewed the synthetic evidence.' }] }])], requests, 'packaged', [], {
      extraProviders: { 'openai-codex': { api: 'openai-codex-responses', models: [{ id: model, reasoning: true }] } },
      settings: { sessionCompaction: { method: 'classifier' }, codemode: { mode: 'on' },
        builtinExtensions: { backgroundBash: true, browser: true, codebaseMemory: true, markitdown: true,
          rtkOptimizer: true, claudeCode: true, prewalk: false, powerline: false, sessionTitle: false, memory: false } },
    });
    const first = await daemon(i);
    client = await peer(i);
    const ids = [];
    for (let index = 0; index < setup.length; index++) {
      const { sessionId } = await client.send('sessions.create', { cwd });
      ids.push(sessionId);
      const { attachmentId } = await client.send('attach', { expected: first.identity }, sessionId);
      await client.send('prompt', { text: `Remember the synthetic bicycle number ${index + 1}.` }, sessionId);
      await fixture.waitForRequests(index + 1);
      await until('the setup prompt to settle', () => rows(i).some(row => row.id === sessionId && row.run.state === 'idle'));
      await client.send('detach', { attachmentId }, sessionId);
    }
    await stop(first.child);
    client.close();
    assert.equal(requests.length, setup.length);
    ageEvidence(i, ids.slice(0, evidenceCount));
    const root = ids.at(-1), project = memoryDirectory(i.agent, cwd);
    assert(!existsSync(project));
    const settingsPath = join(i.agent, 'settings.json');
    const settings = JSON.parse(readFileSync(settingsPath, 'utf8'));
    delete settings.builtinExtensions.memory;
    writeFileSync(settingsPath, JSON.stringify(settings));
    if (offline) fixture.close();
    if (startup) {
      mkdirSync(project, { recursive: true, mode: 0o700 });
      writeFileSync(join(project, 'project.json'), JSON.stringify({ version: 1, canonicalRoot: cwd }));
    }

    const second = await daemon(i, binary);
    const notifications = [];
    client = await peer(i, notifications);
    let attachmentId;
    if (!startup) {
      assert(!existsSync(project), 'No memory project should exist before attach.');
      ({ attachmentId } = await client.send('attach', { expected: second.identity }, root));
    }
    if (!offline) {
      await until('the provider request', () => requests.slice(setup.length).some(({ body }) => body));
      if (!startup) await until('the processing notification', () => notifications.some(frame =>
        frame.change?.presentation?.fallback?.startsWith('Memory: processing')));
      fixture.release('answer');
    }
    const manifest = await until('an automatic memory run to finish', () => {
      if (!existsSync(join(project, 'runs'))) return;
      const text = retainedMemoryManifest(project);
      if (!text) return;
      const current = JSON.parse(text);
      if (['completed', 'failed', 'blocked', 'cancelled'].includes(current.status)) return current;
    });
    if (offline) await until('the backoff notification', () => notifications.some(frame =>
      frame.change?.presentation?.fallback?.startsWith('Memory: backoff')));
    else if (!startup) await until('the status removal', () => notifications.some(frame => frame.change?.type === 'presentation.removed'));
    const runNotifications = notifications.slice();
    observer = await peer(i);
    const { snapshot, attachmentId: observerId } = await observer.send('attach', { expected: second.identity }, root);
    const listing = await client.send('sessions.list', { root });
    const executions = await observer.send('executions.list', { includeDescendants: true }, root);
    await observer.send('detach', { attachmentId: observerId }, root);
    observer.close();
    if (attachmentId) await client.send('detach', { attachmentId }, root);
    client.close();
    await stop(second.child);
    const runJournal = readFileSync(join(i.agent, 'sessions/memory', manifest.sessionFile), 'utf8');
    const allRows = rows(i);
    const child = allRows.find(row => row.id === manifest.sessionId);
    const names = new Map(ids.map((id, index) => [id, id === root ? '$root' : `$evidence${index + 1}`]));
    names.set(manifest.sessionId, '$run');
    const idName = id => names.get(id) ?? id;
    const entries = runJournal.trimEnd().split('\n').map(line => {
      const entry = JSON.parse(line);
      return { type: entry.type, customType: entry.customType, phase: entry.data?.phase,
        status: entry.data?.status, role: entry.message?.role, stopReason: entry.message?.stopReason,
        textBytes: entry.message?.role === 'user' ? Buffer.byteLength(entry.message.content.map(part => part.text).join('')) : undefined };
    });
    const summarizeRow = row => ({ id: idName(row.id), root: idName(row.root), parent: idName(row.parent),
      cwd: row.cwd.replace(cwd, '$cwd'), title: row.title, state: row.state, residency: row.residency, run: row.run.state,
      model: row.model, thinking: row.thinking, profile: row.profile, hasExecution: row.execution !== undefined });
    if (mode !== 'inspect') fixture.verify();
    const sessionRef = ({ session, parent, root, title, state, run }) => ({ session: idName(session),
      parent: idName(parent), root: idName(root), title, state, run: run.state });
    return {
      views: { list: listing.entries.map(sessionRef), children: snapshot.children.map(sessionRef),
        executions: executions.items.map(item => ({ session: idName(item.session?.id), state: item.state })) }, rows: [...allRows.filter(row => ids.includes(row.id)).map(summarizeRow), ...(child ? [summarizeRow(child)] : [])],
      retainedRun: { status: manifest.status, phase: manifest.phase, model: manifest.model, error: manifest.error?.replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:$port'),
        checkpoints: manifest.checkpoints.map(checkpoint => idName(checkpoint.sessionId)) },
      entries, requests: captureRequests(requests.slice(setup.length), join(project, 'runs', manifest.sessionId, 'workspace')),
      notifications: runNotifications.map(frame => ({ session: idName(frame.session), change: frame.change?.type,
        presentation: frame.change?.presentation?.key, text: frame.change?.presentation?.fallback,
        child: idName(frame.change?.session ?? frame.change?.entry?.session) })) };
  } finally {
    client?.close();
    observer?.close();
    fixture?.close();
    await cleanup(i);
  }
}

let matches = 0;
for (const name of cases) {
  try {
    const path = new URL(`${name}.json`, import.meta.url);
    const actual = await capture(name);
    const serialized = `${JSON.stringify(actual, null, 2)}\n`;
    if (mode === 'inspect') console.log(serialized);
    else if (mode === 'record') {
      assert.deepEqual(await capture(name), actual, 'The original did not reproduce its first result.');
      writeFileSync(path, serialized, { flag: 'wx' });
      console.log(`${name}: recorded twice.`);
    } else {
      assert.deepEqual(JSON.parse(serialized), JSON.parse(readFileSync(path, 'utf8')), name);
      console.log(`${name}: matched.`);
    }
    matches++;
  } catch (error) {
    console.error(`${name}: ${error.stack}`);
    process.exitCode = 1;
  }
}
console.log(`${matches}/${cases.length} cases ${mode === 'record' ? 'recorded' : mode === 'compare' ? 'matched' : 'inspected'}.`);

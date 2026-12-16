import assert from 'node:assert/strict';
import { existsSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { cleanup, daemon, isolate } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected] = process.argv.slice(2);
assert.equal(process.versions.node, '22.23.4');
assert(mode === 'record' && selected === 'ts' || mode === 'compare' && selected,
  'Use record ts or compare ts|<binary>.');
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const finished = 'printf finished';
const missing = 'printf lost-terminal-status';
const running = 'for ((i=0; i<600; i++)); do [ ! -f release-job ] || break; sleep 0.1; done';
const jobs = new Map([[finished, 'finished'], [missing, 'missing'], [running, 'running']]);
const accepted = (frame, operation) => {
  assert.equal(frame.outcome, 'accepted', `${operation}: ${JSON.stringify(frame.error)}`);
  return frame.result;
};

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

function db(i, readOnly = true) {
  return new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly });
}
function resources(store) {
  return store.prepare('SELECT data FROM resources').all().map(row => JSON.parse(row.data));
}
function metadata(i, id) {
  const store = db(i);
  try { return JSON.parse(store.prepare('SELECT data FROM sessions WHERE id = ?').get(id).data); }
  finally { store.close(); }
}

function seedMissingJob(i, root, idleRun) {
  const store = db(i, false);
  try {
    const session = metadata(i, root);
    session.run = idleRun;
    assert.equal(store.prepare('UPDATE sessions SET data = ? WHERE id = ?').run(JSON.stringify(session), root).changes, 1);
    for (const row of resources(store)) {
      const info = JSON.parse(readFileSync(row.reference, 'utf8'));
      // Restore only the job state, without scheduling a new model turn to deliver notices.
      delete row.notice;
      delete info.notice;
      delete info.noticeSession;
      if (row.command === missing) {
        row.state = 'missing';
        delete row.exitCode;
        info.status = 'unknown';
        delete info.exitCode;
        rmSync(info.completionPath);

      }
      writeFileSync(row.reference, JSON.stringify(info));
      assert.equal(store.prepare('UPDATE resources SET data = ? WHERE id = ?').run(JSON.stringify(row), row.id).changes, 1);
    }
  } finally { store.close(); }
}

async function capture() {
  const i = isolate('jsonl', 'm1', {});
  let model, c;
  try {
    const scripts = [
      { parts: [...jobs.keys()].map((command, n) => ({ tool: 'bash', id: `call_job_${n}`,
        args: { command, background: true, tty: false } })), finish: 'tool_calls' },
      { startAfter: 'hold-until-crash', parts: [{ text: 'Fixture reply.' }] },
    ];
    model = await provider(i, scripts, [], 'm1', [], {
      settings: { retry: { enabled: false }, builtinExtensions: { powerline: false, sessionTitle: false } },
    });
    const first = await daemon(i);
    c = await peer(i, first);
    const get = async (op, params, session) => accepted(await c.request(op, params, session), op);
    const { sessionId: root } = await get('sessions.create', { cwd: i.work });
    await get('attach', { expected: first.identity }, root);
    const idleRun = metadata(i, root).run;
    await get('prompt', { text: 'Start these three fixture jobs.' }, root);
    await model.waitForRequests(2);
    await until('two terminal jobs and one running job', async () => {
      const { entries } = await get('processes.list', { root }, root);
      return entries.find(row => row.command === finished)?.state === 'exited' &&
        entries.find(row => row.command === missing)?.state === 'exited' &&
        entries.find(row => row.command === running)?.state === 'running';
    });
    c.close(); c = undefined;
    assert(first.child.kill('SIGKILL'));
    assert.equal((await first.child.done).signal, 'SIGKILL');
    seedMissingJob(i, root, idleRun);
    const before = metadata(i, root).revision;
    const second = await daemon(i, binary);
    const frames = [];
    c = await peer(i, second, frame => frames.push(frame));
    const { snapshot, attachmentId } = await get('attach', { expected: second.identity }, root);
    const { entries } = await get('processes.list', { root }, root);
    const lost = entries.find(row => row.command === missing);
    assert.equal(lost.state, 'missing');
    const { outcome, error } = await c.request('processes.stop', { root, resourceId: lost.id, signal: 'SIGTERM' }, root);
    assert.equal(outcome, 'rejected');
    assert.equal(error.code, 'unavailable');
    await get('session.rename', { name: 'Restored fixture jobs' }, root);
    const tree = await get('session.tree', { limit: 1 }, root);
    await get('detach', { attachmentId }, root);
    model.verify();
    return {
      attachRevision: snapshot.revision - before,
      treeRevision: tree.revision - before,
      processes: entries.map(({ command, state, controllable, outputOffset, exitCode }) =>
        ({ job: jobs.get(command), state, controllable, outputOffset, exitCode }))
        .sort((a, b) => a.job.localeCompare(b.job)),
      stop: { outcome, error },
      notifications: frames.map(({ rev, change }) => ({ revision: rev - before, type: change.type,
        job: change.process && jobs.get(change.process.command), state: change.process?.state })),
    };
  } finally {
    writeFileSync(join(i.work, 'release-job'), '');
    c?.close();
    model?.close();
    await cleanup(i);
  }
}

const name = 'restored-job-revisions';
const file = new URL(`${name}.json`, import.meta.url);
const actual = JSON.stringify(await capture(), null, 2) + '\n';
if (mode === 'record' && !existsSync(file)) {
  assert.equal(JSON.stringify(await capture(), null, 2) + '\n', actual, `${name} did not reproduce on TypeScript`);
  writeFileSync(file, actual, { flag: 'wx' });
  console.log(`${name} recorded and reproduced on TypeScript`);
} else {
  assert.deepEqual(JSON.parse(actual), JSON.parse(readFileSync(file, 'utf8')), name);
  console.log(`${name} matched`);
}

import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { FELAN_VERSION } from '../../../../original/apps/felan/dist/version.js';
import { protocolTarget } from '../../../../original/apps/daemon/dist/daemon/target.js';
import { getBackgroundBashJobsDir } from '../../../../original/packages/ext-background-bash/dist/job-store.js';
import { cleanup, daemon, isolate, stop } from '../../../tools/session-compare/isolation.mjs';
import { provider } from '../../../tools/session-compare/provider.mjs';
import { connect } from '../../../tools/store-copy/client.mjs';

const [mode, selected] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || mode === 'compare' && selected,
  'Use record ts or compare ts|<binary>.');
assert.equal(process.versions.node, '22.23.4');
assert.equal(process.env.FELAN_COMPARE_SLOT, '8', 'This recorder owns comparison slot 8.');
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const pinned = readFileSync(new URL('../../../ORIGINAL', import.meta.url), 'utf8').trim();
assert.equal(pinned, '4706dedd2f5086db0018c1ef280a00ad8569d722');
const id = 'bash-20260101000000-abcdef';
const pid = 2_147_483_647;
const startedAt = Date.UTC(2026, 0, 1);

function assertGone() {
  assert.throws(() => process.kill(pid, 0), { code: 'ESRCH' }, 'Fixture PID must not exist.');
}

function store(i, operation) {
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'));
  try { return operation(db); } finally { db.close(); }
}

async function peer(i, d) {
  const c = await connect(i.resolved.endpoint, AbortSignal.timeout(60000));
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

function seed(i, root) {
  assertGone();
  const jobDir = join(getBackgroundBashJobsDir(join(i.agent, 'storage/sessions', root), i.work), id);
  mkdirSync(jobDir, { recursive: true, mode: 0o700 });
  const job = {
    id, command: 'printf detached-fixture', cwd: i.work, jobDir,
    logPath: join(jobDir, 'output.log'), infoPath: join(jobDir, 'info.json'),
    completionPath: join(jobDir, 'completion.json'), commandPath: join(jobDir, 'command.sh'),
    runnerPath: join(jobDir, 'runner.sh'), shell: '/bin/sh', shellArgs: [],
    startedAt, updatedAt: startedAt, status: 'running', executionMode: 'detached',
    creatorPid: pid, pid, processGroupId: pid, processToken: '0123456789abcdef0123456789abcdef',
  };
  writeFileSync(job.infoPath, JSON.stringify(job), { flag: 'wx', mode: 0o600 });
  writeFileSync(job.logPath, 'detached fixture output\n', { flag: 'wx', mode: 0o600 });
  const row = { id, session: root, root, kind: 'detached', state: 'running', reference: job.infoPath,
    pid, startIdentity: job.processToken, updatedAt: startedAt, command: job.command, startedAt };
  store(i, db => {
    assert.equal(db.prepare('SELECT count(*) AS n FROM resources').get().n, 0);
    db.prepare('INSERT INTO resources (id, ord, data) VALUES (?, ?, ?)').run(id, 0, JSON.stringify(row));
  });
  return job.infoPath;
}

async function capture() {
  const i = isolate('jsonl', 'm1', {});
  let fixture, client, d;
  try {
    fixture = await provider(i, [], [], 'm1', [], {
      settings: { retry: { enabled: false }, builtinExtensions: { powerline: false, sessionTitle: false } },
    });
    d = await daemon(i);
    client = await peer(i, d);
    const { sessionId: root } = await client.get('sessions.create', { cwd: i.work });
    const { attachmentId } = await client.get('attach', { expected: d.identity }, root);
    await client.get('detach', { attachmentId }, root);
    client.close(); client = undefined;
    await stop(d.child); d = undefined;
    const path = seed(i, root);
    const states = () => ({
      resource: store(i, db => JSON.parse(db.prepare('SELECT data FROM resources WHERE id = ?').get(id).data).state),
      job: JSON.parse(readFileSync(path, 'utf8')).status,
    });
    const before = states();
    d = await daemon(i, binary);
    client = await peer(i, d);
    const attached = await client.get('attach', { expected: d.identity }, root);
    const listed = await client.get('processes.list', { root }, root);
    assert.equal(listed.entries.length, 1);
    assert.equal(listed.entries[0].id, id);
    const { session, root: listedRoot, ...process } = listed.entries[0];
    assert.equal(session, root);
    assert.equal(listedRoot, root);
    const read = await client.get('processes.read', { root, resourceId: id, offset: 0, limit: 4096 }, root);
    const again = await client.get('processes.list', { root }, root);
    assert.deepEqual(again.entries, listed.entries);
    const after = states();
    const { error } = JSON.parse(readFileSync(path, 'utf8'));
    await client.get('detach', { attachmentId: attached.attachmentId }, root);
    fixture.verify();
    assertGone();
    return { before, process, read, after, error };
  } finally {
    client?.close();
    fixture?.close();
    try { await stop(d?.child); } finally { await cleanup(i); }
  }
}

const file = new URL('./missing-detached.json', import.meta.url);
const actual = await capture();
if (mode === 'record') {
  assert.deepEqual(await capture(), actual, 'The original did not reproduce its first result.');
  assert(!existsSync(file), 'Recording already exists. Use compare instead.');
  writeFileSync(file, `${JSON.stringify(actual, null, 2)}\n`, { flag: 'wx' });
  console.log('1/1 cases recorded twice on TypeScript.');
} else {
  assert.deepEqual(actual, JSON.parse(readFileSync(file, 'utf8')));
  console.log('1/1 cases matched.');
}

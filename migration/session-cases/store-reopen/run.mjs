import { fixtureEnvironment, offlineEnvironment } from '../../tools/offline-environment.mjs';
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const [mode, flag, binary] = process.argv.slice(2);
assert.equal(process.versions.node.split('.')[0], '22');
assert(['record', 'compare'].includes(mode));
assert(mode === 'compare' ? (flag === '--daemon-cmd' && binary) || (flag === '--daemon' && binary === 'ts') : flag === undefined);
const command = flag === '--daemon-cmd' ? realpathSync(binary) : undefined;
const preload = new URL('./isolate.mjs', import.meta.url).href;
const root = process.env.K38_FIXTURE_ROOT;
if (!root) {
  const scratch = mkdtempSync(join(realpathSync('/tmp'), 'f-k38-'));
  try {
    for (const dir of ['home', 'tmp', 'conf', 'cache', 'data', 'run']) mkdirSync(join(scratch, dir), { mode: 0o700 });
    const env = {
      ...offlineEnvironment(scratch), SHELL: '/bin/bash', LANG: 'en_US.UTF-8', TZ: 'UTC', CI: '1',
      HOME: join(scratch, 'home'), TMPDIR: join(scratch, 'tmp'), K38_FIXTURE_ROOT: scratch,
      XDG_CONFIG_HOME: join(scratch, 'conf'), XDG_CACHE_HOME: join(scratch, 'cache'),
      XDG_DATA_HOME: join(scratch, 'data'), XDG_RUNTIME_DIR: join(scratch, 'run'),
      PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_SKIP_VERSION_CHECK: '1', FELAN_DAEMON_FIXTURE_HOST_IO: '1',
    };
    const result = spawnSync(process.execPath, [fileURLToPath(import.meta.url), mode,
      ...(flag ? [flag, command ?? binary] : [])], { env, stdio: 'inherit' });
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 1;
  } finally { rmSync(scratch, { recursive: true }); }
} else {
  await import(preload);
  await run();
}

async function run() {
  const moduleUrl = path => new URL(`../../../original/${path}`, import.meta.url);
  const { acquireDaemonOwnership } = await import(moduleUrl('apps/daemon/dist/daemon/ownership.js'));
  const { DaemonControlStore } = await import(moduleUrl('apps/daemon/dist/daemon/control-store.js'));
  const { resolveDaemonTarget, protocolTarget, assertTargetIdentity } = await import(moduleUrl('apps/daemon/dist/daemon/target.js'));
  const { connectLocalIpc, readControlFrame, probeDaemon } = await import(moduleUrl('apps/daemon/dist/daemon/ipc.js'));
  const { FELAN_VERSION } = await import(moduleUrl('apps/felan/dist/version.js'));
  const { resolveClientHostComposition } = await import(moduleUrl('apps/felan/dist/daemon-entrypoint.js'));
  const { provider } = await import('../../tools/session-compare/provider.mjs');
  const transcript = readFileSync(new URL('../fixtures/insights-blue.jsonl', import.meta.url), 'utf8');
  const id = JSON.parse(transcript.split('\n')[0]).id;
  const fixtureHost = new URL('../host.m1.json', import.meta.url);
  const daemonHost = fileURLToPath(moduleUrl('apps/felan/dist/daemon-host.js'));
  const clean = value => JSON.parse(JSON.stringify(value).replaceAll(root, '$fixture'));

  function fixture(name, production, extraRoot) {
    const directory = join(root, name);
    const agent = join(directory, 'agent');
    const cwd = join(directory, 'project');
    const sessionDir = extraRoot ? join(directory, 'external', 'sessions') : join(agent, 'sessions');
    const file = join(sessionDir, `${id}.jsonl`);
    const roots = join(agent, 'daemon-store-roots.json');
    const db = join(agent, 'daemon-control/control.sqlite');
    const host = join(agent, 'host.json');
    for (const path of [sessionDir, cwd, agent]) mkdirSync(path, { recursive: true, mode: 0o700 });
    const target = production ? { kind: 'production', agentDir: agent, storeRoots: [] }
      : { kind: 'isolated', directory, namespaceId: name, storeRoots: [] };
    const env = { ...fixtureEnvironment(process.env, 'K38_FIXTURE_ROOT'), FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent };
    return { target, env, agent, cwd, sessionDir, file, roots, db, host, resolved: resolveDaemonTarget(target) };
  }

  async function withStore(i, action) {
    const owner = await acquireDaemonOwnership(i.target);
    try {
      const store = new DaemonControlStore(owner, { now: () => 1680000000000 });
      try { await action(owner, store); } finally { store.close(); }
    } finally { await owner.release(); }
  }

  async function seed(i) {
    await withStore(i, async (owner, store) => {
      await owner.ownRoot(i.sessionDir);
      store.createSession({ id, root: id, cwd: i.cwd, piPath: i.file, title: '', state: 'open', residency: 'evicted',
        run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, branch: 'ab12bc36',
        observedTip: 'ab12bc36', model: { provider: 'm1', id: 'script' }, thinking: 'off' });
    });
  }

  function sql(i, action, readOnly = false) {
    const db = new DatabaseSync(i.db, { readOnly });
    try { return action(db); } finally { db.close(); }
  }

  function state(i) {
    return clean({ roots: existsSync(i.roots) ? JSON.parse(readFileSync(i.roots, 'utf8')) : null,
      directoryExists: existsSync(i.sessionDir),
      sessions: sql(i, db => db.prepare('SELECT * FROM sessions ORDER BY ord').all()
        .map(row => ({ ...row, data: JSON.parse(row.data) })), true) });
  }

  async function start(i, action) {
    assert.equal(i.target.kind, 'isolated');
    const composition = command && await resolveClientHostComposition(i.target, i.host);
    const child = spawn(command ?? process.execPath, [
      ...(command ? [] : ['--import', preload, daemonHost]), JSON.stringify(i.target), '--host-config', i.host,
      ...(composition ? ['--provider-digest', composition.providerDigest, '--config-digest', composition.configDigest] : []),
    ], { cwd: i.cwd, env: i.env, stdio: ['ignore', 'ignore', 'inherit', 'pipe'] });
    const done = once(child, 'exit');
    const channel = child.stdio[3];
    channel.on('error', () => {});
    try {
      const ready = await Promise.race([readControlFrame(channel, 15_000), done.then(status => {
        throw new Error(`Daemon exited before readiness: ${JSON.stringify(status)}`);
      })]);
      assert.equal(ready.re, 'launch');
      assert.equal(ready.outcome, 'accepted', JSON.stringify(ready));
      assert.equal(ready.state, 'ready');
      assertTargetIdentity(i.resolved, ready.identity, ready.identity);
      await probeDaemon(i.resolved, ready.identity);
      await new Promise((resolve, reject) => channel.write(Buffer.from([1]), error => error ? reject(error) : resolve()));
      channel.end();
      return await action(ready.identity);
    } finally {
      channel.destroy();
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGTERM');
      let status = await Promise.race([done, sleep(10_000, undefined, { ref: false })]);
      if (!status) { child.kill('SIGKILL'); status = await done; }
      assert.deepEqual(status, [0, null], 'Fixture daemon did not stop gracefully.');
    }
  }

  async function client(i, action) {
    const socket = await connectLocalIpc(i.resolved);
    const lines = createInterface({ input: socket });
    try {
      async function send(op, params, session) {
        const bytes = randomBytes(16);
        bytes.writeUIntBE(Date.now(), 0, 6);
        bytes[6] = 0x70 | (bytes[6] & 15);
        bytes[8] = 0x80 | (bytes[8] & 63);
        const request = bytes.toString('hex').replace(/^(........)(....)(....)(....)(............)$/, '$1-$2-$3-$4-$5');
        const reply = new Promise((resolve, reject) => {
          function onLine(line) {
            try {
              const frame = JSON.parse(line);
              if (frame.re === request) { lines.off('line', onLine); resolve(frame); }
            } catch (error) { reject(error); }
          }
          lines.on('line', onLine);
        });
        socket.write(JSON.stringify({ v: 1, id: request, op, params, ...(session ? { session } : {}) }) + '\n');
        return Promise.race([reply, sleep(15_000, undefined, { ref: false }).then(() => { throw new Error(`No reply to ${op}`); })]);
      }
      const hello = await send('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
        interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
      assert.equal(hello.outcome, 'accepted', JSON.stringify(hello));
      return await action(send);
    } finally { lines.close(); socket.destroy(); }
  }

  function attachFrame(frame) {
    return frame.outcome === 'accepted' ? { outcome: frame.outcome, revision: frame.result.snapshot.revision }
      : clean({ outcome: frame.outcome, error: frame.error });
  }

  async function missing(name, production, named) {
    const i = fixture(name, production, true);
    await seed(i);
    rmSync(i.sessionDir, { recursive: true });
    if (!named) writeFileSync(i.roots, '[]');
    const before = state(i);
    if (production) {
      await withStore(i, async (_, store) => { await store.ownPersistedRoots(); store.recover(); });
      return { before, afterStop: state(i) };
    }
    const scripted = await provider(i, [], [], 'm1', [], { hostConfig: fixtureHost });
    try {
      await start(i, async () => {});
      const afterStop = state(i);
      const attach = await start(i, expected => client(i, async send => attachFrame(await send('attach', { expected }, id))));
      scripted.verify();
      return { before, afterStop, attach, afterAttach: state(i) };
    } finally { scripted.close(); }
  }

  async function reopen(name, fail, hasPreview = true) {
    const i = fixture(name, false, false);
    await seed(i);
    sql(i, db => db.exec(`CREATE TABLE reopen_audit (state TEXT, residency TEXT);
      CREATE TRIGGER reopen_update AFTER UPDATE OF data ON sessions
      WHEN json_extract(OLD.data, '$.state') != json_extract(NEW.data, '$.state')
        OR json_extract(OLD.data, '$.residency') != json_extract(NEW.data, '$.residency')
      BEGIN INSERT INTO reopen_audit VALUES (json_extract(NEW.data, '$.state'),
        json_extract(NEW.data, '$.residency')); END;`));
    const rows = transcript.trimEnd().split('\n').map(line => JSON.parse(line));
    const contents = hasPreview ? transcript : [rows[0], { ...rows.at(-1), parentId: null }]
      .map(row => JSON.stringify(row) + '\n').join('');
    writeFileSync(i.file, contents.replace('$cwd', i.cwd), { mode: 0o600 });
    const scripted = await provider(i, [], [], 'm1', [], { hostConfig: fixtureHost });
    try {
      return await start(i, expected => client(i, list => client(i, async send => {
        async function listing() {
          const frame = await list('sessions.list', { root: id });
          assert.equal(frame.outcome, 'accepted', JSON.stringify(frame));
          const { re, ...reply } = frame;
          return clean(reply);
        }
        const attached = await send('attach', { expected }, id);
        assert.equal(attached.outcome, 'accepted', JSON.stringify(attached));
        const close = await send('close', {}, id);
        assert.equal(close.outcome, 'accepted', JSON.stringify(close));
        const before = await listing();
        sql(i, db => db.exec('DELETE FROM reopen_audit'));
        if (fail) chmodSync(i.file, 0o000);
        const attach = await client(i, async other => attachFrame(await other('attach', { expected }, id)));
        const after = await listing();
        const commits = sql(i, db => db.prepare('SELECT * FROM reopen_audit ORDER BY rowid').all().map(row => ({ ...row })), true);
        scripted.verify();
        return { before, attach, after, commits };
      })));
    } finally { scripted.close(); }
  }

  const cases = [
    ['isolated-known', name => missing(name, false, true)],
    ['isolated-unknown', name => missing(name, false, false)],
    ['production-known', name => missing(name, true, true)],
    ['production-unknown', name => missing(name, true, false)],
    ['reopen', name => reopen(name, false)],
    ['reopen-failed', name => reopen(name, true)],
    ['reopen-failed-no-preview', name => reopen(name, true, false)],
  ];
  const recording = new URL('./reference.json', import.meta.url);
  const values = mode === 'record' ? {} : JSON.parse(readFileSync(recording, 'utf8'));
  for (const [name, capture] of cases) {
    if (command && name.startsWith('production-')) continue;
    try {
      const actual = await capture(name);
      if (mode === 'record') values[name] = actual;
      else assert.deepEqual(actual, values[name], name);
      console.log(`${name} ${mode === 'record' ? 'recorded' : 'matched'}`);
    } catch (error) {
      console.error(`${name}: ${error.message}`);
      process.exitCode = 1;
    }
  }
  if (mode === 'record' && !process.exitCode) writeFileSync(recording, JSON.stringify(values, null, 2) + '\n', { flag: 'wx' });
}

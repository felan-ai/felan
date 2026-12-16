import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { existsSync, lstatSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { connect } from 'node:net';
import { basename, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as delay } from 'node:timers/promises';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { JsonLineDecoder } from '../../../original/packages/session-protocol/dist/index.js';
import { bounded } from '../perf-compare/isolation.mjs';
import { fixture, hostConfig, roots, safe, stage, tmp, walMode } from '../tui-compare/fixture.mjs';

function replace(file, before, after) {
  const source = readFileSync(file, 'utf8');
  assert.equal(source.split(before).length, 2, `Unrecognized staged code: ${basename(file)}`);
  writeFileSync(file, source.replace(before, after));
}

export function stageClients(rustClient) {
  const build = stage(rustClient);
  try {
    replace(join(build.directory, 'apps/daemon/dist/daemon/target.js'), `const allowed = ${JSON.stringify(roots)};`,
      `const allowed = /^\\/private\\/tmp\\/fcp-[a-zA-Z0-9]{6}$/.test(process.env.FELAN_B3_ROOT) ? [process.env.FELAN_B3_ROOT] : [];`);
    replace(join(build.directory, 'rust-daemon/host.mjs'),
      "assert(tuiFixtureNames().some(name => root === join(realpathSync('/tmp'), name)));",
      "assert(root === process.env.FELAN_B3_ROOT && /^fcp-[a-zA-Z0-9]{6}$/.test(root.split('/').at(-1)) && realpathSync(root) === root);");
    return build;
  } catch (error) {
    build.remove();
    throw error;
  }
}

export async function makeFixture(build, client, daemon, binary, scenario, host = hostConfig()) {
  const root = mkdtempSync(join(tmp, 'fcp-')), pin = lstatSync(root);
  const saved = { directory: root, check() {
    const st = lstatSync(root);
    assert(st.isDirectory() && st.uid === process.getuid() && !(st.mode & 0o077) && st.dev === pin.dev && st.ino === pin.ino);
    assert.equal(realpathSync(root), root);
  } };
  let side;
  try {
    side = await fixture(saved, daemon, build, scenario, binary, host, client);
    side.env.FELAN_B3_ROOT = root;
    side.env.FELAN_TUI_RUST_DAEMON = daemon === 'rust' ? binary : '';
    side.target = { kind: 'isolated', directory: side.rt,
      namespaceId: 'cli-' + createHash('sha256').update(side.rt).digest('hex').slice(0, 32), storeRoots: [side.rt] };
    side.endpoint = join(side.rt, 'runtime/ipc.sock');
    assert(/^\d+$/.test(side.port) && Number(side.port) > 0);
    side.profile = join(root, 'sandbox.sb');
    writeFileSync(side.profile, `${readFileSync(build.profile, 'utf8')}
(deny file-read-data (regex #"(^|/)\\.env($|\\.)"))
(deny network-outbound)
(allow network-outbound (remote tcp "localhost:${side.port}"))
(allow network-outbound (remote unix-socket (path ${JSON.stringify(side.endpoint)})))
`);
    side.command = (argv) => {
      saved.check();
      for (const arg of argv) safe(arg);
      assert.equal(side.env.HOME, join(root, 'home'));
      assert.equal(side.env.FELAN_AGENT_DIR, join(root, 'rt/agent'));
      return ['/usr/bin/sandbox-exec', '-f', side.profile, ...argv];
    };
    side.daemonExecutable = daemon === 'rust' ? binary : build.node;
    side.build = build.directory;
    return side;
  } catch (error) {
    side?.model.close();
    saved.check(); rmSync(root, { recursive: true });
    throw error;
  }
}

function id() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = 0x70 | (bytes[6] & 15);
  bytes[8] = 0x80 | (bytes[8] & 63);
  return bytes.toString('hex').replace(/^(........)(....)(....)(....)/, '$1-$2-$3-$4-');
}

export async function control(side) {
  side.check();
  const socket = connect(side.endpoint), decoder = new JsonLineDecoder(), pending = new Map();
  let failure;
  const fail = (error) => {
    failure = error;
    for (const item of pending.values()) item.reject(error);
    socket.destroy();
  };
  socket.on('error', fail).on('close', () => fail(Error('Socket closed'))).on('data', data => {
    try { for (const frame of decoder.push(data)) pending.get(frame.re)?.resolve(frame); }
    catch (error) { fail(error); }
  });
  const request = async (op, params) => {
    if (failure) throw failure;
    const frame = { v: 1, id: id(), op, params };
    try {
      const answer = new Promise((resolve, reject) => pending.set(frame.id, { resolve, reject }));
      socket.write(JSON.stringify(frame) + '\n');
      const reply = await bounded(answer, 4000, op);
      assert.equal(reply.outcome, 'accepted', `${op}: ${JSON.stringify(reply.error ?? reply)}`);
      return reply.result;
    } finally { pending.delete(frame.id); }
  };
  try {
    const { identity } = await request('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: { kind: 'isolated', runtimeDir: join(side.rt, 'runtime'), fixtureRoot: side.rt } });
    assert.equal(identity.agentDir, side.agent);
    assert.equal(identity.namespaceId, side.target.namespaceId);
    assert.deepEqual(identity.rootSet, [side.rt]);
    return { status: () => request('host.status', {}), close: () => socket.destroy() };
  } catch (error) { socket.destroy(); throw error; }
}

export function session(side) {
  const file = join(side.agent, 'daemon-control/control.sqlite');
  if (!existsSync(file) || !walMode(file)) return;
  let db;
  try {
    db = new DatabaseSync(file, { readOnly: true });
    if (db.prepare("SELECT 1 FROM sqlite_schema WHERE name='sessions'").get()) {
      return db.prepare('SELECT id FROM sessions LIMIT 1').get()?.id;
    }
  } catch (error) {
    if (![5, 6].includes(error.errcode & 255)) throw error;
  } finally { db?.close(); }
}

export function transcriptPath(side) {
  const db = new DatabaseSync(join(side.agent, 'daemon-control/control.sqlite'), { readOnly: true });
  try {
    const row = db.prepare('SELECT data FROM sessions WHERE id = ?').get(side.sessionId);
    const file = realpathSync(JSON.parse(row.data).piPath);
    assert(file.startsWith(`${side.rt}/`) && file.endsWith('.jsonl'), 'Transcript is outside the private store');
    return file;
  } finally { db.close(); }
}

export async function waitFor(fn, signal, label, timeout = 12000) {
  const end = performance.now() + timeout;
  do {
    signal.throwIfAborted();
    const value = await fn();
    if (value) return value;
    await delay(25, undefined, { signal });
  } while (performance.now() < end);
  throw Error(`${label} timed out`);
}

export async function prestart(side, build, daemon, signal, timeout = 12000) {
  const entry = join(build.directory, daemon === 'rust' ? 'rust-daemon/host.mjs' : 'apps/felan/dist/daemon-host.js');
  const [file, ...args] = side.command([build.node, entry, JSON.stringify(side.target), '--foreground']);
  const child = spawn(file, args, { cwd: side.workspace, env: side.env, stdio: ['ignore', 'ignore', 'pipe', 'pipe'] });
  side.warm = child;
  side.warmDone = new Promise(resolve => child.once('close', resolve));
  child.on('error', error => { side.warmError = error.message; });
  side.warmLog = '';
  child.stderr.setEncoding('utf8').on('data', data => { side.warmLog = (side.warmLog + data).slice(-4096); });
  child.stdio[3].on('data', () => {}).on('error', () => {});
  await waitFor(async () => {
    if (child.exitCode !== null || side.warmError) throw Error(`Warm daemon exited: ${side.warmError ?? child.exitCode} ${side.warmLog.trim()}`);
    if (!existsSync(side.endpoint)) return;
    let conn;
    try { conn = await control(side); } catch (error) { if (error.code === 'ECONNREFUSED') return; throw error; }
    try { return (await conn.status()).state === 'ready'; } finally { conn.close(); }
  }, signal, 'Warm daemon readiness', timeout);
}

function processes(side) {
  const target = JSON.stringify(side.target), line = /^\s*(\d+)\s+(\S.*)$/;
  return execFileSync('/bin/ps', ['-axww', '-o', 'pid=,command='], { encoding: 'utf8' }).split('\n')
    .map(row => row.match(line)).filter(row => row && row[2].includes(target) &&
      (row[2].startsWith(`${side.build}/`) || row[2].startsWith(`${side.daemonExecutable} `)))
    .map(([, pid, command]) => ({ pid: Number(pid), command }));
}

export function daemonPid(side) {
  const rows = processes(side).filter(({ command }) => command.startsWith(`${side.daemonExecutable} `) && !command.includes('/rust-daemon/host.mjs '));
  assert.equal(rows.length, 1, `Expected one daemon process for the serialized target; found ${rows.length}`);
  return rows[0].pid;
}

export async function dispose(side) {
  side.model.close();
  side.check();
  for (const signal of ['SIGTERM', 'SIGKILL']) {
    const pids = processes(side).map(row => row.pid);
    if (side.warm?.exitCode === null && side.warm.signalCode === null && side.warm.pid) pids.push(side.warm.pid);
    for (const pid of new Set(pids)) { try { process.kill(pid, signal); } catch (error) { if (error.code !== 'ESRCH') throw error; } }
    if (!pids.length) break;
    const end = performance.now() + 1200;
    while (processes(side).length && performance.now() < end) await delay(25);
  }
  if (side.warmDone) await bounded(side.warmDone, 2500, 'Warm launcher shutdown');
  assert.equal(processes(side).length, 0, `Refusing to delete live fixture ${side.root}`);
  rmSync(side.root, { recursive: true });
}

export function diagnostic(side) {
  return [side.warmLog, ...['runtime/stderr.log', 'rust-daemon.stderr.log'].map(name => {
    const path = name.startsWith('runtime/') ? join(side.rt, name) : join(side.root, name);
    return existsSync(path) ? readFileSync(path, 'utf8').slice(-4000) : '';
  })].filter(Boolean).join('\n').replaceAll(side.root, '<fixture>');
}

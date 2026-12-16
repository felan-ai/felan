import { offlineEnvironment } from '../offline-environment.mjs';
import { compareSlot, sessionFixtureName } from '../compare-slot.mjs';
import './isolated-target.mjs';
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { setTimeout as sleep } from 'node:timers/promises';
import { assertTargetIdentity, resolveDaemonTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { probeDaemon, readControlFrame } from '../../../original/apps/daemon/dist/daemon/ipc.js';
import { fixtureScripts, fixtureTools } from './fixture-tools.mjs';

export const cases = fileURLToPath(new URL('../../session-cases/', import.meta.url));
const fixtureRoot = () => join(realpathSync('/tmp'), sessionFixtureName());
const dist = fileURLToPath(new URL('../../../original/apps/felan/dist/', import.meta.url));
const active = new Set();
function groupMembers(group) {
  const rows = execFileSync('/bin/ps', ['-axww', '-o', 'pgid=,pid=,ppid=,uid=,stat=,command='], { encoding: 'utf8', maxBuffer: 64 << 20 });
  return rows.split('\n').flatMap(row => {
    const match = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\S+)\s*(.*)$/u.exec(row);
    return match && Number(match[1]) === group ? [{ pid: match[2], parent: match[3], uid: match[4], state: match[5], command: match[6].slice(0, 160) }] : [];
  });
}
function killGroup(child) {
  if (!child.pid) return;
  try {
    process.kill(-child.pid, 'SIGKILL');
  } catch (e) {
    if (e.code === 'ESRCH') return;
    // A daemon that exited by itself and is not reaped yet leaves a group of zombies, which macOS refuses to signal.
    const members = groupMembers(child.pid);
    if (e.code === 'EPERM' && members.every(({ state }) => state.startsWith('Z'))) return;
    e.message += `. Process group ${child.pid}: ${JSON.stringify(members)}`;
    throw e;
  }
}
// The daemon runs a tool's command in a process group of its own, so the command outlives the daemon's group.
// One that waits for a scenario's release file would loop until the machine restarts. Its command line names
// a script under the fixture root.
function killStrays(root) {
  let rows;
  try { rows = execFileSync('ps', ['-axww', '-o', 'pid=,command='], { encoding: 'utf8', maxBuffer: 64 << 20 }); } catch { return; }
  for (const row of rows.split('\n')) {
    const [, pid, command] = row.match(/^\s*(\d+)\s+(.*)$/) ?? [];
    if (!pid || Number(pid) === process.pid || !command.includes(`${root}/`)) continue;
    try { process.kill(Number(pid), 'SIGKILL'); } catch (e) { if (e.code !== 'ESRCH') throw e; }
  }
}
process.on('exit', () => {
  for (const i of active) {
    for (const c of i.children) killGroup(c);
    killStrays(i.root);
    if (lstatSync(i.root).ino === i.ino) rmSync(i.root, { recursive: true, force: true });
  }
});
for (const [signal, code] of [['SIGINT', 130], ['SIGTERM', 143]]) process.once(signal, () => process.exit(code));

export function scenarioDirectories(host) {
  assert(['m1', 'k4', 'k4-title', 'k7', 'k7b', 'k8', 'k9', 'k12', 'k16', 'k18', 'packaged'].includes(host), 'Unknown comparison host');
  if (host === 'm1') return ['scenarios', 'scenarios-native-compaction'];
  return host === 'k4' ? ['scenarios', 'scenarios-k4'] : [`scenarios-${host}`];
}

export function isolate(exportFormat = 'jsonl', host = 'm1', tools) {
  assert(['darwin', 'linux'].includes(process.platform), 'M1 uses POSIX local IPC');
  assert(['jsonl', 'html'].includes(exportFormat), 'Unknown export format');
  const scripts = tools === undefined ? undefined : fixtureScripts(tools);
  const root = fixtureRoot();
  mkdirSync(root, { mode: 0o700 });
  const directory = join(root, 'rt'), agent = join(directory, 'agent'), work = join(root, 'work');
  const i = { root, directory, work, agent, hostName: host, exportPath: join(work, `session.${exportFormat}`), ino: lstatSync(root).ino, children: new Set() };
  active.add(i);
  for (const path of [agent, work, ...['home', 'tmp', 'config', 'cache', 'data', 'run'].map((p) => join(root, p))]) {
    mkdirSync(path, { recursive: true, mode: 0o700 });
  }
  const bin = join(root, 'bin');
  if (scripts) fixtureTools(bin, tools, scripts);
  i.env = {
    ...offlineEnvironment(root, tools === undefined ? { path: process.env.PATH } : { fixtureBins: [bin] }),
    ...(compareSlot() ? { FELAN_COMPARE_SLOT: String(compareSlot()) } : {}),
    NODE_OPTIONS: `--import=${new URL('./isolated-target.mjs', import.meta.url).href}`,
    LANG: 'en_US.UTF-8',
    TZ: 'UTC',
    SHELL: '/bin/bash',
    HOME: join(root, 'home'),
    FELAN_AGENT_DIR: agent,
    TMPDIR: join(root, 'tmp'),
    PI_CODING_AGENT_DIR: agent,
    XDG_CONFIG_HOME: join(root, 'config'),
    XDG_CACHE_HOME: join(root, 'cache'),
    XDG_DATA_HOME: join(root, 'data'),
    XDG_RUNTIME_DIR: join(root, 'run'),
    PI_OFFLINE: '1',
    PI_SKIP_VERSION_CHECK: '1',
    FELAN_SKIP_VERSION_CHECK: '1',
    CI: '1',
    // Neither daemon may reach the OS keyring or open an application from a comparison.
    FELAN_DAEMON_FIXTURE_HOST_IO: '1',
  };
  i.target = {
    kind: 'isolated',
    directory,
    namespaceId: 'cli-' + createHash('sha256').update(directory).digest('hex').slice(0, 32),
    storeRoots: [directory],
  };
  i.resolved = resolveDaemonTarget(i.target);
  check(i);
  i.host = join(agent, 'host.json');
  scenarioDirectories(host);
  const config = host === 'packaged'
    ? new URL('../../../original/apps/felan/src/host.json', import.meta.url)
    : join(cases, `host.${['k7','k7b','k9','k16'].includes(host) ? 'm1' : host}.json`);
  copyFileSync(config, i.host);
  chmodSync(i.host, 0o600);
  writeFileSync(join(work, 'fixture.txt'), 'A violet bicycle.\n');
  return i;
}
export function skillFixturePath(i, scope, name) {
  check(i);
  assert(['project', 'user'].includes(scope));
  assert.match(name, /^[a-z0-9][a-z0-9-]*$/);
  return join(scope === 'project' ? i.work : i.env.HOME, '.agents', 'skills', name, 'SKILL.md');
}
export function check(i) {
  assert(
    active.has(i) && i.root === fixtureRoot() &&
      lstatSync(i.root).ino === i.ino,
  );
  assert.equal(i.target.kind, 'isolated');
  assert.equal(i.target.directory, join(i.root, 'rt'));
  assert.deepEqual(i.target.storeRoots, [i.directory]);
  assert.equal(i.resolved.endpoint, join(i.directory, 'runtime', 'ipc.sock'));
  assert.equal(i.resolved.agentDir, i.agent);
  for (const path of [i.env.HOME, i.env.TMPDIR, i.agent, i.work, i.directory]) {
    assert(realpathSync(path).startsWith(i.root + '/'));
  }
  assert.equal(i.env.FELAN_AGENT_DIR, i.agent);
}
function child(i, bin, args, stdio) {
  check(i);
  const c = spawn(bin, args, { env: i.env, cwd: i.work, detached: true, stdio });
  i.children.add(c);
  c.done = new Promise((resolve, reject) => {
    c.once('error', reject);
    c.once('close', (code, signal) => resolve({ code, signal }));
  });
  c.done.catch(() => {});
  c.once('close', () => {
    if (!c.pid) {
      i.children.delete(c);
      return;
    }
    try {
      process.kill(-c.pid, 0);
    } catch (e) {
      if (e.code === 'ESRCH') i.children.delete(c);
    }
  });
  c.stderrText = '';
  c.stderr?.on('data', (b) => {
    c.stderrText = (c.stderrText + b).slice(-4096);
  });
  return c;
}
export function jsonClient(i, prompt) {
  assert(typeof prompt === 'string' && !prompt.startsWith('-'));
  const tap = fileURLToPath(new URL('./client-tap.mjs', import.meta.url));
  return child(i, process.execPath, [
    '--import',
    tap,
    join(dist, 'cli.js'),
    '--daemon-runtime',
    i.directory,
    '--mode',
    'json',
    prompt,
  ], ['ignore', 'pipe', 'pipe']);
}
// A launcher tells a Rust daemon which provider digest its TypeScript clients expect (ADR-023).
async function expectedComposition(target, host) {
  const { resolveClientHostComposition } = await import(pathToFileURL(join(dist, 'daemon-entrypoint.js')).href);
  return resolveClientHostComposition(target, host);
}
export async function daemon(i, cmd, { startupFailure = false } = {}) {
  const composition = cmd && await expectedComposition(i.target, i.host);
  const c = child(i, cmd ?? process.execPath, [
    ...(cmd ? [] : [join(dist, 'daemon-host.js')]),
    JSON.stringify(i.target),
    ...(i.userHost ? [] : ['--host-config', i.host]),
    ...(cmd ? ['--provider-digest', composition.providerDigest, '--config-digest', composition.configDigest] : []),
  ], ['ignore', 'ignore', 'pipe', 'pipe']);
  const deadline = performance.now() + 10_000;
  const channel = c.stdio[3];
  channel.on('error', () => {});
  try {
    if (startupFailure) {
      const { code, signal } = await Promise.race([c.done, sleep(10_000, undefined, { ref: false })]);
      assert.equal(code, 1, `Expected startup failure: ${c.stderrText}`);
      assert(!existsSync(i.resolved.endpoint), 'A rejected host must not open the daemon socket');
      return {
        code, signal, stderr: c.stderrText,
        diagnostics: readFileSync(join(i.directory, 'runtime', 'stderr.log'), 'utf8'),
      };
    }
    const r = await Promise.race([
      readControlFrame(channel, 10000),
      c.done.then((s) => {
        throw Error(`Daemon exited ${JSON.stringify(s)}: ${c.stderrText}`);
      }),
    ]);
    assertTargetIdentity(i.resolved, r.identity, r.identity);
    assert.equal(r.re, 'launch');
    assert.equal(r.state, 'ready');
    assert.equal(r.outcome, 'accepted');
    const remaining = deadline - performance.now();
    assert(remaining > 0, 'Readiness deadline expired');
    assert.deepEqual(r.identity.rootSet, [i.directory]);
    await probeDaemon(i.resolved, r.identity, Math.min(2000, remaining));
    await new Promise((resolve, reject) => channel.write(Buffer.from([1]), (e) => e ? reject(e) : resolve()));
    channel.end();
    return { child: c, identity: r.identity };
  } catch (e) {
    channel.destroy();
    throw e;
  }
}
export async function stop(c) {
  if (!c) return;
  if (c.exitCode === null && c.signalCode === null) c.kill('SIGTERM');
  const result = await Promise.race([c.done, sleep(5000, undefined, { ref: false })]);
  assert.equal(result?.code, 0, `Daemon failed graceful stop: ${JSON.stringify(result)} ${c.stderrText}`);
}
export async function cleanup(i) {
  for (const c of i.children) {
    killGroup(c);
    await c.done.catch(() => {});
  }
  killStrays(i.root);
  assert.equal(lstatSync(i.root).ino, i.ino);
  rmSync(i.root, { recursive: true, force: true });
  active.delete(i);
}

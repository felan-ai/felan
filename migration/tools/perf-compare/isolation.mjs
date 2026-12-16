import { offlineEnvironment } from '../offline-environment.mjs';
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { copyFileSync, lstatSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { userInfo } from 'node:os';
import { basename, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { fixtureTools } from '../session-compare/fixture-tools.mjs';
import { hostConfig } from '../tui-compare/fixture.mjs';

const tmp = realpathSync('/tmp');
const active = new Set();
const hosts = { m1: '../../session-cases/host.m1.json', packaged: '../../../original/apps/felan/src/host.json' };
const kill = (pid, signal) => {
  try {
    process.kill(pid, signal);
  } catch (error) {
    if (error.code !== 'ESRCH') throw error;
  }
};

function checkRoot(root) {
  assert.match(basename(root), /^fpc-[a-zA-Z0-9]{6}$/);
  assert.equal(root, join(tmp, basename(root)));
  assert.equal(realpathSync(root), root);
  const stat = lstatSync(root);
  assert(stat.isDirectory() && stat.uid === process.getuid() && (stat.mode & 0o077) === 0, 'Fixture must be private');
  return stat;
}

export function validateTarget(root, env, target) {
  checkRoot(root);
  const directory = join(root, 'rt'), agent = join(directory, 'agent');
  assert.deepEqual(target, { kind: 'isolated', directory, namespaceId: basename(root), storeRoots: [directory] });
  assert.equal(env.HOME, join(root, 'home'));
  assert.equal(env.FELAN_AGENT_DIR, agent);
  assert.equal(env.TMPDIR, join(root, 'tmp'));
  for (const dir of [directory, agent, env.HOME, env.TMPDIR]) {
    assert.equal(realpathSync(dir), dir, 'Fixture path cannot be a symlink');
  }
}

export function isolate(host) {
  assert(Object.hasOwn(hosts, host), 'Unknown host');
  const root = mkdtempSync(join(tmp, 'fpc-'));
  const pin = checkRoot(root);
  const directory = join(root, 'rt'), agent = join(directory, 'agent'), work = join(root, 'work');
  const env = {
    HOME: join(root, 'home'),
    FELAN_AGENT_DIR: agent,
    PI_CODING_AGENT_DIR: agent,
    TMPDIR: join(root, 'tmp'),
    XDG_CONFIG_HOME: join(root, 'config'),
    XDG_CACHE_HOME: join(root, 'cache'),
    XDG_DATA_HOME: join(root, 'data'),
    XDG_RUNTIME_DIR: join(root, 'run'),
    ...offlineEnvironment(root, { fixtureBins: [join(root, 'bin')] }),
    LANG: 'en_US.UTF-8',
    TZ: 'UTC',
    SHELL: '/bin/sh',
    PI_OFFLINE: '1',
    PI_SKIP_VERSION_CHECK: '1',
    FELAN_SKIP_VERSION_CHECK: '1',
    CI: '1',
    FELAN_DAEMON_FIXTURE_HOST_IO: '1',
    FELAN_PERF_ROOT: root,
  };
  // macOS examines a new executable the first time it runs, for about 130 ms. A user's own `claude` is not new,
  // so that time is not a daemon's: each stand-in runs once before a daemon can start it.
  for (const cli of ['claude', 'agy']) spawnSync(join(root, 'offline-bin', cli), { stdio: 'ignore' });
  const target = { kind: 'isolated', directory, namespaceId: basename(root), storeRoots: [directory] };
  const fixture = {
    root,
    directory,
    agent,
    work,
    env,
    target,
    pin,
    children: new Set(),
    hostConfig: join(agent, 'host.json'),
    endpoint: join(directory, 'runtime/ipc.sock'),
  };
  active.add(fixture);
  try {
    for (
      const path of [work, env.HOME, env.TMPDIR, env.XDG_CONFIG_HOME, env.XDG_CACHE_HOME, env.XDG_DATA_HOME, env.XDG_RUNTIME_DIR, agent]
    ) {
      mkdirSync(path, { mode: 0o700, recursive: true });
    }
    fixtureTools(join(root, 'bin'), { git: { script: 'exit 128' } });
    copyFileSync(hostConfig(fileURLToPath(new URL(hosts[host], import.meta.url))).file, fixture.hostConfig);
    writeFileSync(join(work, 'fixture.txt'), 'A violet bicycle.\n');
    check(fixture);
    return fixture;
  } catch (error) {
    remove(fixture);
    throw error;
  }
}

export function sandboxProfile(fixture, port) {
  check(fixture);
  assert(Number.isInteger(port) && port > 0 && port <= 65535, 'Invalid loopback provider port');
  const home = userInfo().homedir;
  const denied = [join(home, '.felan'), join(home, '.pi'), join(tmp, `felan-${process.getuid()}-daemon-v1`)];
  return `(version 1) (allow default)
(deny file-read* file-write* ${denied.map((path) => `(subpath ${JSON.stringify(path)})`).join(' ')})
(deny file-read-data (regex #"(^|/)\\.env($|\\.)"))
(deny network-outbound)
(allow network-outbound (remote tcp "localhost:${port}"))
(allow network-outbound (remote unix-socket (path ${JSON.stringify(fixture.endpoint)})))`;
}

export function check(fixture) {
  assert(active.has(fixture), 'Unknown fixture');
  const { ino, dev } = checkRoot(fixture.root);
  assert(ino === fixture.pin.ino && dev === fixture.pin.dev, 'Fixture was replaced');
  validateTarget(fixture.root, fixture.env, fixture.target);
  assert.equal(realpathSync(fixture.work), join(fixture.root, 'work'));
  assert.equal(fixture.endpoint, join(fixture.directory, 'runtime/ipc.sock'));
}

export function startChild(fixture, file, args, stdio) {
  check(fixture);
  const child = spawn(file, args, { env: fixture.env, cwd: fixture.work, detached: true, stdio });
  fixture.children.add(child);
  child.done = new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('close', (code, signal) => resolve({ code, signal }));
  });
  child.done.catch(() => {});
  return child;
}

export async function bounded(promise, ms, description) {
  let timer;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`${description} timed out after ${ms} ms`)), ms);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

export function daemonPid(fixture, wrapper) {
  check(fixture);
  const rows = execFileSync('/bin/ps', ['-axww', '-o', 'pid=,ppid=,command='], { encoding: 'utf8' });
  const matches = rows.split('\n').map((line) => line.match(/^\s*(\d+)\s+(\d+)\s+(.+)$/)).filter((row) =>
    row && Number(row[2]) === wrapper.pid && row[3].includes(JSON.stringify(fixture.target))
  );
  assert.equal(matches.length, 1, 'Expected one daemon process with the exact fixture target under time(1)');
  return Number(matches[0][1]);
}

function remove(fixture) {
  const { dev, ino } = checkRoot(fixture.root);
  assert(dev === fixture.pin.dev && ino === fixture.pin.ino, 'Will not remove a replaced fixture');
  rmSync(fixture.root, { recursive: true });
  active.delete(fixture);
}

export async function cleanup(fixture) {
  for (const child of fixture.children) if (child.pid) kill(-child.pid, 'SIGKILL');
  await Promise.allSettled([...fixture.children].map((child) => child.done));
  for (const child of fixture.children) {
    if (!child.pid) continue;
    const deadline = performance.now() + 3000;
    for (;;) {
      try {
        process.kill(-child.pid, 0);
      } catch (error) {
        if (error.code === 'ESRCH') break;
        throw error;
      }
      assert(performance.now() < deadline, 'Fixture process group did not exit');
      await delay(25);
    }
  }
  remove(fixture);
}

process.on('exit', () => {
  for (const fixture of active) for (const child of fixture.children) if (child.pid) kill(-child.pid, 'SIGKILL');
});

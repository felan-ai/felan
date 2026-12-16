import { offlineEnvironment } from '../offline-environment.mjs';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { lstatSync, mkdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { spawn } from 'node:child_process';
import { userInfo } from 'node:os';
import { basename, dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { fixtureTools } from '../session-compare/fixture-tools.mjs';

export const tmp = realpathSync('/tmp');
export const root = join(tmp, 'felan-cli-compare');
export const repo = realpathSync(fileURLToPath(new URL('../../..', import.meta.url)));
export const original = join(repo, 'original');
export const cli = join(original, 'apps/felan/dist/cli.js');
export const tsDaemon = join(original, 'apps/felan/dist/daemon-host.js');
export const wrapper = fileURLToPath(new URL('./daemon-wrapper.mjs', import.meta.url));
const register = fileURLToPath(new URL('./register.mjs', import.meta.url));

export function reserve() {
  mkdirSync(root, { mode: 0o700 });
  const { ino, dev } = lstatSync(root);
  return () => {
    const stat = lstatSync(root);
    assert(stat.isDirectory() && stat.ino === ino && stat.dev === dev, 'Fixture root changed');
    rmSync(root, { recursive: true });
  };
}

export function targetFor(directory) {
  return {
    kind: 'isolated', directory,
    namespaceId: 'cli-' + createHash('sha256').update(directory).digest('hex').slice(0, 32),
    storeRoots: [directory],
  };
}

export function assertFixture(env, target = targetFor(env.FELAN_CLI_COMPARE_RUNTIME)) {
  const directory = env.FELAN_CLI_COMPARE_RUNTIME;
  const fixture = dirname(env.HOME);
  assert.match(relative(root, fixture), /^\d{3,5}$/u, 'Refusing to use a runtime outside the CLI fixture');
  assert.equal(directory, join(root, `rt-${basename(fixture)}`));
  for (const [key, path] of Object.entries({ HOME: join(fixture, 'home'), FELAN_AGENT_DIR: join(directory, 'agent'),
    TMPDIR: join(fixture, 'tmp'), XDG_RUNTIME_DIR: join(fixture, 'run') })) {
    assert.equal(env[key], path);
    assert.equal(realpathSync(path), path);
    assert.equal(lstatSync(path).mode & 0o777, 0o700);
  }
  for (const path of [root, fixture, directory, join(directory, 'runtime')]) {
    const stat = lstatSync(path);
    assert(stat.isDirectory() && stat.uid === process.getuid());
    assert.equal(realpathSync(path), path);
    assert.equal(stat.mode & 0o777, 0o700);
  }
  assert.deepEqual(target, targetFor(directory), 'Refusing a non-fixture daemon target');
  return fixture;
}

export function fixture(ordinal, daemon, options = {}) {
  assert(Number.isInteger(ordinal) && ordinal > 0);
  const path = join(root, String(ordinal).padStart(3, '0'));
  mkdirSync(path, { mode: 0o700 });
  const directory = join(root, `rt-${basename(path)}`), agent = join(directory, 'agent'), work = join(path, 'work');
  for (const item of [directory, agent, join(directory, 'runtime'), work, ...['home', 'tmp', 'config', 'cache', 'data', 'run', 'pids'].map(p => join(path, p))]) {
    mkdirSync(item, { mode: 0o700 });
  }
  const bin = join(path, 'bin');
  fixtureTools(bin, { git: { script: 'exit 128' }, ...options.tools });
  const launch = join(bin, 'fixture-daemon');
  writeFileSync(launch, `#!/bin/sh\nexec "$FELAN_CLI_COMPARE_NODE" --import "$FELAN_CLI_COMPARE_REGISTER" "$FELAN_CLI_COMPARE_WRAPPER" "$@"\n`, { flag: 'wx', mode: 0o700 });
  const environment = {
    ...offlineEnvironment(path, { fixtureBins: [bin] }), LANG: 'en_US.UTF-8', TZ: 'UTC', SHELL: '/bin/sh',
    HOME: join(path, 'home'), TMPDIR: join(path, 'tmp'), FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent,
    XDG_CONFIG_HOME: join(path, 'config'), XDG_CACHE_HOME: join(path, 'cache'), XDG_DATA_HOME: join(path, 'data'), XDG_RUNTIME_DIR: join(path, 'run'),
    TERM: 'xterm-256color', PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_SKIP_VERSION_CHECK: '1',
    FELAN_DAEMON_FIXTURE_HOST_IO: '1', NODE_OPTIONS: `--import=${register}`,
    FELAN_CLI_COMPARE_NODE: process.execPath, FELAN_CLI_COMPARE_REGISTER: register, FELAN_CLI_COMPARE_WRAPPER: wrapper,
    FELAN_CLI_COMPARE_RUNTIME: directory, FELAN_DAEMON_COMMAND: launch, FELAN_CLI_COMPARE_BACKEND: daemon ?? 'ts',
    ...(options.blocked ? { FELAN_CLI_COMPARE_BLOCKED: '1' } : {}),
    ...(options.mismatch ? { FELAN_CLI_COMPARE_DAEMON_VERSION: '0.0.1' } : {}),
  };
  const target = targetFor(directory);
  assertFixture(environment, target);
  return { path, directory, agent, work, environment, target };
}

export function sandbox(f, port) {
  assert.equal(process.platform, 'darwin', 'The CLI comparison requires the macOS sandbox');
  assertFixture(f.environment, f.target);
  assert(port === undefined || (Number.isInteger(port) && port > 0 && port <= 65535));
  const endpoint = join(f.directory, 'runtime', 'ipc.sock');
  const unix = side => `(${side} unix-socket (path ${JSON.stringify(endpoint)}))`;
  const account = userInfo();
  const production = join(tmp, `felan-${account.uid}-daemon-v1`);
  const path = join(f.path, 'sandbox.sb');
  writeFileSync(path, `(version 1)
(allow default)
(deny network*)
(allow network-bind network-inbound ${unix('local')})
(allow network-outbound ${unix('remote')} ${port === undefined ? '' : `(remote tcp ${JSON.stringify(`localhost:${port}`)})`})
(deny file-read* file-write* (subpath ${JSON.stringify(join(account.homedir, '.felan'))}) (subpath ${JSON.stringify(production)}))
(deny file-write* (require-not (require-any (subpath ${JSON.stringify(f.path)}) (subpath ${JSON.stringify(f.directory)}) (subpath ${JSON.stringify(join(root, 'coordinator'))}) (literal "/dev/null") (regex #"^/dev/(tty|pty|ptmx|pts)"))))
`, { flag: 'wx', mode: 0o600 });
  return path;
}

export function start(f, profile, cmd, args, stdin = null, keepInput = false) {
  assertFixture(f.environment, f.target);
  const child = spawn('/usr/bin/sandbox-exec', ['-f', profile, cmd, ...args], {
    cwd: f.work, env: f.environment, detached: true, stdio: [stdin === null && !keepInput ? 'ignore' : 'pipe', 'pipe', 'pipe'],
  });
  const stdout = [], stderr = [];
  child.stdout.on('data', chunk => stdout.push(chunk));
  child.stderr.on('data', chunk => stderr.push(chunk));
  child.stdin?.on('error', error => { if (!['EPIPE', 'ERR_STREAM_DESTROYED'].includes(error.code)) child.emit('error', error); });
  if (stdin !== null) child.stdin.end(stdin);
  const done = new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('close', (code, signal) => resolve({ code, signal, stdout: Buffer.concat(stdout).toString('utf8'), stderr: Buffer.concat(stderr).toString('utf8') }));
  });
  done.catch(() => {});
  return { child, done };
}

export function killFixtureGroups(running, scan, kill) {
  const signaled = new Set();
  const killOnce = group => {
    if (signaled.has(group)) return;
    kill(group);
    signaled.add(group);
  };
  for (const { pid } of running) if (pid) killOnce(pid);
  for (const { pid, group } of scan()) {
    assert(pid > 1 && group > 1 && group !== process.pid, 'Unexpected fixture process group');
    killOnce(group);
  }
}

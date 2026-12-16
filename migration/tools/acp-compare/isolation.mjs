import { offlineEnvironment } from '../offline-environment.mjs';
import { fixtureTools } from '../session-compare/fixture-tools.mjs';
import assert from 'node:assert/strict';
import { copyFileSync, lstatSync, mkdirSync, readFileSync, realpathSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { userInfo } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { buildTap } from '../cli-compare/native-tap.mjs';
import { hostConfig } from '../tui-compare/fixture.mjs';

const tmp = realpathSync('/tmp');
export const root = join(tmp, 'felan-acp-compare');
export const repo = fileURLToPath(new URL('../../../', import.meta.url));
export const cli = join(repo, 'original/apps/felan/dist/cli.js');
export const daemonHost = join(repo, 'original/apps/felan/dist/daemon-host.js');
export const paths = Object.freeze({
  home: join(root, 'home'), work: join(root, 'work'), tmp: join(root, 'tmp'), rt: join(root, 'rt'),
  agent: join(root, 'rt/agent'), supervisor: join(root, 'supervisor.sock'),
  frames: join(root, 'daemon-frames.jsonl'), wire: join(root, 'wire.bin'), endpoint: join(root, 'rt/runtime/ipc.sock'),
  daemonShim: join(root, 'bin/daemon'), profile: join(root, 'isolated.sb'), log: join(root, 'launch.stderr'),
});
const hook = new URL('./hook.mjs', import.meta.url);
const launcher = fileURLToPath(new URL('./daemon-host.mjs', import.meta.url));
const production = join(tmp, `felan-${process.getuid()}-daemon-v1`);
const accountAgent = join(userInfo().homedir, '.felan');
const shell = (s) => `'${s.replaceAll("'", "'\\''")}'`;

export function assertDirectory(path) {
  const st = lstatSync(path);
  assert(st.isDirectory() && st.uid === process.getuid() && !(st.mode & 0o077) && realpathSync(path) === path,
    `Not a private fixture directory: ${path}`);
  return st;
}

export function assertTarget(target, env) {
  assert.equal(target?.kind, 'isolated');
  assert.equal(target.directory, paths.rt);
  assert.deepEqual(target.storeRoots ?? [paths.rt], [paths.rt]);
  assert.equal(env.HOME, paths.home);
  assert.equal(env.FELAN_AGENT_DIR, paths.agent);
  assert.equal(env.TMPDIR, paths.tmp);
  for (const dir of [root, paths.rt, paths.home, paths.agent, paths.tmp]) assertDirectory(dir);
}

export function trustedExecutable(input) {
  assert(input?.startsWith('/'), 'Use an absolute executable path, not a shell command');
  const refuseAccountPath = path => {
    assert(![production, accountAgent].some(dir => path === dir || path.startsWith(dir + '/')), 'Refusing account paths');
  };
  refuseAccountPath(resolve(input));
  const path = realpathSync(input);
  refuseAccountPath(path);
  const st = lstatSync(path);
  assert(st.isFile() && st.mode & 0o111, `Not executable: ${path}`);
  return path;
}

export function reserve(scenario, daemon) {
  assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
  assert.equal(process.platform, 'darwin', 'The ACP comparison requires the macOS filesystem and network sandbox');
  mkdirSync(root, { mode: 0o700 });
  const { ino, dev } = assertDirectory(root);
  function dispose() {
    const st = assertDirectory(root);
    assert(st.ino === ino && st.dev === dev, 'Fixture root was replaced');
    rmSync(root, { recursive: true });
  }
  try {
    const bins = [join(root, 'bin')];
    if (scenario.tools) {
      const bin = join(root, 'fixture-bin');
      fixtureTools(bin, scenario.tools);
      bins.unshift(bin);
    }
    const env = {
      ...offlineEnvironment(root, { fixtureBins: bins }), LANG: 'en_US.UTF-8', LC_ALL: 'en_US.UTF-8', TZ: 'UTC', SHELL: '/bin/sh',
      HOME: paths.home, TMPDIR: paths.tmp, FELAN_AGENT_DIR: paths.agent, PI_CODING_AGENT_DIR: paths.agent,
      PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_SKIP_VERSION_CHECK: '1', CI: '1',
      FELAN_DAEMON_FIXTURE_HOST_IO: '1', NODE_OPTIONS: `--import=${hook.href}`,
      FELAN_DAEMON_COMMAND: paths.daemonShim, FELAN_ACP_DAEMON: daemon,
      FELAN_ACP_COMPARE_ROLE: 'client',
    };
    if (daemon !== 'ts') env.FELAN_ACP_DAEMON_TAP = buildTap(root);
    for (const [key, name] of [['CONFIG_HOME', 'config'], ['CACHE_HOME', 'cache'], ['DATA_HOME', 'data'], ['RUNTIME_DIR', 'run']]) {
      env[`XDG_${key}`] = join(root, name);
    }
    for (const dir of [paths.rt, paths.agent, paths.home, paths.tmp, paths.work, join(root, 'bin'),
      env.XDG_CONFIG_HOME, env.XDG_CACHE_HOME, env.XDG_DATA_HOME, env.XDG_RUNTIME_DIR]) {
      mkdirSync(dir, { mode: 0o700 });
    }
    assertTarget({ kind: 'isolated', directory: paths.rt }, env);
    copyFileSync(hostConfig(scenario.host).file, join(paths.agent, 'host.json'));
    writeFileSync(join(paths.work, 'fixture.txt'), 'A violet bicycle.\n');
    writeFileSync(paths.daemonShim, `#!/bin/sh\nexec ${shell(process.execPath)} ${shell(launcher)} "$@"\n`, { flag: 'wx', mode: 0o700 });
    function sandbox(port) {
      assert(Number.isSafeInteger(port) && port > 0 && port <= 65535);
      writeFileSync(paths.profile, `(version 1)
(allow default)
(deny file-read* file-write* (subpath ${JSON.stringify(accountAgent)}) (subpath ${JSON.stringify(production)}))
(deny network-outbound (remote ip))
(allow network-outbound (remote ip "localhost:${port}"))
`, { flag: 'wx', mode: 0o600 });
    }
    if (scenario.legacy) seedLegacy(scenario.legacy);
    return { env, sandbox, dispose };
  } catch (error) {
    dispose();
    throw error;
  }
}

function seedLegacy(name) {
  assert.match(name, /^[a-z0-9-]+$/);
  const source = readFileSync(join(repo, 'migration/session-cases/fixtures', name + '.jsonl'), 'utf8');
  const end = source.indexOf('\n');
  const header = JSON.parse(source.slice(0, end));
  assert.equal(header.cwd, '$cwd');
  header.cwd = paths.work;
  const dir = join(paths.agent, 'sessions', `--${paths.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const dest = join(dir, `${header.timestamp.replace(/[:.]/g, '-')}_${header.id}.jsonl`);
  writeFileSync(dest, JSON.stringify(header) + source.slice(end), { mode: 0o600, flag: 'wx' });
  const date = new Date(header.timestamp);
  utimesSync(dest, date, date);
}

export function assertLaunch(args, env) {
  const target = JSON.parse(args[0]);
  assertTarget(target, env);
  for (let i = 1; i < args.length; i += 2) {
    const value = args[i + 1];
    switch (args[i]) {
      case '--host-config':
        assert.equal(value, join(paths.agent, 'host.json'));
        assert.equal(realpathSync(value), value);
        break;
      case '--provider-digest':
      case '--config-digest':
        assert.match(value, /^[a-f0-9]{64}$/);
        break;
      default:
        throw Error(`Refusing daemon launch flag: ${args[i]}`);
    }
  }
  return target;
}

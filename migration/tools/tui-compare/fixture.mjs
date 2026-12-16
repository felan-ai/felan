import { offlineEnvironment } from '../offline-environment.mjs';
import assert from 'node:assert/strict';
import { accessSync, closeSync, constants, copyFileSync, cpSync, existsSync, linkSync, lstatSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, readlinkSync, readSync, realpathSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { userInfo } from 'node:os';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { seedMemory } from '../session-compare/memory-fixture.mjs';
import { provider } from '../session-compare/provider.mjs';
import { fixtureTools } from '../session-compare/fixture-tools.mjs';
import { fixtureChromeDiscoverySource } from '../session-compare/chrome-fixture.mjs';
import { fixtureSecretStorageSource, mcpConfig } from '../session-compare/mcp-fixture.mjs';
import { tuiFixtureNames } from '../compare-slot.mjs';

export const tool = dirname(fileURLToPath(import.meta.url));
const original = resolve(tool, '../../../original');
export const tmp = realpathSync('/tmp');

// Both daemons switch a new store to WAL with no busy timeout. A reader that opens the file with SQLite
// before that takes a shared lock, and the daemon then stays blocked instead of starting. Bytes 18 and 19
// of the header are 2 once the file is in WAL mode, and reading them takes no SQLite lock.
export function walMode(file) {
  let fd;
  try {
    fd = openSync(file, 'r');
    const header = Buffer.alloc(20);
    return readSync(fd, header, 0, 20, 0) === 20 && header[18] === 2 && header[19] === 2;
  } catch { return false; } finally { if (fd !== undefined) closeSync(fd); }
}
const home = userInfo().homedir;
export const roots = tuiFixtureNames().map(name => join(tmp, name));
export function hostConfig(path = resolve(tool, '../../session-cases/host.m1.json')) {
  const requested = resolve(path);
  assert(!inside(join(home, '.felan'), requested), 'Refusing account agent directory');
  const file = realpathSync(requested);
  assert(!inside(join(home, '.felan'), file), 'Refusing account agent directory');
  const config = JSON.parse(readFileSync(file, 'utf8'));
  assert(config && typeof config === 'object' && !Array.isArray(config), 'Invalid host config');
  const packaged = join(original, 'apps/felan/src/host.json');
  return { file, kind: file === packaged ? 'packaged' : basename(file) === 'host.k4.json' ? 'k4' : 'm1' };
}
export function safe(value) {
  assert(!value.includes(home) && !value.includes(`/felan-${process.getuid()}-daemon-v1`), 'Refusing account path');
  return value;
}
function inside(parent, child) {
  const rel = relative(parent, child);
  return rel === '' || !(rel === '..' || rel.startsWith(`..${sep}`) || isAbsolute(rel));
}
function ownedDir(path, create) {
  safe(path);
  const directory = create(path), { ino, dev } = lstatSync(directory);
  function check() {
    const st = lstatSync(directory);
    assert(st.isDirectory() && st.ino === ino && st.dev === dev && realpathSync(directory) === directory);
  }
  return { directory, check, remove() { check(); rmSync(directory, { recursive: true }); } };
}
// macOS scans an executable the first time it runs, about 1.6 s for Node, and runs the scans one after another, so
// several comparisons that start together each wait for all of them. A hard link keeps the file that already ran.
function placeExecutable(src, dest) {
  try { linkSync(src, dest); }
  catch (error) {
    if (!['EXDEV', 'EPERM', 'EMLINK'].includes(error.code)) throw error;
    copyFileSync(src, dest, constants.COPYFILE_FICLONE);
  }
}
function copy(src, dest) {
  cpSync(src, dest, { recursive: true, verbatimSymlinks: true, mode: constants.COPYFILE_FICLONE,
    filter(path) {
      if (lstatSync(path).isSymbolicLink()) {
        const link = readlinkSync(path);
        assert(!isAbsolute(link) && inside(original, resolve(dirname(path), link)), 'Build contains an external link');
      }
      return true;
    } });
}
function replaceOnce(source, old, updated) {
  assert.equal(source.split(old).length, 2, 'Unknown daemon target build. Refusing to start.');
  return source.replace(old, updated);
}
export function rustClientPath(clients, path) {
  assert(['ts,ts', 'ts,rust'].includes(clients), 'Expected --clients ts,ts or ts,rust');
  if (clients === 'ts,ts') return;
  assert(path && isAbsolute(path), 'Set FELAN_TUI_RUST_CLIENT to an absolute executable path');
  const accountAgent = join(home, '.felan');
  assert(!inside(accountAgent, resolve(path)), 'Refusing account agent directory');
  const file = realpathSync(path);
  assert(!inside(accountAgent, file), 'Refusing account agent directory');
  assert(lstatSync(file).isFile(), `Not a client executable: ${file}`);
  accessSync(file, constants.X_OK);
  return file;
}
export function clientLaunch(build, runtime, binary, client = 'ts') {
  // An installed Rust client starts the daemon from its own executable. `self` leaves that launch path alone.
  if (runtime === 'rust' && binary === 'self') {
    assert.equal(client, 'rust', 'Only the Rust client can start its own daemon');
    return { argv: [build.rustClient], env: {} };
  }
  let daemon;
  if (runtime === 'rust') {
    assert(isAbsolute(safe(binary)), 'Rust daemon path must be absolute');
    daemon = safe(realpathSync(binary));
  }
  if (client === 'rust') return {
    argv: [build.rustClient],
    env: { FELAN_DAEMON_COMMAND: daemon ?? build.tsDaemon },
  };
  return {
    argv: [build.node, build.cli],
    env: daemon ? {
      NODE_OPTIONS: `--import=${join(build.directory, 'rust-daemon/register.mjs')}`,
      FELAN_TUI_RUST_DAEMON: daemon,
    } : {},
  };
}
export function stage(rustClient) {
  assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
  assert.equal(process.platform, 'darwin', 'This runner requires the macOS filesystem sandbox');
  const saved = ownedDir(join(tmp, 'felan-tui-build-'), mkdtempSync), base = saved.directory;
  try {
    const profile = join(base, 'isolated.sb');
    const denied = [home, join(tmp, `felan-${process.getuid()}-daemon-v1`)];
    writeFileSync(profile, `(version 1) (allow default) (deny file-read* file-write* ${denied.map(p => `(subpath ${JSON.stringify(p)})`).join(' ')})
(deny network-outbound (remote ip))
(allow network-outbound (remote ip "localhost:*"))
`);
    placeExecutable(process.execPath, join(base, 'node'));
    copy(join(original, 'node_modules'), join(base, 'node_modules'));
    for (const group of ['apps', 'packages']) for (const pkg of readdirSync(join(original, group))) {
      const p = join(group, pkg);
      for (const name of ['package.json', 'dist', 'node_modules']) {
        const src = join(original, p, name);
        if (existsSync(src)) copy(src, join(base, p, name));
      }
    }
    copy(join(tool, 'rust-daemon'), join(base, 'rust-daemon'));
    copyFileSync(join(tool, '../offline-environment.mjs'), join(base, 'offline-environment.mjs'));
    copyFileSync(join(tool, '../compare-slot.mjs'), join(base, 'compare-slot.mjs'));
    const node = join(base, 'node'), cli = join(base, 'apps/felan/dist/cli.js');
    const build = { ...saved, profile, node, cli };
    if (rustClient) {
      const dir = join(base, 'client');
      mkdirSync(dir);
      build.rustClient = join(dir, 'felan');
      build.tsDaemon = join(dir, 'ts-daemon.mjs');
      placeExecutable(rustClient, build.rustClient);
      copyFileSync(join(tool, 'client/stand-in.mjs'), join(dir, 'stand-in.mjs'));
      const source = readFileSync(join(tool, 'client/ts-daemon.mjs'), 'utf8');
      writeFileSync(build.tsDaemon, `#!${node}\n${source}`, { flag: 'wx', mode: 0o700 });
    }
    const file = join(base, 'apps/daemon/dist/daemon/target.js');
    let source = readFileSync(file, 'utf8');
    // The upstream coordinator ignores HOME and TMPDIR. Change its location only in the scratch build.
    source = replaceOnce(source, 'const home = canonicalRealpath(account.homedir);', 'const home = canonicalRealpath(process.env.HOME);');
    source = replaceOnce(source, 'join(temp, `felan-${account.uid}-daemon-v1`)', "join(dirname(home), 'coordinator')");
    source = replaceOnce(source, 'export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
    const allowed = ${JSON.stringify(roots)};
    const root = dirname(process.env.HOME);
    if (!allowed.includes(root) || target?.kind !== 'isolated' || target.directory !== join(root, 'rt') ||
      process.env.HOME !== join(root, 'home') || process.env.FELAN_AGENT_DIR !== join(root, 'rt', 'agent') ||
      [root, process.env.HOME, target.directory, process.env.FELAN_AGENT_DIR].some(path => realpathSync(path) !== path)) throw Error('Refusing non-fixture target');`);
    writeFileSync(file, source);
    const credentials = join(base, 'apps/felan/dist/providers/credential-storage.js');
    writeFileSync(credentials, fixtureSecretStorageSource(readFileSync(credentials, 'utf8')));
    const chrome = join(base, 'apps/felan/dist/providers/browser/chrome-devtools.js');
    writeFileSync(chrome, fixtureChromeDiscoverySource(readFileSync(chrome, 'utf8')));
    return build;
  } catch (e) { saved.remove(); throw e; }
}
export function reserve(root) {
  assert(roots.includes(root));
  return ownedDir(root, p => { mkdirSync(p, { mode: 0o700 }); return p; });
}
function seedLegacySession(agent, cwd, { id, title, prompt, transcript, timestamp = '2022-01-02T03:04:05.000Z' }) {
  const directory = join(agent, 'sessions', `--${cwd.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(directory, { recursive: true });
  if (transcript !== undefined) {
    // A complete recorded transcript from session-cases/fixtures, with the workspace in its header.
    assert(/^[a-z0-9-]+$/.test(transcript) && id === undefined && title === undefined && prompt === undefined);
    const data = readFileSync(new URL(`../../session-cases/fixtures/${transcript}.jsonl`, import.meta.url), 'utf8');
    const end = data.indexOf('\n'), header = JSON.parse(data.slice(0, end));
    assert.equal(header.cwd, '$cwd');
    const file = join(directory, `${header.timestamp.replace(/[:.]/g, '-')}_${header.id}.jsonl`);
    writeFileSync(file, JSON.stringify({ ...header, cwd }) + data.slice(end), { flag: 'wx' });
    utimesSync(file, new Date(header.timestamp), new Date(header.timestamp));
    return;
  }
  const file = join(directory, `${timestamp.replace(/[:.]/g, '-')}_${id}.jsonl`);
  const entries = [
    { type: 'session', version: 3, id, timestamp, cwd },
    { type: 'message', id: 'ab12cd34', parentId: null, timestamp, message: { role: 'user', content: [{ type: 'text', text: prompt }], timestamp: Date.parse(timestamp) } },
    ...(title ? [{ type: 'session_info', id: 'ab12cd35', parentId: 'ab12cd34', timestamp, name: title }] : []),
  ];
  writeFileSync(file, entries.map(entry => JSON.stringify(entry)).join('\n') + '\n', { flag: 'wx' });
  utimesSync(file, new Date(timestamp), new Date(timestamp));
}
export async function fixture(saved, runtime, build, scenario, binary, host, client) {
  const root = saved.directory, rt = join(root, 'rt'), agent = join(rt, 'agent'), workspace = join(root, 'work');
  const launch = clientLaunch(build, runtime, binary, client);
  const env = {
    ...offlineEnvironment(root, { path: `${build.directory}:/usr/bin:/bin` }), LANG: 'en_US.UTF-8', LC_ALL: 'en_US.UTF-8', TZ: 'UTC',
    TERM: 'xterm-256color', COLORTERM: 'truecolor', SHELL: '/bin/sh', HOME: join(root, 'home'),
    TMPDIR: join(root, 'tmp'), FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent, XDG_CONFIG_HOME: join(root, 'config'),
    XDG_CACHE_HOME: join(root, 'cache'), XDG_DATA_HOME: join(root, 'data'), XDG_RUNTIME_DIR: join(root, 'run'),
    PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_SKIP_VERSION_CHECK: '1',
    // Neither daemon may reach the OS keyring or open an application from a comparison.
    FELAN_DAEMON_FIXTURE_HOST_IO: '1',
    FELAN_COMPARE_SLOT: process.env.FELAN_COMPARE_SLOT ?? '',
    ...launch.env,
  };
  if (scenario.tools !== undefined || host.kind === 'packaged') {
    const bin = join(root, 'fake-bin');
    fixtureTools(bin, {
      ...(host.kind === 'packaged' ? { git: { script: 'exit 128' } } : {}),
      ...scenario.tools,
    });
    env.PATH = `${bin}:${env.PATH}`;
  }
  if (scenario.fakeMarkitdown) {
    env.FELAN_DEPENDENCY_INSTALLS = 'ask';
    const bin = join(root, 'fake-bin');
    if (!existsSync(bin)) {
      mkdirSync(bin, { mode: 0o700 });
      env.PATH = `${bin}:${env.PATH}`;
    }
    writeFileSync(join(bin, 'python3'), `#!/bin/sh
case "$*" in
  --version) echo 'Python 3.12.0' ;;
  '-m venv '*) mkdir -p "$3/bin"; cp -- "$0" "$3/bin/python" ;;
  '-m pip install '*) /bin/sleep 4; printf 'installed\n' > "\${0%/*}/markitdown.installed" ;;
  '-m markitdown --version') test -f "\${0%/*}/markitdown.installed" && echo 'markitdown 0.1.7' ;;
  '-m markitdown -o '*) test -f "\${0%/*}/markitdown.installed" && printf 'Felan MarkItDown PDF probe\n' > "$4" ;;
  *) exit 1 ;;
esac
`, { mode: 0o700, flag: 'wx' });
  }
  Object.values(env).forEach(safe);
  for (const p of [workspace, agent, env.HOME, env.TMPDIR, env.XDG_CONFIG_HOME, env.XDG_CACHE_HOME, env.XDG_DATA_HOME, env.XDG_RUNTIME_DIR]) {
    mkdirSync(p, { recursive: true, mode: 0o700 });
    assert.equal(realpathSync(p), p);
  }
  copyFileSync(host.file, join(agent, 'host.json'));
  const auth = scenario.fixtureCredential ? { m1: { type: 'api_key', key: 'local-fixture' } } : {};
  writeFileSync(join(agent, 'auth.json'), JSON.stringify(auth), { mode: 0o600 });
  if (scenario.fullToolDisplay === true) {
    const settings = join(rt, 'client', 'tui');
    mkdirSync(settings, { recursive: true, mode: 0o700 });
    writeFileSync(join(settings, 'settings.json'), JSON.stringify({ toolDisplay: 'full' }), { flag: 'wx' });
  }
  if (scenario.mcpFixture) {
    writeFileSync(join(agent, 'mcp.json'), JSON.stringify(mcpConfig(scenario.mcpFixture)), { flag: 'wx' });
  }
  if (scenario.memoryFixture) seedMemory(agent, workspace);
  for (const legacy of [scenario.legacy ?? []].flat()) seedLegacySession(agent, workspace, legacy);
  if (scenario.taskFixture) {
    const directory = join(agent, 'storage', 'sessions', scenario.legacy.id, 'tasks');
    mkdirSync(directory, { recursive: true, mode: 0o700 });
    const timestamp = '2022-01-02T03:04:05.000Z';
    const task = { status: 'pending', priority: 2, createdAt: timestamp, updatedAt: timestamp };
    writeFileSync(join(directory, 'state.json'), JSON.stringify({ schemaVersion: 1, revision: 2, tasks: [
      { ...task, id: 'T-AABB01', title: 'Write a violet note', description: 'Use the notebook on the shelf.', blockedBy: [] },
      { ...task, id: 'T-AABB02', title: 'Check the note', blockedBy: ['T-AABB01'] },
    ] }), { flag: 'wx' });
  }
  for (const [file, contents] of Object.entries(scenario.files ?? {})) {
    assert(!isAbsolute(file) && !file.split('/').includes('..') && inside(workspace, join(workspace, file)));
    mkdirSync(dirname(join(workspace, file)), { recursive: true });
    writeFileSync(join(workspace, file), contents, { flag: 'wx' });
  }
  const requests = [], model = await provider({ agent }, scenario.provider ?? [], requests, host.kind, scenario.titles, scenario.model);
  const modelPath = join(agent, 'models.json');
  const models = JSON.parse(readFileSync(modelPath, 'utf8'));
  if (scenario.readyBeforeSession) {
    delete models.providers.m1.apiKey;
    writeFileSync(modelPath, JSON.stringify(models));
  }
  return { ...saved, root, workspace, profile: build.profile, rt, agent, env, client: launch.argv, model, requests, port: new URL(models.providers.m1.baseUrl).port, side: ['a', 'b'][roots.indexOf(root)] };
}

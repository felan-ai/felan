import assert from 'node:assert/strict';
import { constants, copyFileSync, cpSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { userInfo } from 'node:os';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { provider } from '../session-compare/provider.mjs';

export const tool = dirname(fileURLToPath(import.meta.url));
const repo = resolve(tool, '../../..');
export const tmp = realpathSync('/tmp');
const home = userInfo().homedir;
export const roots = ['a', 'b'].map(suffix => join(tmp, `felan-tui-compare-${suffix}`));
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
function copy(src, dest) {
  cpSync(src, dest, { recursive: true, verbatimSymlinks: true, mode: constants.COPYFILE_FICLONE,
    filter(path) {
      if (lstatSync(path).isSymbolicLink()) {
        const link = readlinkSync(path);
        assert(!isAbsolute(link) && inside(repo, resolve(dirname(path), link)), 'Build contains an external link');
      }
      return true;
    } });
}
function replaceOnce(source, old, updated) {
  assert.equal(source.split(old).length, 2, 'Unknown daemon target build. Refusing to start.');
  return source.replace(old, updated);
}
export function stage() {
  assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
  assert.equal(process.platform, 'darwin', 'This runner requires the macOS filesystem sandbox');
  const saved = ownedDir(join(tmp, 'felan-tui-build-'), mkdtempSync), base = saved.directory;
  try {
    const profile = join(base, 'isolated.sb');
    const denied = [home, join(tmp, `felan-${process.getuid()}-daemon-v1`)];
    // Until the Rust binary stops reading the checkout it was compiled in, FELAN_TUI_ALLOW_CHECKOUT_READ=1 lets the
    // sandboxed processes read the worktree. Nothing else under the account home becomes readable.
    const ancestors = [];
    for (let d = dirname(repo); d.startsWith(home); d = dirname(d)) ancestors.push(d);
    const checkout = process.env.FELAN_TUI_ALLOW_CHECKOUT_READ === '1'
      ? ` (allow file-read* (subpath ${JSON.stringify(repo)})) ${ancestors.map(d => `(allow file-read-metadata (literal ${JSON.stringify(d)}))`).join(' ')}` : '';
    writeFileSync(profile, `(version 1) (allow default) (deny file-read* file-write* ${denied.map(p => `(subpath ${JSON.stringify(p)})`).join(' ')})${checkout}`);
    copyFileSync(process.execPath, join(base, 'node'), constants.COPYFILE_FICLONE);
    copy(join(repo, 'node_modules'), join(base, 'node_modules'));
    for (const group of ['apps', 'packages']) for (const pkg of readdirSync(join(repo, group))) {
      const p = join(group, pkg);
      for (const name of ['package.json', 'dist', 'node_modules']) {
        const src = join(repo, p, name);
        if (existsSync(src)) copy(src, join(base, p, name));
      }
    }
    copy(join(tool, 'rust-daemon'), join(base, 'rust-daemon'));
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
    return { ...saved, profile, node: join(base, 'node'), cli: join(base, 'apps/felan/dist/cli.js') };
  } catch (e) { saved.remove(); throw e; }
}
export function reserve(root) {
  assert(roots.includes(root));
  return ownedDir(root, p => { mkdirSync(p, { mode: 0o700 }); return p; });
}
export async function fixture(saved, runtime, build, scenario, binary) {
  const root = saved.directory, rt = join(root, 'rt'), agent = join(rt, 'agent'), workspace = join(root, 'work');
  const env = {
    PATH: `${build.directory}:/usr/bin:/bin`, LANG: 'en_US.UTF-8', LC_ALL: 'en_US.UTF-8', TZ: 'UTC',
    TERM: 'xterm-256color', COLORTERM: 'truecolor', SHELL: '/bin/sh', HOME: join(root, 'home'),
    TMPDIR: join(root, 'tmp'), FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent, XDG_CONFIG_HOME: join(root, 'config'),
    XDG_CACHE_HOME: join(root, 'cache'), XDG_DATA_HOME: join(root, 'data'), XDG_RUNTIME_DIR: join(root, 'run'),
    PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_SKIP_VERSION_CHECK: '1',
  };
  if (runtime === 'rust') {
    env.NODE_OPTIONS = `--import=${join(build.directory, 'rust-daemon/register.mjs')}`;
    assert(isAbsolute(safe(binary)), 'Rust daemon path must be absolute');
    env.FELAN_TUI_RUST_DAEMON = safe(realpathSync(binary));
  }
  Object.values(env).forEach(safe);
  for (const p of [workspace, agent, env.HOME, env.TMPDIR, env.XDG_CONFIG_HOME, env.XDG_CACHE_HOME, env.XDG_DATA_HOME, env.XDG_RUNTIME_DIR]) {
    mkdirSync(p, { recursive: true, mode: 0o700 });
    assert.equal(realpathSync(p), p);
  }
  copyFileSync(resolve(tool, '../../session-cases/host.m1.json'), join(agent, 'host.json'));
  writeFileSync(join(agent, 'auth.json'), '{}', { mode: 0o600 });
  for (const [file, contents] of Object.entries(scenario.files ?? {})) {
    assert(!isAbsolute(file) && !file.split('/').includes('..') && inside(workspace, join(workspace, file)));
    mkdirSync(dirname(join(workspace, file)), { recursive: true });
    writeFileSync(join(workspace, file), contents, { flag: 'wx' });
  }
  const requests = [], model = await provider({ agent }, scenario.provider ?? [], requests);
  return { ...saved, root, workspace, profile: build.profile, rt, agent, env, model, requests, port: new URL(JSON.parse(readFileSync(join(agent, 'models.json'))).providers.m1.baseUrl).port, side: basename(root).at(-1) };
}

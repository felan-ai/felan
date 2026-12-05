#!/usr/bin/env node
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { userInfo } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const [mode, input, ...artifacts] = process.argv.slice(2);
assert((mode === 'record' && artifacts.length === 0) || (mode === 'install' && artifacts.length === 2),
  'Usage: smoke.mjs record <TypeScript CLI> | smoke.mjs install <recording> <main.tgz> <platform.tgz>');
assert.equal(process.version, 'v22.23.4', 'Use Node 22.23.4 for the release proof.');
const work = realpathSync(mkdtempSync('/tmp/felan-npm.'));
const runtime = join(work, 'isolated');
const env = {
  PATH: process.env.PATH,
  HOME: join(work, 'home'),
  TMPDIR: join(work, 'tmp'),
  FELAN_AGENT_DIR: join(runtime, 'agent'),
  PI_CODING_AGENT_DIR: join(runtime, 'agent'),
  XDG_CONFIG_HOME: join(work, 'config'),
  XDG_CACHE_HOME: join(work, 'cache'),
  XDG_DATA_HOME: join(work, 'data'),
  XDG_RUNTIME_DIR: join(work, 'run'),
  FELAN_DAEMON_FIXTURE_HOST_IO: '1',
  FELAN_SKIP_VERSION_CHECK: '1',
  PI_OFFLINE: '1',
  NO_COLOR: '1',
  CI: '1',
  LANG: 'en_US.UTF-8',
};

function run(command, args) {
  const result = spawnSync(command, args, { env, cwd: work, encoding: 'utf8', timeout: 30_000 });
  if (result.error) throw result.error;
  assert.equal(result.signal, null, `${command}: ${result.stderr}`);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

try {
  for (const [key, dir] of Object.entries(env)) {
    if (key !== 'PATH' && dir.startsWith(`${work}/`)) mkdirSync(dir, { recursive: true, mode: 0o700 });
  }
  let command;
  if (mode === 'record') {
    assert.equal(process.platform, 'darwin', 'Record under the macOS network sandbox.');
    env.FELAN_SMOKE_RUNTIME = runtime;
    command = [process.execPath, '--import', fileURLToPath(new URL('./reference-hook.mjs', import.meta.url)), realpathSync(input)];
  } else {
    const prefix = join(work, 'prefix');
    const install = run('npm', [
      'install', '--global', '--prefix', prefix, '--offline', '--ignore-scripts', '--no-audit', '--no-fund',
      '--userconfig', join(work, 'user.npmrc'), '--globalconfig', join(work, 'global.npmrc'),
      '--registry=http://127.0.0.1:9',
      '--cache', join(work, 'npm-cache'), ...artifacts.map((file) => realpathSync(file)),
    ]);
    assert.equal(install.status, 0, install.stderr);
    const modules = join(prefix, 'lib/node_modules/@felan-ai');
    const name = 'felan-rust';
    const platform = `${name}-${process.platform}-${process.arch}`;
    const manifest = (packageName) => JSON.parse(readFileSync(join(modules, packageName, 'package.json'), 'utf8'));
    assert.equal(manifest(name).optionalDependencies[`@felan-ai/${platform}`], manifest(platform).version);
    command = [join(prefix, 'bin/felan')];
  }
  if (process.platform === 'darwin') {
    const localDir = (dir) => JSON.stringify(join(userInfo().homedir, dir));
    const policy = `(version 1) (allow default)
      (deny file-read* file-write* (subpath ${localDir('.felan')}) (subpath ${localDir('.pi')}))
      (deny file-read-data (regex #"(^|/)\\.env($|\\.)"))
      (deny network-outbound)
      (allow network-outbound (remote unix-socket (path ${JSON.stringify(join(runtime, 'runtime/ipc.sock'))})))`;
    command = ['/usr/bin/sandbox-exec', '-p', policy, ...command];
  }
  const cases = {
    version: ['--daemon-runtime', runtime, '--version'],
    help: ['--daemon-runtime', runtime, '--help'],
    'absent daemon status': ['daemon', 'status', '--json', '--daemon-runtime', runtime],
  };
  const captures = Object.fromEntries(Object.entries(cases).map(([name, args]) => {
    const result = run(command[0], [...command.slice(1), ...args]);
    assert.equal(result.status, 0, `${name}: ${result.stderr}\n${result.stdout}`);
    return [name, { ...result, stdout: result.stdout.replaceAll(runtime, '<runtime>') }];
  }));
  if (mode === 'record') {
    writeFileSync(new URL('./reference.json', import.meta.url), `${JSON.stringify(captures, null, 2)}\n`);
    console.log(`Recorded ${Object.keys(captures).length} cases.`);
  } else {
    const reference = JSON.parse(readFileSync(input, 'utf8'));
    for (const [name, capture] of Object.entries(captures)) {
      assert.deepEqual(capture, reference[name], name);
      console.log(`Matched: ${name}`);
    }
  }
} finally {
  rmSync(work, { recursive: true, force: true });
}

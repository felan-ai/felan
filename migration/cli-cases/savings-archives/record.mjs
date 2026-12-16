import { offlineEnvironment } from '../../tools/offline-environment.mjs';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const [mode, flag, client, ...rest] = process.argv.slice(2);
assert(['record', 'compare'].includes(mode) && rest.length === 0 && (!flag || mode === 'compare' && flag === '--client-cmd' && client));
const original = fileURLToPath(new URL('../../../original/apps/felan/dist/cli.js', import.meta.url));
const { files, day } = JSON.parse(readFileSync(new URL('../../../crates/felan-daemon/cases/savings/reference.json', import.meta.url), 'utf8'));
const output = new URL('./reference.json', import.meta.url);
const tests = [
  ['savings-json-archives', ['--format', 'json']],
  ['savings-json-archives-daily', ['--format', 'json', '--daily']],
];
assert(new Date().toISOString().slice(0, 10) > day, 'Run the daily case after the fixture day.');

function capture() {
  const scratch = realpathSync(mkdtempSync('/tmp/felan-savings-cli-'));
  try {
    const env = { ...offlineEnvironment(scratch), TZ: 'UTC', LANG: 'en_US.UTF-8', PI_OFFLINE: '1', FELAN_SKIP_VERSION_CHECK: '1' };
    for (const [name, dir] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'run/agent', PI_CODING_AGENT_DIR: 'run/agent', TMPDIR: 'tmp',
      XDG_RUNTIME_DIR: 'run', XDG_CONFIG_HOME: 'config', XDG_CACHE_HOME: 'cache', XDG_DATA_HOME: 'data' })) {
      env[name] = join(scratch, dir);
      mkdirSync(env[name], { recursive: true });
    }
    const path = join(env.FELAN_AGENT_DIR, 'storage/agent/savings/v1');
    for (const [file, bytes] of Object.entries(files)) {
      const target = join(path, file);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, bytes);
    }
    const cwd = join(scratch, 'work');
    mkdirSync(cwd);
    const profile = `(version 1)(allow default)(deny network*)(deny file-read* (subpath ${JSON.stringify(join(process.env.HOME, '.felan'))}))(deny file-write*)(allow file-write* (subpath ${JSON.stringify(scratch)}))`;
    const executable = client ? [resolve(client)] : [process.execPath, original];
    return tests.map(([name, options]) => {
      const args = ['savings', ...options];
      const child = spawnSync('/usr/bin/sandbox-exec', ['-p', profile, ...executable, ...args], { cwd, env, encoding: 'utf8' });
      assert.ifError(child.error);
      assert.equal(child.signal, null);
      assert.equal(child.status, 0, child.stderr);
      return { name, args, stdout: child.stdout, stderr: child.stderr, code: child.status };
    });
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

const actual = capture();
if (mode === 'record') {
  assert.deepEqual(actual, capture());
  writeFileSync(output, JSON.stringify(actual, null, 2) + '\n', { flag: 'wx' });
} else {
  assert.deepEqual(actual, JSON.parse(readFileSync(output, 'utf8')));
}
console.log(`2 CLI savings cases ${mode === 'record' ? 'recorded twice' : 'matched'}.`);

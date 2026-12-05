import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';

const main = '@felan-ai/felan-rust';
const platform = `${main}-${process.platform}-${process.arch}`;
const supported = ['darwin', 'linux'].includes(process.platform) && ['arm64', 'x64'].includes(process.arch);

function fixture(t, options = {}) {
  const root = mkdtempSync('/tmp/felan-launcher.');
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const launcher = join(root, 'launcher.cjs');
  copyFileSync(new URL('./launcher.cjs', import.meta.url), launcher);
  writeFileSync(join(root, 'package.json'), JSON.stringify({
    name: main, version: '0.41.1', optionalDependencies: options.unsupported ? {} : { [platform]: '0.41.1' },
  }));
  if (!options.missing) {
    const pkg = join(root, 'node_modules', platform);
    mkdirSync(join(pkg, 'bin'), { recursive: true });
    writeFileSync(join(pkg, 'package.json'), JSON.stringify({ version: options.version ?? '0.41.1' }));
    writeFileSync(join(pkg, 'bin/felan'), '#!/bin/sh\nprintf "%s\\n" "$$" "$1" "$2" "$EXAMPLE"\nexit 19\n', { mode: 0o755 });
  }
  return [launcher, { HOME: root, PATH: '/usr/bin:/bin', EXAMPLE: 'env passed' }];
}

test('launcher keeps its PID, forwards arguments and environment, and returns the binary exit code', { skip: !supported }, async (t) => {
  const [launcher, env] = fixture(t);
  const child = spawn(process.execPath, [launcher, 'two words', 'é'], { env });
  let stdout = '';
  child.stdout.setEncoding('utf8').on('data', (data) => { stdout += data; });
  assert.deepEqual(await once(child, 'close'), [19, null]);
  assert.equal(stdout, `${child.pid}\ntwo words\né\nenv passed\n`);
});

for (const [description, options, pattern] of [
  ['unsupported target', { unsupported: true }, /does not ship a binary/],
  ['omitted optional dependency', { missing: true }, /optional dependencies enabled/],
  ['mismatched platform version', { version: '0.40.0' }, /must match @felan-ai\/felan-rust@0\.41\.1/],
]) {
  test(`launcher reports ${description}`, { skip: !supported }, (t) => {
    const [launcher, env] = fixture(t, options);
    const result = spawnSync(process.execPath, [launcher], { env, encoding: 'utf8' });
    assert.equal(result.status, 1);
    assert.match(result.stderr, pattern);
    assert.equal(result.stdout, '');
  });
}

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = mkdtempSync('/tmp/felan-start-failure-');
try {
  for (const dir of ['home', 'rt/agent', 'bin', 'tmp']) mkdirSync(join(root, dir), { recursive: true, mode: 0o700 });
  for (const tool of ['claude', 'agy']) writeFileSync(join(root, 'bin', tool), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
  const directory = join(root, 'rt');
  const target = JSON.stringify({ kind: 'isolated', directory, namespaceId: 'start-failure', storeRoots: [directory] });
  const cases = [];
  for (const [name, content] of [['missing', null], ['malformed', '{']]) {
    const host = join(root, `${name}.json`);
    if (content !== null) writeFileSync(host, content);
    const result = spawnSync(process.execPath, [fileURLToPath(new URL('../../../original/apps/felan/dist/daemon-host.js', import.meta.url)), target, '--foreground', '--host-config', host], {
      env: { HOME: join(root, 'home'), FELAN_AGENT_DIR: join(directory, 'agent'), TMPDIR: join(root, 'tmp'), PATH: `${join(root, 'bin')}:/usr/bin:/bin`, FELAN_DEPENDENCY_INSTALLS: 'deny', PI_OFFLINE: '1', FELAN_DAEMON_FIXTURE_HOST_IO: '1' },
      encoding: 'utf8', timeout: 20_000,
    });
    assert.ifError(result.error);
    assert.equal(result.signal, null);
    cases.push({ name, content, status: result.status, stdout: result.stdout, stderr: result.stderr });
  }
  const file = new URL('start-failure.json', import.meta.url);
  const text = JSON.stringify(cases, null, 2) + '\n';
  if (process.argv.includes('--write')) writeFileSync(file, text);
  else assert.equal(readFileSync(file, 'utf8'), text);
  console.log(`${cases.length} startup failures recorded and checked`);
} finally {
  rmSync(root, { recursive: true, force: true });
}

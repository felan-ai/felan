import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

assert.equal(process.version, 'v22.23.4');
const dir = mkdtempSync('/tmp/cc-record-');
try {
  for (const cli of ['claude', 'agy']) writeFileSync(join(dir, cli), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
  const env = { HOME: dir, TMPDIR: dir, FELAN_AGENT_DIR: dir, PATH: dir, FELAN_DEPENDENCY_INSTALLS: 'deny', LANG: 'en_US.UTF-8', TZ: 'UTC' };
  const args = process.argv.slice(2);
  function record(name, flags = args) {
    const child = spawnSync(process.execPath, [fileURLToPath(new URL(`${name}.mjs`, import.meta.url)), ...flags],
      { stdio: 'inherit', env, timeout: 45_000 });
    if (child.error) throw child.error;
    assert.equal(child.status, 0, name);
  }
  for (const name of ['config-record', 'provider-record', 'prompts', 'detect', 'query', 'mcp', 'activation', 'provider-cli', 'transcript', 'logging',
    'auth', 'streams', 'recovery', 'live', 'races', 'helper-cases', 'queue']) {
    record(name);
    if (name === 'logging' && args.includes('--write')) record(name, args.filter(arg => arg !== '--write'));
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}

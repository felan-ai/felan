import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

assert.equal(process.version, 'v22.23.4');
const dir = mkdtempSync('/tmp/cc-record-');
try {
  for (const cli of ['claude', 'agy']) writeFileSync(join(dir, cli), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
  const env = { HOME: dir, TMPDIR: dir, FELAN_AGENT_DIR: dir, PATH: dir, FELAN_DEPENDENCY_INSTALLS: 'deny' };
  for (const name of ['detect', 'query', 'mcp', 'activation', 'provider-cli', 'transcript']) {
    const child = spawnSync(process.execPath, [fileURLToPath(new URL(`${name}.mjs`, import.meta.url)), ...process.argv.slice(2)],
      { stdio: 'inherit', env, timeout: 45_000 });
    if (child.error) throw child.error;
    assert.equal(child.status, 0, name);
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}

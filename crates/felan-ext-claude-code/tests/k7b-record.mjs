import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

assert.equal(process.version, 'v22.23.4');
assert.match(process.env.FELAN_COMPARE_SLOT ?? '', /^[1-9]$/);
const root = mkdtempSync('/tmp/cc-k7b-record-');
try {
  const reference = join(root, 'reference');
  const write = process.argv.includes('--write');
  const flags = write ? ['--write', `--reference=${reference}`] : [];
  const result = spawnSync(process.execPath, [fileURLToPath(new URL('../../../migration/session-cases/scenarios-k7b/claude-code.mjs', import.meta.url)), ...flags], { stdio: 'inherit', timeout: 120_000 });
  assert.ifError(result.error);
  assert.equal(result.status, 0);
  if (write) writeFileSync(new URL('cli-k7b-capture.json', import.meta.url), readFileSync(join(reference, 'capture.json'), 'utf8'));
} finally {
  rmSync(root, { recursive: true, force: true });
}

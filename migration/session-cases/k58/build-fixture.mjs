import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';

assert.equal(process.env.FELAN_COMPARE_SLOT, '8', 'Export FELAN_COMPARE_SLOT=8');
assert(process.env.CARGO_TARGET_DIR, 'Set your private CARGO_TARGET_DIR');
const cargo = process.env.CARGO ?? '/opt/homebrew/bin/cargo';
const built = spawnSync(cargo, ['build', '--locked', '--release', '-p', 'felan-daemon', '--example', 'k58_voice_fixture', '--message-format=json'], { encoding: 'utf8', maxBuffer: 8 * 1024 * 1024 });
process.stderr.write(built.stderr ?? '');
assert.equal(built.status, 0, 'Build the fixture dependencies first');
const libraries = new Map();
const directories = new Set();
for (const line of built.stdout.split('\n').filter(Boolean)) {
  const artifact = JSON.parse(line);
  if (artifact.reason !== 'compiler-artifact') continue;
  const library = artifact.filenames.find(path => /\.(rlib|dylib)$/.test(path));
  for (const path of artifact.filenames) directories.add(dirname(path));
  if (library) libraries.set(artifact.target.name, library);
}
const root = mkdtempSync('/tmp/felan-k58b-fixture-build-');
try {
  const original = readFileSync('crates/felan-daemon/examples/k58_voice_fixture.rs', 'utf8');
  assert(original.includes('starts_with("felan-k58-slot7-")'));
  assert(original.includes('!= Ok("7")'));
  const source = original.replace('starts_with("felan-k58-slot7-")', 'starts_with("felan-k58-slot8-")').replace('!= Ok("7")', '!= Ok("8")');
  const path = join(root, 'fixture.rs');
  writeFileSync(path, source);
  const output = resolve(process.env.CARGO_TARGET_DIR, 'release/examples/k58b_voice_fixture');
  const args = ['--crate-name', 'k58b_voice_fixture', '--edition=2024', path, '-C', 'opt-level=3', '-C', 'debuginfo=0', '-L', `dependency=${resolve(process.env.CARGO_TARGET_DIR, 'release/deps')}`, '-o', output];
  for (const directory of directories) args.push('-L', `dependency=${directory}`);
  for (const name of ['async_trait', 'base64', 'felan_auth', 'felan_daemon', 'felan_extension', 'felan_models', 'serde_json', 'tokio', 'reqwest', 'felan_json', 'felan_tls', 'felan_catalog', 'url']) {
    assert(libraries.has(name), `Missing compiled dependency ${name}`);
    args.push('--extern', `${name}=${libraries.get(name)}`);
  }
  const compiled = spawnSync('/opt/homebrew/bin/rustc', args, { stdio: 'inherit' });
  assert.equal(compiled.status, 0);
  console.log(output);
} finally { rmSync(root, { recursive: true, force: true }); }

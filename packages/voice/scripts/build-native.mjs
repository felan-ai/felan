import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, mkdirSync, renameSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { nativeNotices } from './native-notices.mjs';

const targets = new Map([
  ['aarch64-apple-darwin', 'darwin-arm64'],
  ['x86_64-apple-darwin', 'darwin-x64'],
  ['aarch64-unknown-linux-gnu', 'linux-arm64'],
  ['x86_64-unknown-linux-gnu', 'linux-x64'],
  ['aarch64-pc-windows-msvc', 'win32-arm64'],
  ['x86_64-pc-windows-msvc', 'win32-x64'],
]);
const native = resolve(import.meta.dirname, '..', 'native');

function cargo(args) {
  const result = spawnSync('cargo', args, {
    cwd: native, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  return result;
}

const target = process.env.RUST_TARGET?.trim() || process.env.CARGO_BUILD_TARGET?.trim()
  || /^host: (.+)$/mu.exec(cargo(['-vV']).stdout)?.[1];
const platform = targets.get(target);
if (!platform) throw new Error(`Unsupported @felan-ai/voice Rust target: ${target ?? 'unknown'}`);

const build = cargo(['build', '--release', '--locked', '--target', target, '--message-format=json-render-diagnostics']);
const manifests = new Map();
let binary;
for (const line of build.stdout.trim().split(/\r?\n/u)) {
  if (!line) continue;
  const event = JSON.parse(line);
  if (event.reason === 'compiler-message') process.stderr.write(event.message.rendered ?? '');
  if (event.reason !== 'compiler-artifact') continue;
  if (event.target.name === 'felan-voice-helper' && event.executable) binary = event.executable;
  else manifests.set(event.package_id, event.manifest_path);
}
if (build.status !== 0) process.exit(build.status ?? 1);
if (!binary) throw new Error('Cargo did not report a felan-voice-helper executable');

const destination = resolve(dirname(native), 'bin', platform);
const filename = platform.startsWith('win32-') ? 'felan-voice-helper.exe' : 'felan-voice-helper';
const notices = nativeNotices(manifests);
mkdirSync(destination, { recursive: true });
writeFileSync(join(destination, 'THIRD-PARTY-LICENSES.txt'), notices);
// macOS caches a binary's code signature per inode, so overwriting a helper in
// place gets every later launch killed. Rename a fresh copy into place instead.
const staged = join(destination, `${filename}.tmp`);
copyFileSync(binary, staged);
if (!platform.startsWith('win32-')) chmodSync(staged, 0o755);
renameSync(staged, join(destination, filename));
console.log(`Wrote ${join(destination, filename)}`);

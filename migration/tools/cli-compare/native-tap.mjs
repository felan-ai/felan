import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, truncateSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export function buildTap(root) {
  const output = join(root, 'native-tap.dylib');
  const source = fileURLToPath(new URL('./native-tap.c', import.meta.url));
  execFileSync('/usr/bin/clang', ['-dynamiclib', '-std=c17', '-D_DARWIN_C_SOURCE', '-Wall', '-Wextra', '-Werror', '-O2', source, '-o', output]);
  return output;
}

export function readTap(file) {
  if (!existsSync(file)) return '';
  const data = readFileSync(file), pending = new Map(), frames = [];
  for (let at = 0; at < data.length;) {
    assert(at + 12 <= data.length, 'Incomplete native IPC capture header');
    const id = `${data.readUInt32LE(at)}:${data.readUInt32LE(at + 4)}`;
    const length = data.readUInt32LE(at + 8);
    at += 12;
    assert(length > 0 && at + length <= data.length, 'Incomplete native IPC capture bytes');
    const chunk = data.subarray(at, at + length);
    const prior = pending.get(id);
    const bytes = prior?.length ? Buffer.concat([prior, chunk]) : chunk;
    let offset = 0, end;
    while ((end = bytes.indexOf(10, offset)) >= 0) {
      const frame = bytes.subarray(offset, end).toString('utf8');
      frames.push(`{"connection":${JSON.stringify(id)},"frame":${frame}}\n`);
      offset = end + 1;
    }
    pending.set(id, bytes.subarray(offset));
    at += length;
  }
  for (const remainder of pending.values()) assert.equal(remainder.length, 0, 'Incomplete native IPC frame');
  truncateSync(file);
  return frames.join('');
}

import { readFileSync, renameSync, writeFileSync } from 'node:fs';
import { getHeapStatistics } from 'node:v8';

const path = process.env.FELAN_MEMORY_PROBE;
let lastTag;
setInterval(() => {
  let tag;
  try { tag = readFileSync(path, 'utf8'); }
  catch (error) { if (error.code !== 'ENOENT') throw error; }
  if (!tag || tag === lastTag) return;
  lastTag = tag;
  const before = getHeapStatistics();
  if (process.env.FELAN_MEMORY_GC === '1') {
    globalThis.gc();
    globalThis.gc();
  }
  const after = getHeapStatistics();
  writeFileSync(`${path}.v8.tmp`, JSON.stringify({ tag, before, after }));
  renameSync(`${path}.v8.tmp`, `${path}.v8`);
}, 40).unref();

import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { capture } from '../tools/session-compare/capture.mjs';
import { differences } from '../tools/session-compare/normalize.mjs';

const root = dirname(fileURLToPath(import.meta.url));
const catalog = readdirSync(join(root, 'scenarios-k4'))
  .filter(name => /^acp-strict-.*\.json$/.test(name)).map(name => name.slice(0, -5)).sort();
const selected = process.argv.slice(2);
for (const id of selected) assert(catalog.includes(id), `Unknown policy scenario: ${id}`);
for (const id of new Set(selected.length ? selected : catalog)) {
  const directory = join(root, 'reference-k4', id);
  assert(!existsSync(directory), `Reference already exists: ${id}`);
  const first = await capture(id, undefined, 'k4');
  const second = await capture(id, undefined, 'k4');
  assert.deepEqual(differences(first, second), [], `TypeScript disagrees with itself: ${id}`);
  mkdirSync(directory);
  for (const [name, content] of Object.entries(first)) {
    const path = join(directory, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, content, { flag: 'wx' });
  }
  console.log(`${id} verified twice`);
}

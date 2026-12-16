// Finds a package that the original has installed, through the package of the original that depends on it.
import { realpathSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const original = fileURLToPath(new URL('../../../original/', import.meta.url));

// Pi's model package is the one that depends on `ws`, so this is the version the original runs. A path into the
// package store with a version in it breaks, or finds a stale copy, when the original moves to another commit.
export function wsModuleUrl() {
  const manifest = realpathSync(join(original, 'packages/agent-core/node_modules/@earendil-works/pi-ai/package.json'));
  return pathToFileURL(join(dirname(createRequire(manifest).resolve('ws')), 'wrapper.mjs')).href;
}

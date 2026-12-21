import { readdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, it } from 'vitest';

it('keeps the call engine and session tools free of Node and host adapters', async () => {
  for (const directory of ['engine', 'sessions']) {
    const root = fileURLToPath(new URL(`../src/${directory}/`, import.meta.url));
    for (const entry of await readdir(root, { recursive: true })) {
      if (!entry.endsWith('.ts')) continue;
      const source = await readFile(join(root, entry), 'utf8');
      expect(source, `${directory}/${entry}`).not.toMatch(/['"]node:|['"]\.\.\/(?:runtime|media|client)(?:\/|['"])|\bBuffer\b|\bprocess\s*\./u);
    }
  }
});

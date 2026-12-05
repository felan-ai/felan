import { access, readFile } from 'node:fs/promises';
import { expect, it } from 'vitest';

it('publishes the Antigravity extension without runtime dependencies', async () => {
  const manifest = JSON.parse(await readFile(new URL('../package.json', import.meta.url), 'utf8'));
  expect(manifest).toMatchObject({
    name: '@felan-ai/ext-antigravity',
    version: '0.1.0',
    type: 'module',
    license: 'MIT',
    peerDependencies: { '@felan-ai/agent-core': '^0.18.0' },
    devDependencies: { '@felan-ai/agent-core': 'workspace:*' },
  });
  expect(manifest.dependencies).toBeUndefined();
  expect(manifest.optionalDependencies).toBeUndefined();
  expect(manifest.exports).toEqual({ '.': { types: './dist/index.d.ts', import: './dist/index.js' } });
  expect(await readFile(new URL('../LICENSE', import.meta.url), 'utf8')).toContain('MIT License');
  const notice = await readFile(new URL('../NOTICE', import.meta.url), 'utf8');
  expect(notice).toContain('original Felan code');
  expect(notice).toContain('@juanbenjumea/pi-agy');
  expect(notice).toContain('No source code from');
  expect(notice).toContain('not affiliated with or endorsed by Google');
});

it('loads the built Antigravity entry point', async () => {
  const extension = await import('@felan-ai/ext-antigravity');
  expect(extension.default).toBeTypeOf('function');
  await access(new URL('../dist/index.d.ts', import.meta.url));
});

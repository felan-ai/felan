import { resolve } from 'node:path';
import { defineConfig } from 'vitest/config';

export default defineConfig({
  root: resolve(import.meta.dirname, '../..'),
  test: {
    include: ['apps/daemon/test/**/*.integration.test.ts', 'apps/felan/test/daemon-workspace.integration.test.ts'],
  },
});

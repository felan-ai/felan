import { configDefaults, defineConfig } from 'vitest/config';

export default defineConfig({
  test: { exclude: [...configDefaults.exclude, '**/native/**', '**/*.perf.test.ts'], testTimeout: 10_000 },
});

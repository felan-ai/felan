import { registerHooks } from 'node:module';
import { writeFileSync } from 'node:fs';

// TypeScript does not export the schemas for individual request and continuation rows.
registerHooks({
  load(url, context, next) {
    const result = next(url, context);
    const exports = url.endsWith('/daemon/control-state.js')
      ? ['ROW_SCHEMAS']
      : url.endsWith('/daemon/run-hold.js')
      ? ['ContinueRecordSchema']
      : [];
    return exports.length ? { ...result, source: `${result.source}\nexport {${exports.join(',')}};` } : result;
  },
});
const { ROW_SCHEMAS } = await import('../../../original/apps/daemon/dist/daemon/control-state.js');
const { ContinueRecordSchema } = await import('../../../original/apps/daemon/dist/daemon/run-hold.js');
const { interactions, ...rows } = ROW_SCHEMAS;
writeFileSync(
  new URL('../src/schema/rows.json', import.meta.url),
  JSON.stringify({ ...rows, held: ContinueRecordSchema }, null, 2) + '\n',
);

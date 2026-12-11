import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { dirname } from 'node:path';

const root = process.env.FELAN_POWERLINE_FIXTURE_ROOT;
assert.equal(dirname(root), realpathSync('/tmp'));
assert.match(root.split('/').at(-1), /^k44-case\.[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]$/);
const tools = [new URL('../../tools/session-compare/isolation.mjs', import.meta.url).href,
  new URL('../../tools/session-compare/isolated-target.mjs', import.meta.url).href];
registerHooks({
  load(url, context, next) {
    const result = next(url, context);
    if (!tools.includes(url)) return result;
    const source = Buffer.from(result.source).toString();
    const fixed = "join(realpathSync('/tmp'), 'felan-session-compare-m1')";
    assert.equal(source.split(fixed).length, 2, 'The fixture isolation root changed. Refusing to start.');
    return { ...result, source: source.replace(fixed, JSON.stringify(root)) };
  },
});

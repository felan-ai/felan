import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { dirname } from 'node:path';

const root = process.env.FELAN_POWERLINE_FIXTURE_ROOT;
assert.equal(dirname(root), realpathSync('/tmp'));
assert.match(root.split('/').at(-1), /^k49-case\.[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]$/);
const tools = [new URL('../../tools/session-compare/isolation.mjs', import.meta.url).href,
  new URL('../../tools/session-compare/isolated-target.mjs', import.meta.url).href];
const gate = process.env.FELAN_POWERLINE_BUSY_GATE === '1';
const runtime = new URL('../../../original/packages/ext-powerline/dist/runtime.js', import.meta.url).href;
const generic = new URL('../../../original/packages/ext-powerline/dist/generic.js', import.meta.url).href;
const settled = Symbol.for('fixture.powerline.subscription');
if (gate) globalThis[settled] = Promise.withResolvers();

registerHooks({
  load(url, context, next) {
    const result = next(url, context);
    if (gate && (url === runtime || url === generic)) {
      const source = Buffer.from(result.source).toString();
      const ref = `globalThis[Symbol.for(${JSON.stringify(Symbol.keyFor(settled))})]`;
      const [old, replacement] = url === runtime ? [
        'track(subscription.refresh(context.model, { force }));',
        `{ const refresh = subscription.refresh(context.model, { force }); ${ref}.resolve(refresh); track(refresh); }`,
      ] : [
        'await publishStatuses(next.snapshot);',
        `{ await publishStatuses(next.snapshot); await ${ref}.promise; }`,
      ];
      assert.equal(source.split(old).length, 2, 'The fixture publication boundary changed. Refusing to start.');
      return { ...result, source: source.replace(old, replacement) };
    }
    if (!tools.includes(url)) return result;
    const source = Buffer.from(result.source).toString();
    const fixed = "join(realpathSync('/tmp'), sessionFixtureName())";
    assert.equal(source.split(fixed).length, 2, 'The fixture isolation root changed. Refusing to start.');
    let isolated = source.replace(fixed, JSON.stringify(root));
    if (url === tools[0]) {
      const spawn = 'spawn(bin, args, ';
      assert.equal(source.split(spawn).length, 2, 'The fixture launcher changed. Refusing to start.');
      const localOnly = '(version 1) (allow default) (deny network-outbound (remote ip "*:*")) (allow network-outbound (remote ip "localhost:*"))';
      isolated = isolated.replace(spawn, `spawn('/usr/bin/sandbox-exec', ['-p', ${JSON.stringify(localOnly)}, bin, ...args], `);
    }
    return { ...result, source: isolated };
  },
});

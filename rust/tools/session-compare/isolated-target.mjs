import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { join } from 'node:path';

const target = new URL('../../../apps/daemon/dist/daemon/target.js', import.meta.url).href;
const root = join(realpathSync('/tmp'), 'felan-session-compare-m1');
registerHooks({
  load(url, context, next) {
    const result = next(url, context);
    if (url !== target) return result;
    let source = Buffer.from(result.source).toString();
    function replace(old, updated) {
      assert.equal(source.split(old).length, 2, 'Unknown daemon target build. Refusing to start.');
      source = source.replace(old, updated);
    }
    replace('const home = canonicalRealpath(account.homedir);', `const home = canonicalRealpath(${JSON.stringify(join(root, 'home'))});`);
    replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(join(root, 'coordinator')));
    replace('export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
      if (target?.kind !== 'isolated' || target.directory !== ${JSON.stringify(join(root, 'rt'))} || realpathSync(target.directory) !== target.directory) throw Error('Refusing non-fixture target');`);
    return { ...result, source };
  },
});

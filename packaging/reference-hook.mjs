import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { basename, dirname, join } from 'node:path';
import { pathToFileURL } from 'node:url';

const runtime = process.env.FELAN_SMOKE_RUNTIME;
const root = dirname(runtime);
assert.equal(dirname(root), realpathSync('/tmp'));
assert.match(basename(root), /^felan-npm\.[a-zA-Z0-9]+$/);
assert.equal(runtime, join(root, 'isolated'));
assert.equal(realpathSync(runtime), runtime);
assert.equal(process.env.HOME, join(root, 'home'));
assert.equal(process.env.FELAN_AGENT_DIR, join(runtime, 'agent'));
const args = process.argv.slice(2);
assert.deepEqual(args[0] === 'daemon' ? args : args.slice(0, 2), args[0] === 'daemon'
  ? ['daemon', 'status', '--json', '--daemon-runtime', runtime]
  : ['--daemon-runtime', runtime]);
const target = pathToFileURL(realpathSync(new URL('../original/apps/daemon/dist/daemon/target.js', import.meta.url))).href;
registerHooks({
  load(file, context, next) {
    const result = next(file, context);
    if (file !== target) return result;
    let source = Buffer.from(result.source).toString();
    const replace = (before, after) => {
      assert.equal(source.split(before).length, 2, `Unknown target implementation: ${before}`);
      source = source.replace(before, after);
    };
    replace('const home = canonicalRealpath(account.homedir);', `const home = ${JSON.stringify(process.env.HOME)};`);
    replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(join(root, 'coordinator')));
    replace('export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
      if (target?.kind !== 'isolated' || target.directory !== ${JSON.stringify(runtime)}) {
        throw new Error('Refusing to resolve a target outside the fixture');
      }`);
    return { ...result, source };
  },
});

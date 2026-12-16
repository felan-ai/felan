import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { join } from 'node:path';
import { fixtureChromeDiscoverySource } from '../session-compare/chrome-fixture.mjs';
import { fixtureSecretStorageSource } from '../session-compare/mcp-fixture.mjs';
import { validateTarget } from './isolation.mjs';

const root = process.env.FELAN_PERF_ROOT;
validateTarget(root, process.env, JSON.parse(process.argv[2]));
assert.equal(process.env.FELAN_DAEMON_FIXTURE_HOST_IO, '1');
const url = (path) => new URL(`../../../original/apps/${path}`, import.meta.url).href;
const target = url('daemon/dist/daemon/target.js');
const chrome = url('felan/dist/providers/browser/chrome-devtools.js');
const credentials = url('felan/dist/providers/credential-storage.js');
const setup = url('felan/dist/providers/setup-open.js');

registerHooks({
  load(file, context, next) {
    const result = next(file, context);
    if (![target, chrome, credentials, setup].includes(file)) return result;
    let source = Buffer.from(result.source).toString();
    function replace(old, updated) {
      assert.equal(source.split(old).length, 2, `Unknown build of ${file}. Refusing to start.`);
      source = source.replace(old, updated);
    }
    if (file === chrome) source = fixtureChromeDiscoverySource(source);
    if (file === credentials) source = fixtureSecretStorageSource(source);
    if (file === setup) {
      replace('await openTarget(runtime, url.toString(), signal);', "throw new Error('The local application could not be opened.');");
    }
    if (file === target) {
      replace('const home = canonicalRealpath(account.homedir);', `const home = canonicalRealpath(${JSON.stringify(process.env.HOME)});`);
      replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(join(root, 'coordinator')));
      replace(
        'export function resolveDaemonTarget(target) {',
        `export function resolveDaemonTarget(target) {
        if (target?.kind !== 'isolated' || target.directory !== ${JSON.stringify(join(root, 'rt'))} ||
            realpathSync(target.directory) !== target.directory) throw Error('Refusing non-fixture target');`,
      );
    }
    return { ...result, source };
  },
});

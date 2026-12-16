import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { fixtureChromeDiscoverySource } from '../../tools/session-compare/chrome-fixture.mjs';
import { fixtureSecretStorageSource } from '../../tools/session-compare/mcp-fixture.mjs';

const root = process.env.K38_FIXTURE_ROOT;
const tmp = realpathSync('/tmp');
assert(root?.startsWith(join(tmp, 'f-k38-')) && dirname(root) === tmp && root === realpathSync(root));
assert.equal(process.env.HOME, join(root, 'home'));
assert.equal(process.env.FELAN_DAEMON_FIXTURE_HOST_IO, '1');

const fixtures = new Map([
  ['apps/felan/dist/providers/credential-storage.js', fixtureSecretStorageSource],
  ['apps/felan/dist/providers/browser/chrome-devtools.js', fixtureChromeDiscoverySource],
  ['apps/daemon/dist/daemon/target.js', source => {
    function replace(before, after) {
      assert.equal(source.split(before).length, 2, 'Unknown daemon target build. Refusing to start.');
      source = source.replace(before, after);
    }
    replace('const home = canonicalRealpath(account.homedir);', `const home = ${JSON.stringify(join(root, 'home'))};`);
    replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(join(root, 'coord')));
    replace('export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
      const directory = target?.kind === 'isolated' ? target.directory : target?.agentDir;
      if (typeof directory !== 'string' || !directory.startsWith(${JSON.stringify(root + '/')}) || canonicalProspectivePath(directory) !== directory) throw Error('Refusing non-fixture target');
      if (target.kind !== 'isolated' && process.argv[1] !== ${JSON.stringify(fileURLToPath(new URL('./run.mjs', import.meta.url)))}) throw Error('Only the store probe may resolve a production target');`);
    return source;
  }],
].map(([path, patch]) => [new URL(`../../../original/${path}`, import.meta.url).href, patch]));

registerHooks({ load(url, context, next) {
  const result = next(url, context);
  const patch = fixtures.get(url);
  return patch ? { ...result, source: patch(Buffer.from(result.source).toString()) } : result;
} });

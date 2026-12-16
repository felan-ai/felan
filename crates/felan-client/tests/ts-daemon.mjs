import { fixtureEnvironment, offlineEnvironment } from '../../../migration/tools/offline-environment.mjs';
import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { basename, dirname, join } from 'node:path';
import { fixtureChromeDiscoverySource } from '../../../migration/tools/session-compare/chrome-fixture.mjs';
import { fixtureSecretStorageSource } from '../../../migration/tools/session-compare/mcp-fixture.mjs';

const target = JSON.parse(process.argv[2]);
assert.equal(target.kind, 'isolated');
const directory = realpathSync(target.directory);
const root = dirname(directory);
assert.equal(directory, target.directory);
assert.equal(basename(directory), 'r');
assert.equal(dirname(root), realpathSync('/tmp'));
assert(basename(root).startsWith('c1-test-'));
assert.equal(process.env.HOME, join(root, 'h'));
assert.equal(process.env.FELAN_AGENT_DIR, join(directory, 'agent'));
assert.equal(process.env.TMPDIR, join(root, 't'));
assert.equal(process.env.FELAN_DAEMON_FIXTURE_HOST_IO, '1');

const felan = new URL('../../../original/apps/felan/dist/', import.meta.url);
const host = new URL('daemon-host.js', felan).href;
const targetModule = new URL('../../../original/apps/daemon/dist/daemon/target.js', import.meta.url).href;
const secretStorage = new URL('providers/credential-storage.js', felan).href;
const setupOpen = new URL('providers/setup-open.js', felan).href;
const chromeDiscovery = new URL('providers/browser/chrome-devtools.js', felan).href;
registerHooks({ load(url, context, next) {
  const result = next(url, context);
  if (![host, targetModule, secretStorage, setupOpen, chromeDiscovery].includes(url)) return result;
  let source = Buffer.from(result.source).toString();
  const replace = (old, value) => {
    assert.equal(source.split(old).length, 2, 'The daemon build changed. Refusing to start.');
    source = source.replace(old, value);
  };
  if (url === host) replace('!loadAgentEnvironment(agentDir)', 'false');
  if (url === targetModule) {
    replace('const home = canonicalRealpath(account.homedir);', `const home = canonicalRealpath(${JSON.stringify(process.env.HOME)});`);
    replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(join(root, 'coordinator')));
    replace('export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
      if (target?.kind !== 'isolated' || target.directory !== ${JSON.stringify(directory)}) throw Error('Refusing non-fixture target');`);
  }
  if (url === setupOpen) replace('await openTarget(runtime, url.toString(), signal);', "throw new Error('The local application could not be opened.');");
  if (url === secretStorage) source = fixtureSecretStorageSource(source);
  if (url === chromeDiscovery) source = fixtureChromeDiscoverySource(source);
  return { ...result, source };
} });
const env = { ...fixtureEnvironment(process.env), ...offlineEnvironment(process.env.HOME) };
for (const key of Object.keys(process.env)) if (!Object.hasOwn(env, key)) delete process.env[key];
Object.assign(process.env, env);
await import(host);

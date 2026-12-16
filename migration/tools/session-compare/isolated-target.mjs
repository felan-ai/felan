import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { join } from 'node:path';
import { fixtureChromeDiscoverySource } from './chrome-fixture.mjs';
import { fixtureSecretStorageSource } from './mcp-fixture.mjs';
import { sessionFixtureName } from '../compare-slot.mjs';

const target = new URL('../../../original/apps/daemon/dist/daemon/target.js', import.meta.url).href;
const secretStorage = new URL('../../../original/apps/felan/dist/providers/credential-storage.js', import.meta.url).href;
const setupOpen = new URL('../../../original/apps/felan/dist/providers/setup-open.js', import.meta.url).href;
const chromeDiscovery = new URL('../../../original/apps/felan/dist/providers/browser/chrome-devtools.js', import.meta.url).href;
const fixtureHostIo = process.env.FELAN_DAEMON_FIXTURE_HOST_IO === '1';
const root = join(realpathSync('/tmp'), sessionFixtureName());
registerHooks({
  load(url, context, next) {
    const result = next(url, context);
    if (url !== target && !(fixtureHostIo && [secretStorage, setupOpen, chromeDiscovery].includes(url))) return result;
    let source = Buffer.from(result.source).toString();
    function replace(old, updated) {
      assert.equal(source.split(old).length, 2, 'Unknown daemon target build. Refusing to start.');
      source = source.replace(old, updated);
    }
    if (url === secretStorage) {
      return { ...result, source: fixtureSecretStorageSource(source) };
    }
    if (url === chromeDiscovery) {
      return { ...result, source: fixtureChromeDiscoverySource(source) };
    }
    if (url === setupOpen) {
      replace('await openTarget(runtime, url.toString(), signal);', "throw new Error('The local application could not be opened.');");
      return { ...result, source };
    }
    replace('const home = canonicalRealpath(account.homedir);', `const home = canonicalRealpath(${JSON.stringify(join(root, 'home'))});`);
    replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(join(root, 'coordinator')));
    replace('export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
      if (target?.kind !== 'isolated' || target.directory !== ${JSON.stringify(join(root, 'rt'))} || realpathSync(target.directory) !== target.directory) throw Error('Refusing non-fixture target');`);
    return { ...result, source };
  },
});

if (process.env.FELAN_DAEMON_FIXTURE_LLAMA) {
  const origin = process.env.FELAN_DAEMON_FIXTURE_LLAMA;
  assert.equal(origin, 'http://127.0.0.1:39180');
  const fetch = globalThis.fetch;
  globalThis.fetch = (input, options) => {
    const url = new URL(input instanceof Request ? input.url : input);
    assert.equal(url.origin, origin, 'Refusing a non-fixture router request');
    return fetch(input, { ...options, redirect: 'error' });
  };
}

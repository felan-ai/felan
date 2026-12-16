import assert from 'node:assert/strict';
import { realpathSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { join } from 'node:path';

const root = realpathSync(process.env.FELAN_K58_ROOT);
assert(root.startsWith(`${realpathSync('/tmp')}/felan-k58-`));
const original = new URL('../../../original/', import.meta.url);
const file = path => new URL(path, original).href;
const targets = {
  target: file('apps/daemon/dist/daemon/target.js'),
  voice: file('apps/felan/dist/providers/host-voice.js'),
  runtime: file('apps/felan/dist/providers/session-runtime.js'),
  secrets: file('apps/felan/dist/providers/credential-storage.js'),
  entry: file('apps/felan/dist/daemon-host.js'),
};
registerHooks({
  load(url, context, next) {
    const result = next(url, context);
    if (!Object.values(targets).includes(url)) return result;
    let source = Buffer.from(result.source).toString();
    const replace = (before, after) => {
      assert.equal(source.split(before).length, 2, `Unrecognized original build: ${url}`);
      source = source.replace(before, after);
    };
    if (url === targets.target) {
      replace('const home = canonicalRealpath(account.homedir);', `const home = canonicalRealpath(${JSON.stringify(join(root, 'home'))});`);
      replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(join(root, 'coordinator')));
      replace('export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
        if (target?.kind !== 'isolated' || target.directory !== ${JSON.stringify(join(root, 'rt'))}) throw Error('Refusing non-fixture target');`);
    }
    if (url === targets.voice) {
      source = `import { fixtureModels } from ${JSON.stringify(new URL('./fixture.mjs', import.meta.url).href)};\n` + source;
      replace('export function createHostVoice(options) {', 'export function createHostVoice(options) { options = { ...options, models: fixtureModels(process.env.FELAN_K58_ORIGIN) };');
    }
    if (url === targets.runtime && process.env.FELAN_K58_VOICE === 'absent') replace('voice: createHostVoice({ models }),', '');
    if (url === targets.secrets) source = 'export function createDaemonSecretStorage() { return { read: async () => undefined, write: async () => {}, remove: async () => {} }; }';
    if (url === targets.entry) {
      replace('!loadAgentEnvironment(agentDir)', 'false');
      replace('catch {', `catch (error) { process.stderr.write(String(error?.stack ?? error) + '\\n');`);
    }
    return { ...result, source };
  },
});
const originalFetch = globalThis.fetch;
globalThis.fetch = (input, options) => {
  const url = new URL(input instanceof Request ? input.url : input);
  assert.equal(url.origin, process.env.FELAN_K58_ORIGIN, 'Refusing non-loopback fixture request');
  return originalFetch(input, { ...options, redirect: 'error' });
};

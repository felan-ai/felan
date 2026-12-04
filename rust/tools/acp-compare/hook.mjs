import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { fixtureChromeDiscoverySource } from '../session-compare/chrome-fixture.mjs';
import { fixtureSecretStorageSource } from '../session-compare/mcp-fixture.mjs';
import { assertTarget, paths, root } from './isolation.mjs';

assertTarget({ kind: 'isolated', directory: paths.rt }, process.env);
const at = path => new URL(`../../../apps/${path}`, import.meta.url).href;
const target = at('daemon/dist/daemon/target.js');
const ipc = at('daemon/dist/daemon/ipc.js');
const secretStorage = at('felan/dist/providers/credential-storage.js');
const open = at('felan/dist/providers/setup-open.js');
const chrome = at('felan/dist/providers/browser/chrome-devtools.js');
const capture = new URL('./tap.mjs', import.meta.url).href;
const role = process.env.FELAN_ACP_COMPARE_ROLE;

registerHooks({
  resolve(specifier, context, next) {
    if (specifier === '@felan-ai/felan/daemon-host' && role !== 'daemon') {
      return { url: new URL('./daemon-host.mjs', import.meta.url).href, shortCircuit: true };
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    const result = next(url, context);
    if (![target, ipc, secretStorage, open, chrome].includes(url)) return result;
    let source = Buffer.from(result.source).toString();
    function replace(old, updated) {
      assert.equal(source.split(old).length, 2, `Unrecognized build of ${url}. Refusing to start.`);
      source = source.replace(old, updated);
    }
    if (url === target) {
      replace('const home = canonicalRealpath(account.homedir);', `const home = canonicalRealpath(${JSON.stringify(paths.home)});`);
      replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(`${root}/coordinator`));
      replace('export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
        assertTarget(target, process.env);`);
      source = `import { assertTarget } from ${JSON.stringify(new URL('./isolation.mjs', import.meta.url).href)};\n${source}`;
    }
    if (url === ipc && role === 'daemon') {
      replace('if (closed) {\n            socket.destroy();\n            return;\n        }\n        try {', 'tap(socket, "incoming");\n        if (closed) {\n            socket.destroy();\n            return;\n        }\n        try {');
      source = `import { tap } from ${JSON.stringify(capture)};\n${source}`;
    }
    if (url === ipc && role === 'tap-client') {
      replace('const socket = await connectUnix(target.endpoint, target.uid);',
        'const socket = await connectUnix(target.endpoint, target.uid);\n  tap(socket, "outgoing");');
      source = `import { tap } from ${JSON.stringify(capture)};\n${source}`;
    }
    if (url === secretStorage) source = fixtureSecretStorageSource(source);
    if (url === chrome) source = fixtureChromeDiscoverySource(source);
    if (url === open) replace('await openTarget(runtime, url.toString(), signal);', "throw new Error('The local application could not be opened.');");
    return { ...result, source };
  },
});

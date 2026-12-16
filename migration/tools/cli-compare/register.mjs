import assert from 'node:assert/strict';
import { appendFileSync, writeFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { join } from 'node:path';
import { assertFixture, targetFor, tsDaemon, wrapper } from './isolation.mjs';
import { fixtureChromeDiscoverySource } from '../session-compare/chrome-fixture.mjs';
import { fixtureSecretStorageSource } from '../session-compare/mcp-fixture.mjs';
import { pathToFileURL } from 'node:url';

const env = process.env;
const root = assertFixture(env);
const expected = targetFor(env.FELAN_CLI_COMPARE_RUNTIME);
const isDaemon = process.argv[1] === tsDaemon;
if (isDaemon) {
  assertFixture(env, JSON.parse(process.argv[2]));
  writeFileSync(join(root, 'pids', String(process.pid)), '', { flag: 'wx' });
}

let count = 0;
const tapSymbol = Symbol.for('felan.cli.compare.tap');
globalThis[tapSymbol] = socket => {
  let connection, remainder = Buffer.alloc(0);
  socket.on('data', chunk => {
    const bytes = remainder.length ? Buffer.concat([remainder, chunk]) : chunk;
    let at = 0, end;
    while ((end = bytes.indexOf(10, at)) !== -1) {
      const frame = bytes.subarray(at, end).toString('utf8');
      connection ??= `${process.pid}:${++count}`;
      appendFileSync(join(root, 'wire.jsonl'), `{"connection":${JSON.stringify(connection)},"frame":${frame}}\n`);
      at = end + 1;
    }
    remainder = bytes.subarray(at);
  });
};

const file = path => new URL(`../../../original/apps/${path}`, import.meta.url).href;
const target = file('daemon/dist/daemon/target.js');
const ipc = file('daemon/dist/daemon/ipc.js');
const service = file('daemon/dist/daemon/service.js');
const version = file('daemon/dist/version.js');
const credentialStorage = file('felan/dist/providers/credential-storage.js');
const chrome = file('felan/dist/providers/browser/chrome-devtools.js');
const setupOpen = file('felan/dist/providers/setup-open.js');
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === '@felan-ai/felan/daemon-host' && env.FELAN_CLI_COMPARE_BACKEND !== 'ts') {
      return { url: pathToFileURL(wrapper).href, shortCircuit: true };
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    const result = next(url, context);
    if (![target, ipc, version, service, credentialStorage, chrome, setupOpen].includes(url)) return result;
    let source = Buffer.from(result.source).toString();
    function replace(old, updated) {
      assert.equal(source.split(old).length, 2, `Unknown fixture build: ${url}`);
      source = source.replace(old, updated);
    }
    if (url === target) {
      replace('const home = canonicalRealpath(account.homedir);', `const home = canonicalRealpath(${JSON.stringify(env.HOME)});`);
      replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(join(root, 'coordinator')));
      replace('export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
        if (target?.kind !== 'isolated' || target.directory !== ${JSON.stringify(expected.directory)} || target.namespaceId !== ${JSON.stringify(expected.namespaceId)} ||
            target.storeRoots?.length !== 1 || target.storeRoots[0] !== target.directory || realpathSync(target.directory) !== target.directory) throw Error('Refusing non-fixture target');`);
    }
    if (url === ipc) {
      replace('connections.add(socket);\n            onConnection(socket);',
        `connections.add(socket); globalThis[Symbol.for('felan.cli.compare.tap')](socket); onConnection(socket);`);
    }
    if (url === service && isDaemon && env.FELAN_CLI_COMPARE_BLOCKED) {
      replace('await server.start();', "await server.start(); lifecycle.block(new Error('Fixture shutdown could not settle.'), 'settlement');");
    }
    if (url === version && isDaemon && env.FELAN_CLI_COMPARE_DAEMON_VERSION) {
      replace('DAEMON_VERSION = packageJson.version;', `DAEMON_VERSION = ${JSON.stringify(env.FELAN_CLI_COMPARE_DAEMON_VERSION)};`);
    }
    if (url === credentialStorage) source = fixtureSecretStorageSource(source);
    if (url === chrome) source = fixtureChromeDiscoverySource(source);
    if (url === setupOpen) replace('await openTarget(runtime, url.toString(), signal);', "throw new Error('The local application could not be opened.');");
    return { ...result, source };
  },
});

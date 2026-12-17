import { fixtureEnvironment } from '../offline-environment.mjs';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { openSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { assertFixture, root as comparisonRoot, tsDaemon } from './isolation.mjs';
import { resolveClientHostComposition } from '../../../original/apps/felan/dist/daemon-entrypoint.js';

const args = process.argv.slice(2);
const target = JSON.parse(args[0]);
const root = assertFixture(process.env, target);
writeFileSync(join(root, 'pids', String(process.pid)), '', { flag: 'wx' });
const backend = process.env.FELAN_CLI_COMPARE_BACKEND;
const ts = backend === 'ts';
const foreground = args.includes('--foreground');
const hostIndex = args.indexOf('--host-config');
const host = hostIndex < 0 ? undefined : args[hostIndex + 1];
if (!ts) {
  // The daemon must report host failures itself, with its normal public error and private diagnostics.
  const composition = await resolveClientHostComposition(target, host).catch(() => undefined);
  if (composition) {
    const { providerDigest, configDigest } = composition;
    assert.match(providerDigest, /^[a-f0-9]{64}$/u);
    assert.match(configDigest, /^[a-f0-9]{64}$/u);
    args.push('--provider-digest', providerDigest, '--config-digest', configDigest);
  }
}
const env = fixtureEnvironment(process.env, 'NODE_OPTIONS', 'FELAN_CLI_COMPARE_RUNTIME', 'FELAN_CLI_COMPARE_BACKEND',
  'FELAN_CLI_COMPARE_BLOCKED', 'FELAN_CLI_COMPARE_DAEMON_VERSION');
const child = spawn(ts ? process.execPath : backend, [...(ts ? [tsDaemon] : []), ...args], {
  env: ts ? env : { ...env,
    DYLD_INSERT_LIBRARIES: join(comparisonRoot, 'native-tap.dylib'),
    FELAN_CLI_COMPARE_TAP_ENDPOINT: join(target.directory, 'runtime', 'ipc.sock'),
    FELAN_CLI_COMPARE_TAP_FILE: join(root, 'wire.bin'),
  },
  stdio: foreground ? 'inherit' : ['ignore', 'ignore', openSync(join(root, 'daemon.stderr'), 'a', 0o600), 3],
});
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => child.kill(signal));
child.once('exit', (code, signal) => { process.exitCode = code ?? (signal === 'SIGINT' ? 130 : 143); });

import { fixtureEnvironment } from '../offline-environment.mjs';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { openSync, realpathSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { resolveClientHostComposition } from '../apps/felan/dist/daemon-entrypoint.js';
import { tuiFixtureNames } from '../compare-slot.mjs';

const args = process.argv.slice(2), target = JSON.parse(args[0]);
const root = dirname(process.env.HOME), index = args.indexOf('--host-config');
assert(tuiFixtureNames().some(name => root === join(realpathSync('/tmp'), name)));
assert.equal(target.kind, 'isolated');
assert.equal(target.directory, join(root, 'rt'));
assert.equal(process.env.FELAN_AGENT_DIR, join(target.directory, 'agent'));
const { providerDigest, configDigest } = await resolveClientHostComposition(target, index === -1 ? undefined : args[index + 1]);
assert.match(providerDigest, /^[a-f0-9]{64}$/);
assert.match(configDigest, /^[a-f0-9]{64}$/);
// A daemon that fails before it owns its runtime directory has nowhere to log, so keep its stderr here.
const child = spawn(process.env.FELAN_TUI_RUST_DAEMON, [...args, '--provider-digest', providerDigest, '--config-digest', configDigest],
  { env: fixtureEnvironment(process.env, 'FELAN_B3_ROOT'), stdio: ['ignore', 'ignore', openSync(join(root, 'rust-daemon.stderr.log'), 'a', 0o600), 3] });
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => child.kill(signal));
child.once('exit', (code, signal) => { process.exitCode = code ?? (signal === 'SIGINT' ? 130 : 143); });

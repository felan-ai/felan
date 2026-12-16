import { fixtureEnvironment } from '../offline-environment.mjs';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { closeSync, openSync } from 'node:fs';
import { createConnection } from 'node:net';
import { assertLaunch, daemonHost, paths, trustedExecutable } from './isolation.mjs';
import { resolveClientHostComposition } from '../../../original/apps/felan/dist/daemon-entrypoint.js';

const args = process.argv.slice(2);
const target = assertLaunch(args, process.env);
const ts = process.env.FELAN_ACP_DAEMON === 'ts';
const program = ts ? process.execPath : trustedExecutable(process.env.FELAN_ACP_DAEMON);
if (ts) {
  for (const flag of ['--provider-digest', '--config-digest']) {
    const index = args.indexOf(flag);
    if (index !== -1) args.splice(index, 2);
  }
} else if (!args.includes('--provider-digest') || !args.includes('--config-digest')) {
  const index = args.indexOf('--host-config');
  const { providerDigest, configDigest } = await resolveClientHostComposition(target, index === -1 ? undefined : args[index + 1]);
  if (!args.includes('--provider-digest')) args.push('--provider-digest', providerDigest);
  if (!args.includes('--config-digest')) args.push('--config-digest', configDigest);
}

const owner = createConnection(paths.supervisor);
await once(owner, 'connect');
const log = openSync(paths.log, 'a', 0o600);
let child;
try {
  child = spawn(program, ts ? [daemonHost, ...args] : args, {
    env: { ...fixtureEnvironment(process.env, 'NODE_OPTIONS'), FELAN_ACP_COMPARE_ROLE: 'daemon', ...(!ts && {
      DYLD_INSERT_LIBRARIES: process.env.FELAN_ACP_DAEMON_TAP,
      FELAN_CLI_COMPARE_TAP_ENDPOINT: paths.endpoint,
      FELAN_CLI_COMPARE_TAP_FILE: paths.wire,
    }) },
    stdio: ['ignore', 'ignore', log, 3],
  });
} finally { closeSync(log); }
let deadline;
const stop = () => {
  if (deadline || child.exitCode !== null || child.signalCode !== null) return;
  child.kill('SIGTERM');
  deadline = setTimeout(() => child.kill('SIGKILL'), 5000);
  deadline.unref();
};
owner.once('data', stop);
owner.once('end', stop);
owner.on('error', stop);
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, stop);
try {
  const [code, signal] = await once(child, 'close');
  process.exitCode = code ?? (signal === 'SIGINT' ? 130 : 143);
} finally {
  clearTimeout(deadline);
  owner.destroy();
}

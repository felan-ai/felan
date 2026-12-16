import { fixtureEnvironment } from '../../tools/offline-environment.mjs';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { registerHooks } from 'node:module';
import { join } from 'node:path';
import { assertFixture, cli, repo } from '../../tools/cli-compare/isolation.mjs';

const env = process.env;
const root = assertFixture(env);
assert.equal(env.C7_ENDPOINT, join(env.FELAN_CLI_COMPARE_RUNTIME, 'runtime/ipc.sock'));
assert.equal(env.C7_GATE, join(root, 'gate.sock'));

if (process.argv[1] === cli) {
  const ipc = new URL('../../../original/apps/daemon/dist/daemon/ipc.js', import.meta.url).href;
  registerHooks({ load(url, context, next) {
    const result = next(url, context);
    if (url !== ipc) return result;
    const source = Buffer.from(result.source).toString();
    const old = 'const socket = await connectUnix(target.endpoint, target.uid);';
    assert.equal(source.split(old).length, 2, 'Unknown daemon IPC build');
    return { ...result, source: source.replace(old, `const socket = await connectUnix(${JSON.stringify(env.C7_GATE)}, target.uid);`) };
  } });
} else if (process.argv[1] === join(repo, 'migration/cli-cases/restart/redirect.mjs')) {
  const [binary, ...args] = process.argv.slice(2);
  assert.equal(env.C7_DYLIB, join(root, 'redirect.dylib'));
  const child = spawn(binary, args, { env: { ...fixtureEnvironment(env, 'NODE_OPTIONS', 'FELAN_DAEMON_COMMAND', 'FELAN_CLI_COMPARE_RUNTIME', 'FELAN_CLI_COMPARE_BACKEND',
    'FELAN_CLI_COMPARE_NODE', 'FELAN_CLI_COMPARE_REGISTER', 'FELAN_CLI_COMPARE_WRAPPER'), C7_ENDPOINT: env.C7_ENDPOINT,
    C7_GATE: env.C7_GATE, DYLD_INSERT_LIBRARIES: env.C7_DYLIB }, stdio: 'inherit' });
  for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => child.kill(signal));
  child.on('exit', (code, signal) => {
    if (signal) { process.removeAllListeners(signal); process.kill(process.pid, signal); }
    else process.exitCode = code;
  });
}

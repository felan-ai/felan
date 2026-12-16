import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { access, chmod, mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { randomUUID } from 'node:crypto';
import { offlineEnvironment } from '../../tools/offline-environment.mjs';
import { loadHostConfig } from '../../../original/apps/daemon/dist/daemon/host-config.js';

const [mode, rustDaemon] = process.argv.slice(2);
assert(['record', 'check'].includes(mode));
assert(!rustDaemon || mode === 'check');
const bin = rustDaemon ? await realpath(rustDaemon) : process.execPath;
const ts = new URL('../../../original/apps/felan/dist/daemon-host.js', import.meta.url);
const expected = new URL('reference.json', import.meta.url);

async function run(id, seed) {
  const root = await realpath(await mkdtemp('/tmp/k50-host-'));
  try {
    const directory = join(root, 'r'), agentDir = join(directory, 'agent');
    const home = join(root, 'home'), tmp = join(root, 'tmp');
    const config = join(id.startsWith('private-') ? agentDir : root, 'host.json');
    for (const dir of [directory, agentDir, home, tmp]) await mkdir(dir, { mode: 0o700 });
    await seed(config, root);
    let loader;
    if (!rustDaemon) {
      try { await loadHostConfig({ agentDir, explicitPath: config }); loader = { accepted: true }; }
      catch (error) { loader = { code: error.code, message: error.message.replaceAll(root, '@fixture@') }; }
    }
    const target = { kind: 'isolated', directory, namespaceId: randomUUID(), storeRoots: [directory] };
    const env = { ...offlineEnvironment(root), HOME: home, TMPDIR: tmp, FELAN_AGENT_DIR: agentDir,
      PI_CODING_AGENT_DIR: agentDir, PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1',
      FELAN_SKIP_VERSION_CHECK: '1', FELAN_DAEMON_FIXTURE_HOST_IO: '1' };
    const child = spawn(bin, [...(rustDaemon ? [] : [ts.pathname]), JSON.stringify(target), '--host-config', config, '--foreground'], {
      env, cwd: root, stdio: ['ignore', 'pipe', 'pipe'],
    });
    const closed = once(child, 'close');
    const timer = setTimeout(() => child.kill('SIGKILL'), 15_000);
    const stdout = [];
    let stderr = '';
    const lines = createInterface({ input: child.stdout });
    child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
    try {
      for await (const line of lines) {
        stdout.push(line.replace(/^Felan daemon \S+: /u, 'Felan daemon @version@: '));
        if (stdout.at(-1) === 'Felan daemon @version@: ready') child.kill('SIGTERM');
      }
      const [code, signal] = await closed;
      assert.notEqual(signal, 'SIGKILL', `${id}: child did not exit`);
      await assert.rejects(access(join(directory, 'runtime/ipc.sock')), { code: 'ENOENT' });
      return { ...(loader ? { loader } : {}), code, signal, stdout, stderr };
    } finally {
      clearTimeout(timer);
      if (child.exitCode === null && child.signalCode === null) { child.kill('SIGKILL'); await closed; }
    }
  } finally { await rm(root, { force: true, recursive: true }); }
}

const host = await readFile(new URL('../../../original/apps/felan/src/host.json', import.meta.url));
const writable = async path => { await writeFile(path, host); await chmod(path, 0o666); };
const cases = {
  'missing-file': async () => {},
  'unreadable-file': async path => { await writeFile(path, host); await chmod(path, 0); },
  directory: async path => mkdir(path),
  'invalid-utf8': async path => writeFile(path, Buffer.from([0xff])),
  'invalid-json': async path => writeFile(path, '{'),
  'writable-regular-file': writable,
  'private-writable-regular-file': writable,
  'private-symlink-to-writable-external-file': async (path, root) => {
    const external = join(root, 'external.json');
    await writable(external);
    await symlink(external, path);
  },
};
const actual = {};
for (const [id, seed] of Object.entries(cases)) actual[id] = await run(id, seed);
if (mode === 'record') await writeFile(expected, JSON.stringify(actual, null, 2) + '\n', { flag: 'w' });
else {
  const reference = JSON.parse(await readFile(expected, 'utf8'));
  if (rustDaemon) {
    for (const result of Object.values(reference)) delete result.loader;
    for (const id of ['writable-regular-file', 'private-symlink-to-writable-external-file']) {
      assert.deepEqual(actual[id], reference['missing-file'], `${id}: Rust must refuse a writable external configuration`);
      assert.equal(reference[id].code, 0, `${id}: TypeScript accepts a writable external configuration`);
      console.log(`${id}: Rust rejected a writable external configuration that TypeScript accepted.`);
      delete actual[id];
      delete reference[id];
    }
  }
  assert.deepEqual(actual, reference);
}
console.log(`${Object.keys(actual).length} host configuration cases ${mode === 'record' ? 'recorded' : 'matched'}.`);

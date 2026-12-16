import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { createConnection } from 'node:net';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { randomUUID } from 'node:crypto';
import { setTimeout as sleep } from 'node:timers/promises';
import { offlineEnvironment } from '../../../tools/offline-environment.mjs';

const [mode, rustDaemon] = process.argv.slice(2);
assert(['record', 'check'].includes(mode));
assert(!rustDaemon || mode === 'check');
const bin = rustDaemon ? await realpath(rustDaemon) : process.execPath;
const ts = new URL('../../../../original/apps/felan/dist/daemon-host.js', import.meta.url);
const expected = new URL('reference.json', import.meta.url);
const host = await readFile(new URL('../../../../original/apps/felan/src/host.json', import.meta.url));

async function run(policy) {
  const root = await realpath(await mkdtemp('/tmp/k50-start-'));
  try {
    const directory = join(root, 'r'), agent = join(directory, 'agent');
    const home = join(root, 'home'), tmp = join(root, 'tmp'), tools = join(root, 'bin');
    const config = join(root, 'host.json'), calls = join(root, 'curl-calls'), release = join(root, 'release');
    for (const dir of [directory, agent, home, tmp, tools]) await mkdir(dir, { mode: 0o700 });
    await writeFile(config, host, { mode: 0o600 });
    await writeFile(join(tools, 'rtk'), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
    await writeFile(join(tools, 'curl'), `#!/bin/sh
printf '%s\n' curl >> '${calls}'
while [ ! -f '${release}' ]; do /bin/sleep 0.02; done
printf '%s\n' 'fixture refused' >&2
exit 22
`, { mode: 0o700 });
    const env = { ...offlineEnvironment(root, { fixtureBins: [tools] }), HOME: home, TMPDIR: tmp,
      FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent, PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1',
      FELAN_SKIP_VERSION_CHECK: '1', FELAN_DAEMON_FIXTURE_HOST_IO: '1', FELAN_DEPENDENCY_INSTALLS: policy };
    const target = { kind: 'isolated', directory, namespaceId: randomUUID(), storeRoots: [directory] };
    const child = spawn(bin, [...(rustDaemon ? [] : [ts.pathname]), JSON.stringify(target), '--host-config', config, '--foreground'], {
      env, cwd: root, stdio: ['ignore', 'pipe', 'pipe'],
    });
    const closed = once(child, 'close');
    const timer = setTimeout(() => child.kill('SIGTERM'), 12_000);
    const kill = setTimeout(() => child.kill('SIGKILL'), 16_000);
    const stdout = createInterface({ input: child.stdout });
    let stderr = '';
    child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
    let socket;
    try {
      assert.match((await stdout[Symbol.asyncIterator]().next()).value ?? '', /: ready$/u, stderr);
      const runtimeDir = join(directory, 'runtime');
      socket = createConnection(join(runtimeDir, 'ipc.sock'));
      const frames = createInterface({ input: socket })[Symbol.asyncIterator]();
      async function request(op, params) {
        const id = randomUUID();
        socket.write(JSON.stringify({ v: 1, id, op, params }) + '\n');
        for (;;) {
          const { value, done } = await frames.next();
          assert(!done, `Daemon disconnected during ${op}`);
          const frame = JSON.parse(value);
          if (frame.re !== id) continue;
          assert.equal(frame.outcome, 'accepted', JSON.stringify(frame));
          return frame.result;
        }
      }
      await request('hello', { clientVersion: 'fixture', protocol: 1, kind: 'headless',
        interactionKinds: ['form'], capabilities: [], target: { kind: 'isolated', runtimeDir, fixtureRoot: directory } });
      const status = () => request('host.setup.status', {});
      const first = await status();
      const summarize = value => {
        const { installing, failure, available, installable } = value.dependencies.find(row => row.id === 'rtk');
        return { installing, failure, available, installable };
      };
      let final = first;
      if (policy === 'allow') {
        assert.equal(summarize(first).installing, true);
        await writeFile(release, '');
        do { await sleep(20); final = await status(); } while (summarize(final).installing);
      }
      socket.destroy();
      child.kill('SIGTERM');
      const [code, signal] = await closed;
      assert.equal(signal, null, stderr);
      assert.equal(code, 0, stderr);
      const downloads = await readFile(calls, 'utf8').catch(error => { if (error.code !== 'ENOENT') throw error; return ''; });
      return { effective: first.dependencyInstalls, first: summarize(first), final: summarize(final), downloads: downloads.trim().split('\n').filter(Boolean).length };
    } finally {
      clearTimeout(timer);
      clearTimeout(kill);
      socket?.destroy();
      await writeFile(release, '');
      if (child.exitCode === null && child.signalCode === null) { child.kill('SIGKILL'); await closed; }
    }
  } finally { await rm(root, { force: true, recursive: true }); }
}

const actual = {};
for (const policy of ['allow', 'ask', 'deny']) actual[policy] = await run(policy);
const text = JSON.stringify(actual, null, 2) + '\n';
if (mode === 'record') await writeFile(expected, text, { flag: 'wx' });
else assert.equal(text, await readFile(expected, 'utf8'));
console.log(`3 startup policy cases ${mode === 'record' ? 'recorded' : 'matched'}.`);

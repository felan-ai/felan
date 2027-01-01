import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { mkdir, mkdtemp, readFile, readdir, rename, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { aroundEach, describe, expect, it } from 'vitest';
import { daemonProcessTiming, daemonTestTiming } from '../../../scripts/daemon-process-timing.mjs';
import { canonicalProspectivePath } from '../src/daemon/target.js';

const daemon = new URL('../dist/daemon/', import.meta.url);
const core = new URL('../../../packages/agent-core/dist/index.js', import.meta.url).href;
const provider = `
  import { HOST_RUNTIME_SERVICE, HostAgentRuntime, InMemoryCredentialStore, ModelRuntime } from ${JSON.stringify(core)};
  import { SESSION_RUNTIME_SERVICE } from ${JSON.stringify(new URL('session-runtime.js', daemon).href)};
  import { defineServiceProvider } from ${JSON.stringify(new URL('provider.js', daemon).href)};
  const unavailable = () => { throw new Error('Unavailable in this fixture.'); };
  const runtime = {
    toolPolicy: { trustedInlinePaths: [], approvalExemptTools: [] },
    secretStorage: { read: async () => undefined, write: async () => {}, remove: async () => {} },
    configuration: async () => [],
    createModelRuntime: () => ModelRuntime.create({ modelsPath: null, credentials: new InMemoryCredentialStore(), refreshOnCreate: false }),
    createHostServices: async () => ({ configuration: { get: async () => ({ writable: false, values: {} }) }, setup: {
      dependency: () => undefined, dependencyInstalling: () => false, startDependencyInstalls() {},
      catalog: async () => ({ providers: [], credentials: [], dependencies: [] }),
      status: async () => ({ providers: [], credentials: [], dependencies: [] }),
      disconnected() {}, beginDrain() {}, async drain() {},
      validateStart: unavailable, start: unavailable, read: unavailable, answer: unavailable,
      cancel: unavailable, prepareOpenLink: unavailable,
    } }),
    resolveEnvironment: unavailable, validateConfiguration: unavailable, prepare: unavailable,
  };
  export default defineServiceProvider({ provides: [HOST_RUNTIME_SERVICE, SESSION_RUNTIME_SERVICE], async create() {
    return { implementations: [
      { contract: HOST_RUNTIME_SERVICE, value: { create: (cwd, options) => new HostAgentRuntime(cwd, options) } },
      { contract: SESSION_RUNTIME_SERVICE, value: runtime },
    ], async dispose() {} };
  } });
`;

async function snapshot(directory: string): Promise<Record<string, string>> {
  const files: Record<string, string> = {};
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) for (const [name, value] of Object.entries(await snapshot(path))) files[join(entry.name, name)] = value;
    else if (entry.isFile()) files[entry.name] = (await readFile(path)).toString('base64');
  }
  return files;
}

async function fixture(settlementFails = false) {
  const directory = canonicalProspectivePath(await mkdtemp(join(tmpdir(), 'shutdown-')));
  const target = { kind: 'isolated', directory, namespaceId: randomUUID() };
  const agentDir = join(directory, 'agent'); const runtimeDirectory = join(directory, 'runtime');
  await mkdir(agentDir, { mode: 0o700 });
  const providerPath = join(directory, 'provider.mjs'); await writeFile(providerPath, provider);
  await writeFile(join(agentDir, 'host.json'), JSON.stringify({ version: 1, services: [
    { id: 'felan.runtime', major: 1, use: '@felan-ai/shutdown-fixture/provider' },
    { id: 'felan.session-runtime', major: 1, use: '@felan-ai/shutdown-fixture/provider' },
  ], extensions: [] }));
  await mkdir(join(agentDir, 'sessions'), { mode: 0o700 });
  await writeFile(join(agentDir, 'sessions', 'sentinel.jsonl'), 'unchanged\n');
  const script = `
    import { HostLifecycle } from ${JSON.stringify(new URL('lifecycle.js', daemon).href)};
    import { runDaemonProcess } from ${JSON.stringify(new URL('main.js', daemon).href)};
    import { SessionRegistry } from ${JSON.stringify(new URL('registry.js', daemon).href)};
    if (${settlementFails}) {
      const settle = SessionRegistry.prototype.settleWriters;
      SessionRegistry.prototype.settleWriters = async function() { await settle.call(this); throw new Error('Synthetic writer settlement failure.'); };
    }
    const block = HostLifecycle.prototype.block;
    HostLifecycle.prototype.block = function(...args) { block.apply(this, args); process.stdout.write('blocked\\n'); };
    await runDaemonProcess([process.argv[1], '--foreground'], {
      packageName: '@felan-ai/shutdown-fixture', version: '0.0.0', resolveFrom: ${JSON.stringify(import.meta.url)},
      resolveProvider: () => ${JSON.stringify(pathToFileURL(providerPath).href)},
    });
  `;
  const timing = daemonProcessTiming('daemon-shutdown-runtime');
  const child = spawn(process.execPath, ['--input-type=module', '-e', script, JSON.stringify(target)], {
    stdio: 'pipe', windowsHide: true, env: { ...process.env, FELAN_DAEMON_STARTUP_TRACE: '1' },
  });
  let stdout = ''; let stderr = '';
  child.stdout.setEncoding('utf8').on('data', chunk => { timing.firstOutput('stdout'); stdout += chunk; });
  child.stderr.setEncoding('utf8').on('data', chunk => {
    timing.firstOutput('stderr'); stderr += chunk;
    if (stderr.includes(': IPC listening\n')) timing.mark('listening');
  });
  child.once('error', () => timing.finishStart('spawn-error'));
  child.once('close', (code, signal) => { if (child.pid !== undefined) timing.exit(code, signal); });
  const exited = once(child, 'close');
  const wait = async (condition: () => boolean, description: string) => {
    const deadline = performance.now() + 15_000;
    while (!condition()) {
      if (performance.now() >= deadline || child.exitCode !== null || child.signalCode !== null)
        throw new Error(`${description}: exit ${child.exitCode ?? child.signalCode ?? 'none'}\nstdout: ${stdout}\nstderr: ${stderr}`);
      await new Promise(resolve => setTimeout(resolve, 25));
    }
  };
  const cleanup = async () => {
    try {
      if (child.exitCode === null && child.signalCode === null) { timing.stopRequest('cleanup SIGKILL'); child.kill('SIGKILL'); }
      await exited;
      await rm(directory, { recursive: true, force: true });
    } finally { timing.finishStop(); }
  };
  try { await wait(() => stdout.includes(': ready\n'), 'Daemon did not become ready'); }
  catch (error) { timing.finishStart('readiness-error'); await cleanup(); throw error; }
  timing.finishStart('ready');
  return { child, timing, agentDir, runtimeDirectory, wait, cleanup, exited, stderr: () => stderr, stdout: () => stdout };
}

describe.runIf(process.platform === 'darwin' || process.platform === 'linux')('daemon with a removed runtime directory', () => {
  aroundEach((runTest, { task }) => daemonTestTiming('daemon-shutdown-runtime', task.name, runTest));
  it.each([{ term: false, when: 'while idle' }, { term: true, when: 'after SIGTERM' }])('exits without changing its stores after removal $when', async ({ term }) => {
    const f = await fixture();
    try {
      f.child.kill('SIGSTOP');
      const before = await snapshot(f.agentDir);
      if (!term) f.timing.stopRequest('remove runtime directory');
      await rm(f.runtimeDirectory, { recursive: true });
      if (term) { f.timing.stopRequest('SIGTERM'); f.child.kill('SIGTERM'); }
      f.child.kill('SIGCONT');
      await f.wait(() => f.child.exitCode !== null || f.child.signalCode !== null, 'Daemon did not exit after runtime removal');
      expect(await f.exited).toEqual([1, null]);
      expect(await snapshot(f.agentDir)).toEqual(before);
      expect(f.stderr()).toContain('Daemon runtime directory was removed.');
      expect(f.stderr()).not.toContain('Daemon shutdown is blocked.');
    } finally { await f.cleanup(); }
  }, 45_000);

  it('keeps a replaced runtime directory blocked and refuses the SIGTERM drain without changing stores', async () => {
    const f = await fixture();
    try {
      f.child.kill('SIGSTOP'); const before = await snapshot(f.agentDir);
      await rename(f.runtimeDirectory, `${f.runtimeDirectory}.old`); await mkdir(f.runtimeDirectory, { mode: 0o700 });
      f.child.kill('SIGCONT'); await f.wait(() => f.stdout().includes('blocked\n'), 'Daemon did not fence the replacement');
      f.timing.stopRequest('SIGTERM'); f.child.kill('SIGTERM');
      await f.wait(() => f.stderr().includes('Daemon shutdown is blocked.'), 'Daemon did not reject SIGTERM');
      f.timing.stopped('blocked');
      expect(f.child.exitCode).toBeNull(); expect(f.child.signalCode).toBeNull();
      expect(await snapshot(f.agentDir)).toEqual(before);
    } finally { await f.cleanup(); }
  }, 45_000);

  it('keeps the process blocked when fenced writers cannot settle after runtime removal', async () => {
    const f = await fixture(true);
    try {
      f.child.kill('SIGSTOP'); const before = await snapshot(f.agentDir);
      f.timing.stopRequest('remove runtime directory');
      await rm(f.runtimeDirectory, { recursive: true }); f.child.kill('SIGCONT');
      await f.wait(() => f.stderr().includes('Local writers did not settle'), 'Daemon did not report failed writer settlement');
      f.timing.stopped('settlement-failed');
      expect(f.child.exitCode).toBeNull(); expect(f.child.signalCode).toBeNull();
      expect(await snapshot(f.agentDir)).toEqual(before);
    } finally { await f.cleanup(); }
  }, 45_000);
});

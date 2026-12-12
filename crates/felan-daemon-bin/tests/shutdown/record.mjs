import { offlineEnvironment } from '../../../../migration/tools/offline-environment.mjs';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, openSync, readFileSync, realpathSync, rmSync, writeFileSync, closeSync } from 'node:fs';
import { createConnection } from 'node:net';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

assert.equal(process.version, 'v22.23.4');
const tsDaemon = fileURLToPath(new URL('../../../felan-client/tests/ts-daemon.mjs', import.meta.url));
const binary = process.argv[2] && resolve(process.argv[2]);
const observationMs = 3_000;

async function until(check, ms) {
  const start = performance.now();
  while (!check() && performance.now() - start < ms) await sleep(20);
  return check() ? Math.round(performance.now() - start) : null;
}

async function attach(directory, cwd) {
  const runtime = join(directory, 'runtime');
  const socket = createConnection(join(runtime, 'ipc.sock'));
  const lines = createInterface({ input: socket });
  let response;
  let count = 0;
  lines.on('line', line => {
    const frame = JSON.parse(line);
    if (frame.re === id()) response = frame;
  });
  const id = () => `01940000-0000-7000-8000-${String(count).padStart(12, '0')}`;
  const request = async (op, params, session) => {
    count++;
    response = undefined;
    socket.write(`${JSON.stringify({ v: 1, id: id(), op, params, ...(session ? { session } : {}) })}\n`);
    assert.notEqual(await until(() => response, 10_000), null, `${op}: no reply`);
    assert.equal(response.outcome, 'accepted', JSON.stringify(response));
    return response.result;
  };
  try {
    await once(socket, 'connect');
    const hello = await request('hello', { clientVersion: 'fixture', protocol: 1, kind: 'headless',
      interactionKinds: ['form'], target: { kind: 'isolated', runtimeDir: runtime, fixtureRoot: directory } });
    const created = await request('sessions.create', { cwd });
    await request('attach', { expected: hello.identity }, created.sessionId);
    socket.on('error', () => {});
    return socket;
  } catch (error) {
    socket.destroy();
    throw error;
  }
}

async function record(name, { remove = false, term = true, attached = false } = {}) {
  const root = mkdtempSync(join(realpathSync('/tmp'), 'c1-test-'));
  const directory = join(root, 'r');
  const agent = join(directory, 'agent');
  const runtime = join(directory, 'runtime');
  const home = join(root, 'h');
  const tmp = join(root, 't');
  const work = join(root, 'w');
  const logs = [];
  let child;
  let closed;
  let socket;
  try {
    for (const dir of [directory, agent, home, tmp, work]) mkdirSync(dir, { mode: 0o700 });
    writeFileSync(join(agent, 'models.json'), JSON.stringify({ providers: { fixture: {
      baseUrl: 'http://127.0.0.1:1/v1', api: 'openai-completions', apiKey: 'fixture', models: [
        { id: 'script', name: 'Script', reasoning: false, input: ['text'], contextWindow: 128000, maxTokens: 4096,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } },
      ],
    } } }), { mode: 0o600 });
    writeFileSync(join(agent, 'settings.json'), JSON.stringify({ defaultProvider: 'fixture', defaultModel: 'script' }), { mode: 0o600 });
    const target = JSON.stringify({ kind: 'isolated', directory, namespaceId: 'shutdown', storeRoots: [directory] });
    child = spawn(binary ?? process.execPath, [...(binary ? [] : [tsDaemon]), target, '--foreground'], {
      cwd: work, env: { HOME: home, TMPDIR: tmp, FELAN_AGENT_DIR: agent, FELAN_DAEMON_FIXTURE_HOST_IO: '1',
        PI_OFFLINE: '1', FELAN_SKIP_VERSION_CHECK: '1', ...offlineEnvironment(root) }, stdio: ['ignore', 'pipe', 'pipe'],
    });
    closed = once(child, 'close');
    let exit;
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', data => { stdout += data; });
    child.stderr.on('data', data => { stderr += data; });
    child.once('exit', (code, signal) => { exit = { code, signal }; });
    assert.notEqual(await until(() => exit || stdout.includes(': ready\n'), 20_000), null, `${name}: no readiness`);
    assert.equal(exit, undefined, `${name}: ${stderr}`);
    for (const stream of ['stdout', 'stderr']) logs.push(openSync(join(runtime, `${stream}.log`), 'r'));
    if (attached) socket = await attach(directory, work);
    let afterRemovalMs = null;
    if (remove) {
      rmSync(runtime, { recursive: true });
      afterRemovalMs = await until(() => exit, observationMs);
    }
    let afterTermMs = null;
    let sentTerm = false;
    if (term && !exit) {
      sentTerm = child.kill('SIGTERM');
      afterTermMs = await until(() => exit, observationMs);
    }
    if (exit) await closed;
    const diagnostics = logs.map(fd => readFileSync(fd, 'utf8').trim().split('\n').filter(Boolean).map(line => {
      try {
        const row = JSON.parse(line);
        return Object.fromEntries(Object.entries(row).filter(([key]) => !['timestamp', 'since', 'pid', 'stack'].includes(key)));
      } catch { return line; }
    }));
    return { name, afterRemovalMs, sentTerm, afterTermMs, exit: exit ?? null, stdout, stderr,
      runtimeStdout: diagnostics[0], runtimeStderr: diagnostics[1] };
  } finally {
    socket?.destroy();
    if (child) {
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
      await closed;
    }
    for (const fd of logs) closeSync(fd);
    rmSync(root, { recursive: true, force: true });
  }
}

const cases = [];
cases.push(await record('term_idle'));
cases.push(await record('remove_runtime_idle', { remove: true, term: false }));
cases.push(await record('term_after_runtime_removal', { remove: true }));
cases.push(await record('term_attached_idle', { attached: true }));
console.log(JSON.stringify({ observationMs, cases }, null, 2));

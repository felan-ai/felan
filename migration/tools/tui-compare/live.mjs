import { offlineEnvironment } from '../offline-environment.mjs';
// Live check: one short paid prompt through a real provider on each daemon, inside the tool's sandbox.
// The user allowed real credentials for testing on 2026-12-02 (ADR-024). Credential values are never printed.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { userInfo } from 'node:os';
import { join } from 'node:path';
import { parseArgs, promisify } from 'node:util';
import { setTimeout as sleep } from 'node:timers/promises';
import { hostConfig, reserve, roots, safe, stage } from './fixture.mjs';

const exec = promisify(execFile);
// A refresh inside the sandbox rotates the refresh token and can invalidate the real login.
const EXPIRY_MARGIN_MS = 90 * 60 * 1000;

function seed(provider) {
  const stored = JSON.parse(readFileSync(join(userInfo().homedir, '.felan', 'auth.json'), 'utf8'))[provider];
  assert(stored && typeof stored === 'object', `No stored credential for ${provider}`);
  if (stored.type === 'oauth') {
    assert(Number.isFinite(stored.expires) && stored.expires - Date.now() > EXPIRY_MARGIN_MS,
      `The ${provider} login expires within 90 minutes. Refusing: a refresh in the sandbox could invalidate the real login.`);
  }
  return JSON.stringify({ [provider]: stored });
}

async function survivors(root) {
  const { stdout } = await exec('/bin/ps', ['-axww', '-o', 'pid=,command=']);
  return stdout.split('\n').filter(line => line.includes(root)).map(line => Number(/^\s*(\d+)/.exec(line)[1]));
}

// Runs inside the sandbox from the staged build: one host operation over the daemon's local socket.
const OPERATION_CLIENT = `
import { createHash, randomBytes } from 'node:crypto';
import { connectLocalIpc } from './apps/daemon/dist/daemon/ipc.js';
import { protocolTarget, resolveDaemonTarget } from './apps/daemon/dist/daemon/target.js';
import { FELAN_VERSION } from './apps/felan/dist/version.js';
const [directory, op] = process.argv.slice(2);
const id = () => {
  const b = randomBytes(16); b.writeUIntBE(Date.now(), 0, 6); b[6] = 0x70 | b[6] & 15; b[8] = 0x80 | b[8] & 63;
  const s = b.toString('hex');
  return [s.slice(0, 8), s.slice(8, 12), s.slice(12, 16), s.slice(16, 20), s.slice(20)].join('-');
};
// The same target the CLI derives from --daemon-runtime (clientDaemonTarget in apps/felan).
const namespaceId = 'cli-' + createHash('sha256').update(directory).digest('hex').slice(0, 32);
const resolved = resolveDaemonTarget({ kind: 'isolated', directory, namespaceId, storeRoots: [directory] });
const socket = await connectLocalIpc(resolved);
socket.setEncoding('utf8');
const waiting = new Map();
let pending = '';
socket.on('data', text => {
  pending += text;
  for (let n; (n = pending.indexOf('\\n')) !== -1; pending = pending.slice(n + 1)) {
    const frame = JSON.parse(pending.slice(0, n));
    waiting.get(frame.re)?.(frame);
  }
});
const call = (op, params) => new Promise((resolve, reject) => {
  const frame = { v: 1, id: id(), op, params };
  waiting.set(frame.id, resolve);
  setTimeout(() => reject(Error(op + ' timed out')), 60000).unref();
  socket.write(JSON.stringify(frame) + '\\n');
});
const hello = await call('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless', interactionKinds: ['form'], capabilities: [], target: protocolTarget(resolved) });
if (hello.outcome !== 'accepted') throw Error('hello: ' + JSON.stringify(hello).slice(0, 300));
console.log(JSON.stringify(await call(op, {})));
socket.destroy();
`;

// Shape of a result with numbers replaced by "n", so two readings taken seconds apart compare equal.
function shape(value) {
  if (typeof value === 'number') return 'n';
  if (Array.isArray(value)) return value.map(shape);
  if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, shape(v)]));
  return value;
}

async function run(kind, index, build, auth, options) {
  const saved = reserve(roots[index]), root = saved.directory;
  const rt = join(root, 'rt'), agent = join(rt, 'agent'), work = join(root, 'work');
  const env = {
    ...offlineEnvironment(root, { path: `${build.directory}:/usr/bin:/bin` }), LANG: 'en_US.UTF-8', LC_ALL: 'en_US.UTF-8', TZ: 'UTC', TERM: 'dumb', SHELL: '/bin/sh',
    HOME: join(root, 'home'), TMPDIR: join(root, 'tmp'), FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent,
    XDG_CONFIG_HOME: join(root, 'config'), XDG_CACHE_HOME: join(root, 'cache'), XDG_DATA_HOME: join(root, 'data'),
    XDG_RUNTIME_DIR: join(root, 'run'), PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_SKIP_VERSION_CHECK: '1',
    FELAN_COMPARE_SLOT: process.env.FELAN_COMPARE_SLOT ?? '',
  };
  if (kind === 'rust') {
    env.NODE_OPTIONS = `--import=${join(build.directory, 'rust-daemon/register.mjs')}`;
    env.FELAN_TUI_RUST_DAEMON = safe(realpathSync(options.binary));
  }
  Object.values(env).forEach(safe);
  for (const p of [work, agent, env.HOME, env.TMPDIR, env.XDG_CONFIG_HOME, env.XDG_CACHE_HOME, env.XDG_DATA_HOME, env.XDG_RUNTIME_DIR]) {
    mkdirSync(p, { recursive: true, mode: 0o700 });
  }
  copyFileSync(options.host.file, join(agent, 'host.json'));
  // The sandbox cannot run /bin/ps, which the foreground bash tool needs on macOS, so tool checks use read.
  writeFileSync(join(work, 'note.txt'), 'violet-bicycle-7\n');
  const authFile = join(agent, 'auth.json');
  writeFileSync(authFile, auth, { mode: 0o600 });
  writeFileSync(join(agent, 'settings.json'), JSON.stringify({ defaultProvider: options.provider, defaultModel: options.model, defaultThinkingLevel: 'low' }), { mode: 0o600 });
  const sandboxed = (args, timeout) => exec('/usr/bin/sandbox-exec', ['-f', build.profile, build.node, build.cli, ...args],
    { cwd: work, env, timeout, killSignal: 'SIGKILL', maxBuffer: 32 << 20 });
  const result = { daemon: kind };
  const started = performance.now();
  try {
    if (options.op) {
      await sandboxed(['daemon', 'start', '--daemon-runtime', rt], 60000);
      const { stdout } = await exec('/usr/bin/sandbox-exec', ['-f', build.profile, build.node, join(build.directory, 'live-op.mjs'), rt, options.op],
        { cwd: build.directory, env, timeout: 90000, killSignal: 'SIGKILL', maxBuffer: 8 << 20 });
      const frame = JSON.parse(stdout.trim().split('\n').at(-1));
      Object.assign(result, { ok: frame.outcome === 'accepted', ms: Math.round(performance.now() - started), outcome: frame.outcome,
        error: frame.error && JSON.stringify(frame.error).slice(0, 300), reply: frame.result });
      return result;
    }
    const { stdout } = await sandboxed(['--daemon-runtime', rt, '--mode', 'json', options.prompt], 240000);
    let text = '', usage, stop, error;
    for (const line of stdout.split('\n')) {
      if (!line.startsWith('{')) continue;
      let event;
      try { event = JSON.parse(line); } catch { continue; }
      const inner = event.assistantMessageEvent;
      if (inner?.type === 'text_delta') text += inner.delta;
      if (event.usage?.totalTokens) usage = event.usage;
      const message = event.message ?? inner?.message;
      if (message?.role === 'assistant') {
        if (message.usage?.totalTokens) usage = message.usage;
        stop = message.stopReason ?? stop;
        error = message.errorMessage ?? error;
      }
    }
    Object.assign(result, { ok: !error && text.trim().length > 0, ms: Math.round(performance.now() - started), text: text.trim().slice(0, 80),
      stop, error: error?.slice(0, 200), input: usage?.input, output: usage?.output, cacheRead: usage?.cacheRead, total: usage?.totalTokens });
  } catch (e) {
    Object.assign(result, { ok: false, ms: Math.round(performance.now() - started), error: String(e.stderr || e.message).replace(/\s+/g, ' ').slice(0, 300) });
  } finally {
    try { await sandboxed(['daemon', 'stop', '--daemon-runtime', rt], 15000); } catch { /* reported through survivors */ }
    for (let i = 0; i < 30 && (await survivors(root)).length; i++) await sleep(100);
    const left = await survivors(root);
    if (left.length) {
      result.survivors = left.length;
      for (const signal of ['SIGTERM', 'SIGKILL']) {
        for (const pid of await survivors(root)) { try { process.kill(pid, signal); } catch { /* gone */ } }
        await sleep(1500);
        if (!(await survivors(root)).length) break;
      }
    }
    // A changed file means the daemon refreshed the login in the sandbox. The real login may then need /login.
    result.credentialChanged = !existsSync(authFile) || readFileSync(authFile, 'utf8') !== auth;
    rmSync(authFile, { force: true });
    saved.remove();
  }
  return result;
}

const { values } = parseArgs({ options: {
  provider: { type: 'string' }, model: { type: 'string' }, 'host-config': { type: 'string' }, op: { type: 'string' },
  prompt: { type: 'string', default: 'Reply with exactly one word: pong' }, pair: { type: 'string', default: 'ts,rust' },
} });
assert(values.provider && (values.model || values.op), 'Usage: live.mjs --provider <id> (--model <id> | --op host.subscriptions) [--pair ts,rust] [--host-config <file>]');
assert(!values.op || values.op === 'host.subscriptions', 'The only supported operation is host.subscriptions');
assert(!values.prompt.startsWith('-') && values.prompt.length <= 200, 'Keep the prompt short');
for (const root of roots) assert(!existsSync(root), `Refusing existing ${root}`);
process.umask(0o077);
const options = { ...values, host: hostConfig(values['host-config']), binary: process.env.FELAN_TUI_RUST_DAEMON ?? '/tmp/felan-rust-target/parent/release/felan-daemon' };
const auth = seed(values.provider);
const build = stage();
if (values.op) writeFileSync(join(build.directory, 'live-op.mjs'), OPERATION_CLIENT, { flag: 'wx' });
const results = [];
try {
  for (const [index, kind] of values.pair.split(',').entries()) {
    assert(['ts', 'rust'].includes(kind) && index < 2, 'Expected --pair with ts and rust');
    results.push(await run(kind, index, build, auth, options));
  }
} finally { build.remove(); }
for (const r of results) console.log(JSON.stringify(r));
if (values.op && results.length === 2 && results.every(r => r.ok)) {
  const [a, b] = results.map(r => JSON.stringify(shape(r.reply)));
  console.log(a === b ? 'Both daemons returned the same structure.' : 'The structures differ.');
  if (a !== b) process.exitCode = 1;
}
if (results.some(r => r.credentialChanged)) console.error(`The ${values.provider} credential changed in the sandbox. The real login may need /login.`);
if (results.some(r => !r.ok || r.credentialChanged)) process.exitCode = 1;

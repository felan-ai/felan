import { offlineEnvironment } from '../offline-environment.mjs';
import { fork, spawn, spawnSync } from 'node:child_process';
import { chownSync, closeSync, existsSync, lstatSync, mkdirSync, mkdtempSync, openSync, copyFileSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as sleep } from 'node:timers/promises';
import { compare, baselines, pairs } from './compare.mjs';
import { inspect, memory } from './driver.mjs';
import { files, metadata, rows } from './state.mjs';

const work = '/work';
const base = '/base/store';
const output = '/out';
const uid = 1000;
const gid = 1000;
const socket = `/tmp/felan-${uid}-daemon-v1/production/ipc.sock`;

function command(program, args) {
  const result = spawnSync(program, args, { stdio: 'ignore' });
  if (result.status !== 0) throw new Error(`${program} failed`);
}

function socketBroker() {
  const broker = fork(fileURLToPath(new URL('./socket-broker.mjs', import.meta.url)), [socket], {
    uid, gid, env: {}, stdio: ['ignore', 'ignore', 'ignore', 'ipc'],
  });
  let next = 0;
  const pending = new Map();
  function failed() {
    for (const complete of pending.values()) complete();
  }
  broker.on('message', (message, handle) => {
    const complete = pending.get(message.id);
    if (complete) complete(handle);
    else handle?.destroy();
  });
  broker.on('error', failed);
  broker.on('disconnect', failed);
  return {
    connect(signal) {
      signal.throwIfAborted();
      const id = next++;
      return new Promise((resolve, reject) => {
        const finish = handle => {
          pending.delete(id);
          signal.removeEventListener('abort', abort);
          if (handle) resolve(handle);
          else reject(signal.reason ?? new Error('Production socket connection failed'));
        };
        const abort = () => finish();
        pending.set(id, finish);
        signal.addEventListener('abort', abort, { once: true });
        broker.send(id, error => { if (error) finish(); });
      });
    },
    close() { if (broker.connected) broker.disconnect(); },
  };
}

async function snapshot(agent) {
  rows(agent, join(output, 'rows.jsonl'));
  await files(agent, join(output, 'files.jsonl'));
}

async function run(kind, timeout, preserve, limit) {
  const stats = { phase: 'preparation', peakKiB: null, startedAt: new Date().toISOString() };
  const start = performance.now();
  let overlay = false, agent, scratch;
  try {
    const source = metadata(base);
    agent = source.agent;
    const home = dirname(agent);
    if (!existsSync(home)) {
      mkdirSync(dirname(home), { recursive: true, mode: 0o755 });
      mkdirSync(home, { mode: 0o700 });
      command('chown', [`${uid}:${gid}`, home]);
    }
    const owner = lstatSync(home);
    if (!owner.isDirectory() || owner.uid !== uid || existsSync(agent)) throw new Error('Production location not private to the container user');
    // A copy of a real store comes with the list of its working directories that still exist where it was taken.
    // The others stay absent here, as they are for a daemon there.
    const listed = '/base/existing-directories.json';
    const existing = existsSync(listed) ? new Set(JSON.parse(readFileSync(listed, 'utf8'))) : undefined;
    stats.workspaces = { named: source.workspaces.size, created: 0 };
    for (const cwd of source.workspaces) {
      if (cwd === agent || cwd.startsWith(agent + '/')) continue;
      if (existing && !existing.has(cwd)) continue;
      stats.workspaces.created++;
      if (!existsSync(cwd)) {
        mkdirSync(cwd, { recursive: true });
        command('chown', [`${uid}:${gid}`, cwd]);
      } else if (!lstatSync(cwd).isDirectory()) throw new Error('Working directory not a directory');
    }
    // Sessions name extension files outside the store. Those that exist where the copy was taken get an
    // extension that does nothing, so the original can open the session. The Rust daemon loads none (I-002).
    const extensions = '/base/existing-extension-files.json';
    stats.extensions = 0;
    if (existsSync(extensions)) {
      for (const file of JSON.parse(readFileSync(extensions, 'utf8'))) {
        if (file.startsWith(agent + '/') || existsSync(file)) continue;
        mkdirSync(dirname(file), { recursive: true });
        writeFileSync(file, 'export default function () {}\n', { mode: 0o644 });
        stats.extensions++;
      }
    }
    mkdirSync(agent, { mode: 0o700 });
    const upper = '/tmp/f0-upper', overlayWork = '/tmp/f0-overlay-work';
    mkdirSync(upper, { mode: 0o700 });
    mkdirSync(overlayWork, { mode: 0o700 });
    overlay = spawnSync('mount', ['-t', 'overlay', 'overlay', '-o', `lowerdir=${base},upperdir=${upper},workdir=${overlayWork}`, agent], { stdio: 'ignore' }).status === 0;
    if (!overlay) command('cp', ['-a', '--reflink=auto', base + '/.', agent]);
    stats.storage = overlay ? 'overlay, changes checked by digest' : 'copy with file digests, overlay mount unavailable';
    stats.phase = 'launch';
    const target = JSON.stringify({ kind: 'production', agentDir: agent, storeRoots: [] });
    const args = [target, '--foreground', '--host-config', `${work}/original/apps/felan/src/host.json`];
    scratch = mkdtempSync('/tmp/felan-offline-');
    const env = {
      LANG: 'en_US.UTF-8', TZ: 'UTC', HOME: home, TMPDIR: '/tmp',
      FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent,
    };
    // An experiment may set variables for the Rust daemon only, for instance the allocator's tunables.
    const extra = kind === 'rust' ? (process.env.RUST_DAEMON_ENV ?? '').split(' ').filter(Boolean) : [];
    for (const pair of extra) env[pair.slice(0, pair.indexOf('='))] = pair.slice(pair.indexOf('=') + 1);
    Object.assign(env, offlineEnvironment(scratch, { path: '/usr/local/bin:/usr/bin:/bin' }));
    for (const path of [scratch, join(scratch, 'offline-bin'), ...['claude', 'agy'].map(cli => join(scratch, 'offline-bin', cli))]) {
      chownSync(path, uid, gid);
    }
    if (extra.length) stats.daemonEnv = extra;
    if (Number(process.env.SESSION_PACE_MS)) stats.paceMs = Number(process.env.SESSION_PACE_MS);
    const log = openSync(join(output, 'daemon.log'), 'w', 0o600);
    let daemon;
    try {
      daemon = kind === 'ts' ? spawn('node', [`${work}/original/apps/felan/dist/daemon-host.js`, ...args], { cwd: home, env, uid, gid, stdio: ['ignore', log, log] })
        : spawn(`${work}/felan-daemon`, args, { cwd: home, env, uid, gid, stdio: ['ignore', log, log] });
    } finally { closeSync(log); }
    let stopped;
    const exit = new Promise(resolve => {
      daemon.once('error', () => { stopped = { code: null }; resolve(stopped); });
      daemon.once('exit', (code, signal) => { stopped = { code, signal }; resolve(stopped); });
    });
    const sample = () => {
      const { peakKiB } = memory(daemon.pid);
      if (peakKiB !== null) stats.peakKiB = Math.max(peakKiB, stats.peakKiB ?? 0);
    };
    const sampler = setInterval(sample, 250).unref();
    try {
      const deadline = AbortSignal.timeout(60000);
      while (!existsSync(socket)) {
        if (stopped) throw new Error('Daemon exited before the socket was ready');
        await sleep(50, undefined, { signal: deadline });
      }
      stats.phase = 'read';
      const broker = socketBroker();
      try { Object.assign(stats, await inspect(broker.connect, output, daemon.pid, timeout, limit)); }
      finally { broker.close(); }
      stats.phase = 'stop';
    } finally {
      sample();
      if (!stopped) daemon.kill('SIGTERM');
      const result = stopped ?? await Promise.race([exit, sleep(30000, undefined, { ref: false })]);
      if (!result) { daemon.kill('SIGKILL'); await exit; }
      clearInterval(sampler);
      daemon.unref();
    }
    // How the daemon ended says whether it stopped, failed or was killed, for instance for memory.
    stats.daemonExit = stopped;
    if (stopped.code !== 0) throw new Error('Daemon did not exit cleanly');
    stats.phase = 'snapshot';
    await snapshot(agent);
    if (preserve) command('cp', ['-a', '--reflink=auto', agent, join(output, 'store')]);
    // A later run on this store needs the same working directories and extension files as this one had.
    if (preserve) {
      for (const list of [listed, extensions]) if (existsSync(list)) command('cp', ['-a', list, output]);
    }
    stats.phase = 'complete';
  } catch (error) {
    writeFileSync(join(output, 'private-error.log'), String(error.stack ?? error), { mode: 0o600 });
  } finally {
    if (scratch) rmSync(scratch, { recursive: true });
    if (overlay) command('umount', [agent]);
    stats.elapsedMs = Math.round(performance.now() - start);
    writeFileSync(join(output, 'run.json'), JSON.stringify(stats), { mode: 0o600 });
  }
  return stats.phase === 'complete' ? 0 : 2;
}

async function exportReport(selected, planted) {
  const inputs = planted ? { ...baselines, 'ts-planted': 'planted' } : baselines;
  const comparisons = planted ? [...pairs, ['ts-1', 'ts-planted']] : pairs;
  const names = new Set([...Object.keys(inputs), ...Object.values(inputs)]);
  const dirs = Object.fromEntries([...names].map(name => [name, `/inputs/${name}`]));
  const status = await compare(dirs, join(output, 'report.md'), selected, comparisons, inputs);
  for (const name of Object.keys(inputs)) {
    for (const file of ['digests.jsonl', 'timing.jsonl', 'run.json']) {
      if (existsSync(join(dirs[name], file))) copyFileSync(join(dirs[name], file), join(output, `${name}.${file}`));
    }
  }
  return status;
}

try {
  const [action, ...args] = process.argv.slice(2);
  if (action === 'baseline') {
    metadata(join(output, 'store'));
    await snapshot(join(output, 'store'));
  } else if (action === 'run') {
    process.exitCode = await run(args[0], Number(args[1]), args[2] === 'preserve', args[3] ? Number(args[3]) : Infinity);
  } else if (action === 'compare') {
    process.exitCode = await exportReport(args.length > 1 ? args.slice(1) : undefined, args[0] === 'planted');
  } else throw new Error('Unknown action');
} catch (error) {
  if (existsSync(output)) writeFileSync(join(output, 'private-error.log'), String(error.stack ?? error), { mode: 0o600 });
  process.stderr.write('Store comparison container action failed.\n');
  process.exitCode = 2;
}

import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, rmdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { parseArgs, promisify } from 'node:util';
import { fixture, hostConfig, reserve, roots, rustClientPath, stage, tmp } from '../../fixture.mjs';
import { launchHistory } from '../v12c.mjs';
import { compareSlot } from '../../../compare-slot.mjs';

const exec = promisify(execFile);
const { values } = parseArgs({ options: {
  pair: { type: 'string', default: 'ts,ts' },
  clients: { type: 'string', default: 'ts,ts' },
  scenario: { type: 'string', multiple: true },
  record: { type: 'boolean' },
} });
const references = new Map([
  [launchHistory.id, new URL('./launch-history.json', import.meta.url)],
  ['client-log', new URL('./client.json', import.meta.url)],
]);
const cases = [launchHistory.id, 'client-log', 'client-log-unwritable'];
const selected = values.scenario ?? cases;
assert(selected.every(id => cases.includes(id)), `Choose a scenario from ${cases.join(', ')}`);
assert(['ts,ts', 'ts,rust'].includes(values.pair));
assert(values.clients === 'ts,rust' || values.pair === 'ts,ts', 'Self launch needs a Rust client');
assert(!values.record || (values.clients === 'ts,ts' && values.pair === 'ts,ts' && selected.some(id => references.has(id))));
const rust = rustClientPath(values.clients, process.env.FELAN_TUI_RUST_CLIENT);
const host = hostConfig();
const pair = values.pair.split(',');
const clients = values.clients.split(',');
let interrupted;
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => { interrupted = signal; });
const checkSignal = () => { if (interrupted) throw Error(interrupted); };
process.title = 'node migration/tools/tui-compare/run.mjs launch and log fixtures';
process.umask(0o022);

async function waitFor(probe, description, honorSignal = true) {
  const end = performance.now() + 15000;
  do {
    if (honorSignal) checkSignal();
    const result = await probe();
    if (result) return result;
    await sleep(60);
  } while (performance.now() < end);
  throw Error(`Timed out waiting for ${description}`);
}

function readLog(file) {
  const text = readFileSync(file, 'utf8');
  assert(text.endsWith('\n'), 'Expected complete JSONL records after clean exit');
  const rows = text.slice(0, -1).split('\n').map(line => JSON.parse(line));
  const mode = path => lstatSync(path).mode & 0o777;
  const records = rows.map(row => {
    assert.equal(new Date(row.time).toISOString(), row.time);
    assert(Number.isInteger(row.pid) && row.pid > 0);
    for (const key of ['instanceId', 'session']) {
      if (key in row) assert.match(row[key], /^[0-9a-f-]{36}$/i);
    }
    if ('durationMs' in row) assert(Number.isFinite(row.durationMs) && row.durationMs >= 0);
    return Object.fromEntries(Object.entries(row).map(([key, value]) => [key, {
      time: '<time>', pid: '<pid>', instanceId: '<instance>', session: '<session>', durationMs: '<duration>',
    }[key] ?? value]));
  });
  assert(rows.every(row => row.pid === rows[0].pid), 'Expected one client process');
  return { fileMode: mode(file), directoryMode: mode(dirname(file)), records };
}

async function run(id, side, build) {
  const saved = reserve(roots[side]);
  let s, ran = false;
  let mux, daemon;
  try {
    const history = id === launchHistory.id;
    s = await fixture(saved, pair[side], build, {}, 'self', host, clients[side]);
    if (history) rmSync(join(s.agent, 'models.json'));
    const logParent = join(s.rt, 'client/storage');
    if (id === 'client-log-unwritable') {
      mkdirSync(join(s.rt, 'client'));
      writeFileSync(logParent, 'not a directory\n', { flag: 'wx' });
    }
    const log = join(logParent, 'agent/logs/client.jsonl');
    const socket = join(s.root, 'tmux.sock');
    const endpoint = join(s.rt, 'runtime/ipc.sock');
    const profile = join(s.root, 'isolated.sb');
    const unix = side => [socket, endpoint].map(path => `(${side} unix-socket (path ${JSON.stringify(path)}))`).join(' ');
    writeFileSync(profile, `${readFileSync(s.profile, 'utf8')}
(deny network*)
(allow network-bind network-inbound ${unix('local')})
(allow network-outbound ${unix('remote')})
`);
    const cmd = async (bin, ...args) => (await exec('/usr/bin/sandbox-exec', ['-f', profile, bin, ...args], {
      cwd: s.workspace, env: s.env, timeout: 8000,
    })).stdout;
    const config = join(s.root, 'tmux.conf');
    writeFileSync(config, 'set -g status off\nset -g remain-on-exit on\n');
    mux = (...args) => cmd('/opt/homebrew/bin/tmux', '-S', socket, '-f', config, ...args);
    daemon = (...args) => cmd(s.client[0], ...s.client.slice(1), 'daemon', ...args, '--daemon-runtime', s.rt);
    const pane = 'test:0.0';
    const keys = (...tokens) => mux('send-keys', '-t', pane, '--', ...tokens);
    const capture = () => mux('capture-pane', '-p', '-t', pane);
    const state = format => mux('display-message', '-p', '-t', pane, format).then(output => output.trim());
    ran = true;
    await mux('new-session', '-d', '-x', '120', '-y', '40', '-s', 'test', '-c', s.workspace, '--', '/usr/bin/env', '-i',
      ...Object.entries(s.env).map(([key, value]) => `${key}=${value}`), ...s.client, '--daemon-runtime', s.rt, ...(history ? launchHistory.args : []));
    let last;
    const screen = (predicate, description) => waitFor(async () => {
      last = await capture();
      assert.notEqual(await state('#{pane_dead}'), '1', last);
      if (last.includes('Manage optional extensions') && last.includes('Esc decide later')) await keys('Escape');
      return predicate(last);
    }, description).catch(error => { throw Error(`${error.message}\n${last}`); });
    if (history) {
      await screen(pane => pane.includes('Select authentication method:'), 'startup login');
      await keys('Escape');
      await launchHistory.check({ screen, keys });
    } else {
      await screen(async () => existsSync(endpoint) && JSON.parse(await daemon('status', '--json')).attachments === 1, 'one attachment');
    }
    await keys('C-d');
    await waitFor(async () => await state('#{pane_dead}') === '1', 'clean client exit');
    assert.equal(await state('#{pane_dead_status}'), '0', await capture());
    assert.equal(JSON.parse(await daemon('status', '--json')).attachments, 0);
    s.model.verify();
    if (id === 'client-log-unwritable') {
      assert.equal(readFileSync(logParent, 'utf8'), 'not a directory\n');
      assert(!existsSync(log));
      return;
    }
    return readLog(log);
  } catch (error) {
    if (s) {
      for (const [label, path] of [
        ['client diagnostics', 'client/storage/agent/logs/client.jsonl'], ['daemon stderr', 'runtime/stderr.log'],
      ]) {
        const file = join(s.rt, path);
        if (existsSync(file)) console.error(`${label}: ${readFileSync(file, 'utf8').trimEnd()}`);
      }
    }
    throw Error(`${id}, ${clients[side]} client and ${pair[side]} daemon: ${error.message}`);
  } finally {
    s?.model.close();
    if (ran) {
      if (existsSync(join(s.root, 'tmux.sock'))) await mux('kill-server').catch(() => {});
      if (existsSync(join(s.rt, 'runtime/ipc.sock'))) await daemon('stop', '--force').catch(() => {});
      const survivors = async () => (await exec('/bin/ps', ['-axww', '-o', 'pid=,command='])).stdout.split('\n')
        .filter(line => line.includes(`${s.root}/`)).map(line => Number(/^\s*(\d+)/.exec(line)[1]));
      try {
        await waitFor(async () => (await survivors()).length === 0, 'fixture processes to exit', false);
      } catch (error) {
        for (const pid of await survivors()) {
          try { process.kill(pid, 'SIGKILL'); } catch (error) { if (error.code !== 'ESRCH') throw error; }
        }
        await waitFor(async () => (await survivors()).length === 0, 'killed fixture processes to exit', false);
        throw error;
      }
    }
    saved.remove();
  }
}

// The native daemon requires the parent of its runtime directory to be a direct child of /tmp.
if (!compareSlot()) roots.splice(0, roots.length, ...['a', 'b'].map(side => {
  const root = mkdtempSync(join(tmp, `felan-logs-${side}-`));
  rmdirSync(root);
  return root;
}));
let build;
try {
  build = stage(rust);
  for (const id of selected) {
    checkSignal();
    try {
      const a = await run(id, 0, build);
      const b = await run(id, 1, build);
      assert.deepEqual(b, a, id);
      const reference = references.get(id);
      if (reference) {
        if (values.record) writeFileSync(reference, JSON.stringify(a, null, 2) + '\n');
        else assert.deepEqual(a, JSON.parse(readFileSync(reference, 'utf8')), 'Original log changed');
      }
      console.log(`PASS ${id} with clients ${values.clients} and daemons ${values.pair}${a ? `, ${a.records.length} records` : ''}`);
    } catch (error) {
      if (roots.some(path => existsSync(path))) throw error;
      console.error(`FAIL ${id}: ${error.message}`);
      process.exitCode = 1;
    }
  }
} finally {
  build?.remove();
}

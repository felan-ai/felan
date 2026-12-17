import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { appendFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { parseArgs, promisify } from 'node:util';
import { setTimeout as sleep } from 'node:timers/promises';
import { mcpFixture } from '../session-compare/mcp-fixture.mjs';
import { webFixture } from '../session-compare/web-fixture.mjs';
import { checkpointDifferences, compare, strip } from './normalize.mjs';
import { fixture, hostConfig, reserve, roots, rustClientPath, safe, stage, tmp, walMode } from './fixture.mjs';
import { initialArguments, launchReady, validate } from './validate.mjs';
import { scenariosForHost } from './scenarios/catalog.mjs';

const exec = promisify(execFile), tmux = '/opt/homebrew/bin/tmux';
const json = (file, value) => writeFileSync(file, JSON.stringify(value, null, 2) + '\n');
let interrupted;
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => { interrupted = signal; });
function checkSignal() { if (interrupted) throw Error(interrupted); }
async function cmd(bin, args, side, timeout = 8000) {
  side.check();
  [bin, ...args].forEach(safe);
  if (bin !== '/bin/ps') { args = ['-f', safe(side.profile), bin, ...args]; bin = '/usr/bin/sandbox-exec'; }
  return (await exec(bin, args, { cwd: side.workspace, env: side.env, timeout, killSignal: 'SIGKILL', maxBuffer: 8 << 20 })).stdout;
}
const mux = (s, ...args) => cmd(tmux, ['-S', join(s.root, 'tmux.sock'), '-f', '/dev/null', ...args], s);
const capture = s => mux(s, 'capture-pane', '-p', '-e', '-t', s.pane);
const send = (s, ...keys) => mux(s, 'send-keys', '-t', s.pane, '--', ...keys);
async function launch(s, resume = false) {
  const name = `client${s.clientNumber = (s.clientNumber ?? 0) + 1}`;
  const args = initialArguments(s.scenario, resume);
  s.pane = `${name}:0.0`;
  await mux(s, 'new-session', '-d', '-x', '120', '-y', '40', '-s', name, '-c', s.workspace, '--', '/usr/bin/env', '-i',
    ...Object.entries(s.env).map(([k, v]) => `${k}=${v}`), ...s.client, '--daemon-runtime', s.rt, ...args);
  await mux(s, 'set-option', '-t', name, 'status', 'off');
  await mux(s, 'set-window-option', '-t', name, 'remain-on-exit', 'on');
  // tmux's default line for a dead pane ends with the time of death to the second, which differs between the two sides
  // when their clients exit on either side of a second boundary. The status and signal stay.
  await mux(s, 'set-window-option', '-t', name, 'remain-on-exit-format',
    'Pane is dead (#{?#{!=:#{pane_dead_status},},status #{pane_dead_status},}#{?#{!=:#{pane_dead_signal},},signal #{pane_dead_signal},})');
}
function hasSession(s) {
  const file = join(s.agent, 'daemon-control/control.sqlite');
  if (!existsSync(file) || !walMode(file)) return false;
  let db;
  try {
    db = new DatabaseSync(file, { readOnly: true });
    if (!db.prepare("SELECT 1 FROM sqlite_schema WHERE name='sessions'").get()) return false;
    s.sessionId = db.prepare('SELECT id FROM sessions LIMIT 1').get()?.id;
    return !!s.sessionId;
  }
  catch (error) {
    // SQLite reports busy and locked with extended codes too, such as busy during recovery.
    if ([5, 6].includes(error.errcode & 0xff) || /database is locked/.test(error.message)) return false;
    throw error;
  } finally { db?.close(); }
}
const onboarding = screen => screen.includes('Manage optional extensions') && screen.includes('Esc decide later');
// Each screen change with its time, so a checkpoint that differs shows how the screen got there.
function note(s, screen) {
  if (screen === s.noted) return;
  s.noted = screen;
  appendFileSync(join(s.artifacts, `timeline.${s.side}.txt`),
    `${Math.round(performance.now() - s.started)} ms\n${screen.trimEnd().split('\n').slice(-4).join('\n')}\n\n`);
}
const daemonCommand = (s, args, timeout) => cmd(s.client[0], [...s.client.slice(1), 'daemon', ...args, '--daemon-runtime', s.rt], s, timeout);
const daemonStatus = async s => JSON.parse(await daemonCommand(s, ['status', '--json']));
// The daemon stores the session row before the client has attached to it. Input sent in between reaches a client
// without a session: its command list has no extension commands and a prompt is not submitted. A first client also
// waits until the daemon reports no active work, because session creation counts as work in `/daemon status`.
async function ready(s, attachedBefore, marker) {
  const end = performance.now() + 60000;
  let status;
  do {
    checkSignal();
    const frame = await capture(s), screen = strip(frame);
    note(s, screen);
    if (screen.includes('Pane is dead') && (await mux(s, 'display-message', '-p', '-t', s.pane, '#{pane_dead}')).trim() === '1') break;
    if (marker && launchReady(screen, marker, hasSession(s))) {
      assert.equal(s.requests.length, 0, 'Client sent a model request before setup');
      s.firstLaunch = frame;
      return;
    }
    if (!marker && onboarding(screen)) {
      s.firstLaunch ??= frame;
      await send(s, 'Escape');
    } else if (!marker && screen.includes('Felan Code') && hasSession(s)) {
      status = await daemonStatus(s);
      if (attachedBefore === undefined ? status.attachments > 0 && status.activeTasks === 0 : status.attachments > attachedBefore) {
        await wait(s, { settle: true, timeoutMs: 3000 });
        s.firstLaunch ??= await capture(s);
        return;
      }
    }
    await sleep(120);
  } while (performance.now() < end);
  s.firstLaunch ??= await capture(s);
  s.startFailed = true;
  if (marker) {
    s.issues.push(`Client did not show ${JSON.stringify(marker)} before creating a session; no scenario input was sent.`);
    return;
  }
  s.issues.push(`Client did not attach to a session; no scenario input was sent. Last daemon status: ${JSON.stringify(status)}`);
}
async function wait(s, condition) {
  if ('ms' in condition) { await sleep(condition.ms); checkSignal(); return; }
  const end = performance.now() + condition.timeoutMs;
  let previous, changed;
  do {
    checkSignal();
    const screen = strip(await capture(s)), now = performance.now();
    note(s, screen);
    if (s.resuming && onboarding(screen)) { await send(s, 'Escape'); s.resuming = false; }
    if (condition.text && screen.toLowerCase().includes(condition.text.toLowerCase())) return;
    if (condition.idle || condition.settle) {
      if (previous !== screen) { previous = screen; changed = now; }
      const busy = /(?:working|thinking|generating|esc to (?:cancel|interrupt))/i.test(screen.trimEnd().split('\n').slice(-6).join('\n'));
      // The footer shows `savings …` until its first query returns. A screen with it is still loading, however long it stays unchanged.
      if (now - changed >= (condition.idle ? 700 : 450) && (!condition.idle || !busy) && !screen.includes('savings …')) return;
    }
    await sleep(95);
  } while (performance.now() < end);
  s.waits.push(condition);
  writeFileSync(join(s.artifacts, `wait-${s.waits.length}.${s.side}.txt`), strip(await capture(s)));
}
async function step(s, action) {
  if (s.startFailed) return;
  if ('text' in action || 'prompt' in action) {
    await mux(s, 'send-keys', '-t', s.pane, '-l', '--', action.text ?? action.prompt);
    if ('prompt' in action) await send(s, 'Enter');
  } else if (action.keys) await send(s, ...[action.keys].flat());
  else if (action.release) s.model.release(action.release);
  else if (action.resize) await mux(s, 'resize-window', '-t', s.pane, '-x', String(action.resize[0]), '-y', String(action.resize[1]));
  else if (action.wait) await wait(s, action.wait);
  else if (action.resume) {
    s.resuming = true;
    const attachedBefore = action.resume === 'fresh' ? (await daemonStatus(s)).attachments : undefined;
    await launch(s, action.resume);
    if (action.resume === 'fresh') await ready(s, attachedBefore);
  }
  else if (action.waitForEviction) {
    const db = new DatabaseSync(join(s.agent, 'daemon-control/control.sqlite'), { readOnly: true });
    try {
      const row = db.prepare('SELECT data FROM sessions WHERE id = ?'), end = performance.now() + 90000;
      while (JSON.parse(row.get(s.sessionId).data).residency !== 'evicted') {
        checkSignal(); assert(performance.now() < end, 'Session was not evicted'); await sleep(250);
      }
    } finally { db.close(); }
  }
}
async function both(sides, fn) {
  const results = await Promise.allSettled(sides.map(fn));
  for (const result of results) if (result.status === 'rejected') throw result.reason;
  return results.map(r => r.value);
}
async function processes(s) {
  const list = await cmd('/bin/ps', ['-axww', '-o', 'pid=,command='], s);
  return list.split('\n').filter(line => line.includes(s.root)).map(line => Number(/^\s*(\d+)/.exec(line)[1]));
}
async function shutdown(s, dir, keep) {
  const failures = [];
  s.model.close();
  if (existsSync(join(s.root, 'tmux.sock'))) {
    try { await mux(s, 'kill-server'); } catch (e) { if (!/no server running|Connection refused/.test(e.stderr)) failures.push(`tmux stop: ${e.stderr}`); }
  }
  if (s.launched) {
    try {
      const output = await daemonCommand(s, ['stop'], 12000);
      writeFileSync(join(dir, `${s.side}.stop.txt`), output);
    }
    catch (e) {
      failures.push(`daemon stop: ${e.stderr || e.code}`);
      try { await daemonCommand(s, ['stop', '--force'], 12000); }
      catch (force) { failures.push(`force stop: ${force.stderr || force.code}`); }
    }
  }
  let survivors;
  for (let i = 0; i < 30; i++) {
    survivors = await processes(s);
    if (!survivors.length) break;
    await sleep(100);
  }
  if (survivors.length) {
    // A daemon that ignores stop must not outlive the run. Only processes that name this fixture root are signalled.
    failures.push(`processes survived daemon stop and were signalled: ${survivors.join(',')}`);
    for (const signal of ['SIGTERM', 'SIGKILL']) {
      for (const pid of await processes(s)) { try { process.kill(pid, signal); } catch {} }
      for (let i = 0; i < 30 && (survivors = await processes(s)).length; i++) await sleep(100);
      if (!survivors.length) break;
    }
  }
  assert.equal(survivors.length, 0, `Refusing to delete live fixture ${s.root}; surviving PIDs: ${survivors.join(',')}`);
  s.stopped = true;
  if (keep) json(join(dir, `${s.side}.requests.json`), s.requests);
  if (keep || s.startFailed) {
    for (const file of ['stdout.log', 'stderr.log']) {
      const src = join(s.rt, 'runtime', file);
      if (existsSync(src)) writeFileSync(join(dir, s.side + '.' + file), readFileSync(src));
    }
    const early = join(s.root, 'rust-daemon.stderr.log');
    if (existsSync(early)) writeFileSync(join(dir, s.side + '.rust-daemon.stderr.log'), readFileSync(early));
  }
  return failures;
}
async function run(scenario, pair, clients, build, out, keep, binary, host) {
  const dir = join(out, scenario.id); mkdirSync(dir);
  const result = { id: scenario.id, pair, checkpoints: [], issues: [] }, reserved = [], sides = [];
  if (clients.includes('rust')) result.clients = clients;
  let web, mcp;
  try {
    if (scenario.mcpFixture) mcp = await mcpFixture(scenario.mcpFixture, pair.length);
    if (scenario.webFixture) web = await webFixture(scenario.webFixture, pair.length);
    for (const root of roots) reserved.push(reserve(root));
    for (const [index, saved] of reserved.entries()) {
      const s = await fixture(saved, pair[index], build, scenario, binary, host, clients[index]);
      s.scenario = scenario; s.processes = new Map(); s.executions = new Map(); s.artifacts = dir; s.waits = []; s.issues = []; s.started = performance.now(); sides.push(s);
    }
    await both(sides, async s => {
      s.launched = true;
      await launch(s);
      await ready(s, undefined, scenario.readyBeforeSession);
    });
    for (const action of scenario.steps) {
      checkSignal();
      if (action.checkpoint) {
        const frames = action.checkpoint === 'first-launch' ? sides.map(s => s.firstLaunch) : await both(sides, capture);
        for (const [i, frame] of frames.entries()) {
          const prefix = join(dir, `${action.checkpoint}.${sides[i].side}`);
          writeFileSync(prefix + '.ansi', frame); writeFileSync(prefix + '.txt', strip(frame));
        }
        for (const s of sides) if (!s.sessionId) hasSession(s);
        const options = { workingIndicatorFrame: scenario.workingIndicatorFrame === true,
          declaredDifferences: checkpointDifferences(scenario, action.checkpoint, pair, clients) };
        const entry = { checkpoint: action.checkpoint, ...compare(...frames, ...sides, options) };
        if (options.workingIndicatorFrame) entry.rules = ['working-indicator-frame'];
        for (const item of entry.declaredDifferences ?? []) {
          console.log(`declared difference applied (${action.checkpoint}): ${item.name}: ${item.reason}`);
        }
        json(join(dir, action.checkpoint + '.json'), entry); result.checkpoints.push(entry);
      } else await both(sides, s => step(s, action));
    }
    for (const s of sides) {
      result.issues.push(...s.issues.map(issue => `${s.side}: ${issue}`));
      for (const condition of s.waits) if (condition.onTimeout !== 'observe') result.issues.push(`${s.side}: wait timed out ${JSON.stringify(condition)}`);
      try { s.model.verify(); } catch (e) { result.issues.push(`${s.side}: ${e.message}`); }
    }
    web?.verify();
    mcp?.verify();
  } catch (e) { result.issues.push(e.message); }
  finally {
    web?.close();
    mcp?.close();
    for (const s of sides) {
      try { result.issues.push(...(await shutdown(s, dir, keep)).map(issue => `${s.side}: ${issue}`)); }
      catch (e) { result.issues.push(e.message); }
    }
    for (const saved of reserved) {
      const side = sides.find(s => s.root === saved.directory);
      if (!side?.launched || side.stopped) saved.remove();
    }
  }
  result.pass = !result.issues.length && result.checkpoints.length > 0 && result.checkpoints.every(c => c.match);
  json(join(dir, 'summary.json'), result);
  console.log(`${result.pass ? 'PASS' : 'FAIL'} ${scenario.id}: ${result.checkpoints.map(c => c.checkpoint + (c.match ? ' match' : ` ${c.kind} line ${c.line}: ${JSON.stringify(c.left)} vs ${JSON.stringify(c.right)}`)).join(', ')}${scenario.workingIndicatorFrame ? '; screen rule working-indicator-frame' : ''}${result.issues.length ? '; ' + result.issues.join('; ').replaceAll('\n', ' ') : ''}`);
  return result;
}
async function main() {
  const { values } = parseArgs({ options: { pair: { type: 'string', default: 'ts,rust' }, clients: { type: 'string', default: 'ts,ts' }, scenario: { type: 'string', multiple: true }, keep: { type: 'boolean' }, list: { type: 'boolean' }, 'host-config': { type: 'string' } } });
  assert(['ts,ts', 'ts,rust'].includes(values.pair), 'Expected --pair ts,ts or ts,rust');
  const pair = values.pair.split(','), clients = values.clients.split(',');
  const host = hostConfig(values['host-config']);
  const available = validate(scenariosForHost(host.kind));
  const selected = values.scenario ? available.filter(c => values.scenario.includes(c.id)) : available;
  for (const id of values.scenario ?? []) assert(selected.some(c => c.id === id), `Unknown scenario: ${id}`);
  if (values.list) {
    for (const scenario of selected) console.log(scenario.id);
    return;
  }
  const rustClient = rustClientPath(values.clients, process.env.FELAN_TUI_RUST_CLIENT);
  for (const root of roots) assert(!lstatSync(root, { throwIfNoEntry: false }), `Refusing existing ${root}`);
  process.umask(0o077);
  const binary = process.env.FELAN_TUI_RUST_DAEMON ?? '/tmp/felan-rust-target/parent/debug/felan-daemon';
  const out = safe(mkdtempSync(join(tmp, 'felan-tui-results-'))), results = [];
  console.error(`Artifacts: ${out}`);
  const build = stage(rustClient);
  try {
    for (const scenario of selected) {
      checkSignal();
      results.push(await run(scenario, pair, clients, build, out, values.keep, binary, host));
      if (roots.some(path => existsSync(path))) throw Error('Fixture cleanup incomplete; refusing next scenario');
    }
  } finally { json(join(out, 'summary.json'), results); build.remove(); }
  if (results.some(r => !r.pass)) process.exitCode = 1;
}
main().catch(e => { console.error(e.message); process.exitCode = 1; });

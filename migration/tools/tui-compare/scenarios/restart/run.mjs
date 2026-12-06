import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { existsSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { parseArgs, promisify } from 'node:util';
import { holdMessage, reply, setup } from '../../../../cli-cases/restart/fixture.mjs';

process.title = 'node migration/tools/tui-compare/run.mjs restart fixtures';
const exec = promisify(execFile);
const [mode, ...rest] = process.argv.slice(2);
const { values } = parseArgs({ args: rest, options: {
  scenario: { type: 'string', multiple: true }, 'client-cmd': { type: 'string' }, 'daemon-cmd': { type: 'string' },
} });
const scenarios = ['in-place', 'relaunch', 'refused', 'no-hold'];
assert(process.version.startsWith('v22.') && ['record', 'compare'].includes(mode) && values.scenario?.length);
assert(mode !== 'record' || (!values['client-cmd'] && !values['daemon-cmd']), 'Record from TypeScript only');
for (const name of values.scenario) assert(scenarios.includes(name), `Unknown restart scenario ${name}`);
const binary = values['client-cmd'] && realpathSync(values['client-cmd']);
const daemon = values['daemon-cmd'] && realpathSync(values['daemon-cmd']);

async function capture(name) {
  const active = name === 'in-place' || name === 'relaunch';
  const h = await setup(active ? 'active' : name, binary, daemon);
  const socket = join(h.i.path, 'tmux');
  const tmux = process.env.FELAN_C7_TMUX ?? '/opt/homebrew/bin/tmux';
  const mux = async (...args) => (await exec(tmux, ['-S', socket, '-f', '/dev/null', ...args], { env: h.i.env, timeout: 8000 })).stdout;
  const pane = 'restart:0.0';
  const keys = (...tokens) => mux('send-keys', '-t', pane, '--', ...tokens);
  const type = text => mux('send-keys', '-t', pane, '-l', '--', text);
  async function screen(text) {
    const deadline = performance.now() + 15_000;
    let last;
    do {
      last = await mux('capture-pane', '-p', '-t', pane);
      if (last.includes(text)) return last.split('\n').find(line => line.includes(text)).trim();
      if (last.includes('Manage optional extensions')) await keys('Escape');
      if ((await mux('display-message', '-p', '-t', pane, '#{pane_dead}')).trim() === '1') break;
      await delay(50);
    } while (performance.now() < deadline);
    throw Error(`Missing ${JSON.stringify(text)} from the pane:\n${last}`);
  }
  try {
    const session = await h.session();
    const terminalSession = active ? session : await h.session();
    await mux('new-session', '-d', '-x', '260', '-y', '42', '-s', 'restart', '-c', h.i.work, '--', '/usr/bin/sandbox-exec', '-f', h.profile,
      '/usr/bin/env', '-i', ...Object.entries(h.env).map(([key, value]) => `${key}=${value}`), ...h.argv,
      '--daemon-runtime', h.i.directory, '--session', terminalSession.sessionId);
    await mux('set-window-option', '-t', 'restart', 'remain-on-exit', 'on');
    let ready = false;
    const attached = h.proxy.seen.wait(row => row.request?.op === 'attach' && row.response?.outcome === 'accepted')
      .then(() => { ready = true; });
    attached.catch(() => {});
    while (!ready) {
      const startup = await mux('capture-pane', '-p', '-t', pane);
      if (startup.includes('Manage optional extensions')) await keys('Escape');
      assert.notEqual((await mux('display-message', '-p', '-t', pane, '#{pane_dead}')).trim(), '1', startup);
      await Promise.race([attached, delay(50)]);
    }
    const runId = await h.begin(session);
    await type(name === 'relaunch' ? '/restart' : '/daemon restart');
    await keys('Enter');
    if (name === 'no-hold') {
      const confirmation = await screen('active task across all sessions will be interrupted');
      await keys('Escape');
      await h.state(h.original, frame => frame.state === 'ready');
      return { confirmation, modes: h.proxy.modes() };
    }
    if (name === 'refused') {
      const notice = await screen('Nothing was interrupted. Retry later, or use /restart force');
      await h.state(h.original, frame => frame.state === 'ready');
      return { notice, modes: h.proxy.modes() };
    }
    await h.proxy.seen.wait(row => row.request?.params?.mode === 'hold' && !row.response);
    await h.state(h.original, frame => frame.state === 'draining' && !frame.held);
    const waiting = await screen(holdMessage);
    h.model.release('step');
    const answer = await screen(reply).catch(error => {
      const traffic = h.proxy.seen.rows.filter(({ request, response }) => response &&
        ['hello', 'host.restart', 'host.status', 'attach'].includes(request?.op)).map(({ request, response }) => {
        const instance = (response.result?.identity ?? response.identity)?.instanceId;
        return { op: request.op, mode: request.params.mode, state: response.state, outcome: response.outcome,
          ...(instance && { replacement: instance !== h.original }) };
      });
      throw Error(`${error.message}\nRestart traffic: ${JSON.stringify(traffic)}\nProvider requests: ${h.providerProof().length}`);
    });
    const { response } = await h.proxy.seen.wait(row => row.request?.op === 'hello' && row.response?.result?.identity?.instanceId &&
      row.response.result.identity.instanceId !== h.original);
    const replacement = response.result.identity.instanceId;
    const state = await h.runState(h.connection(replacement), session.sessionId, replacement);
    h.model.verify();
    return { waiting, answer, modes: h.proxy.modes(), replacement: replacement !== h.original, run: { state: state.state, sameId: state.id === runId } };
  } finally {
    try { await mux('kill-server'); } catch {}
    h.cleanup();
  }
}

for (const name of values.scenario) {
  const reference = new URL(`./${name}.json`, import.meta.url);
  try {
    const actual = await capture(name);
    if (mode === 'record') writeFileSync(reference, `${JSON.stringify(actual, null, 2)}\n`, { flag: 'wx' });
    else {
      assert(existsSync(reference), `No TypeScript reference. Observed: ${JSON.stringify(actual)}`);
      assert.deepEqual(actual, JSON.parse(readFileSync(reference, 'utf8')));
    }
    console.log(`${mode === 'record' ? 'RECORDED' : 'PASS'} ${name}`);
  } catch (error) {
    console.error(`FAIL ${name}: ${error.stack}`);
    process.exitCode = 1;
  }
}

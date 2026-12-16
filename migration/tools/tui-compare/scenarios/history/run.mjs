import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { historyGate, oldest, seed, session, writer } from '../../../../acp-cases/live-history/fixture.mjs';
import { check, cleanup, daemon, isolate, stop } from '../../../session-compare/isolation.mjs';
import { provider } from '../../../session-compare/provider.mjs';

process.title = 'node migration/session-cases/k24-live-history';

const exec = promisify(execFile), tmux = '/opt/homebrew/bin/tmux';
const cli = fileURLToPath(new URL('../../../../../original/apps/felan/dist/cli.js', import.meta.url));
const rootReply = 'The live root appended this reply.';
async function capture(client, binary) {
  const i = isolate(undefined, 'm1', {});
  let d, model, control, gate, failure;
  async function mux(...args) {
    check(i);
    return (await exec(tmux, ['-S', join(i.root, 'tmux'), '-f', '/dev/null', ...args], { cwd: i.work, env: i.env, timeout: 8000 })).stdout;
  }
  const pane = 'history:0.0';
  const keys = (...tokens) => mux('send-keys', '-t', pane, '--', ...tokens);
  async function screen(text, dismiss = false) {
    const deadline = performance.now() + 30_000;
    let last;
    do {
      last = await mux('capture-pane', '-p', '-t', pane);
      if (last.includes(text)) return last;
      if (dismiss && last.includes('Manage optional extensions')) { await keys('Escape'); dismiss = false; }
      if ((await mux('display-message', '-p', '-t', pane, '#{pane_dead}')).trim() === '1') break;
      await sleep(60);
    } while (performance.now() < deadline);
    assert.fail(`Waiting for ${JSON.stringify(text)}:\n${last}`);
  }
  try {
    seed(i);
    model = await provider(i, [{ parts: [{ text: rootReply, after: 'root-reply' }] }], [], 'm1', [], {
      settings: { builtinExtensions: { powerline: false }, compaction: { enabled: false } },
    });
    d = await daemon(i, binary);
    control = await writer(i, d.identity);
    gate = await historyGate(i);
    const env = { ...i.env, ...gate.env, TERM: 'xterm-256color', COLORTERM: 'truecolor', FELAN_DAEMON_COMMAND: '/usr/bin/false' };
    await mux('new-session', '-d', '-x', '120', '-y', '40', '-s', 'history', '-c', i.work, '--', '/usr/bin/env', '-i',
      ...Object.entries(env).map(([key, value]) => `${key}=${value}`), client ?? process.execPath, ...(client ? [] : [cli]), '--daemon-runtime', i.directory, '--continue');
    await mux('set-window-option', '-t', 'history', 'remain-on-exit', 'on');
    await screen('History fixture 260', true);
    await keys('C-Home');
    await screen(oldest);
    await keys('C-End');
    await screen('History fixture 260');
    gate.arm();
    await mux('send-keys', '-t', pane, '-l', '--', '/history');
    await keys('Enter');
    const page = await gate.wait();
    const { moved, settled } = await control.append();
    assert.equal(page.request.session, session);
    assert(page.request.params.revision < moved.rev);
    assert.notEqual(page.request.params.branch, moved.change.branch);
    page.release();
    model.release('root-reply');
    await settled();
    const bottom = await screen(rootReply);
    await keys('C-Home');
    const top = await screen(oldest);
    model.verify();
    const requests = await gate.requests();
    assert.equal(requests.length, 1, 'Expected one older-page request');
    return { screens: {
      oldest: top.split('\n').find(line => line.includes(oldest)).trim(),
      latest: bottom.split('\n').find(line => line.includes(rootReply)).trim(),
    }, olderPageRequests: requests.length };
  } catch (error) {
    failure = error;
    throw error;
  } finally {
    gate?.close();
    try { await mux('kill-server'); } catch {}
    control?.close();
    model?.close();
    try { await stop(d?.child); }
    catch (error) { throw failure ? new AggregateError([failure, error], 'Scenario and daemon stop failed') : error; }
    finally { await cleanup(i); }
  }
}

const [mode, clientPath, daemonPath] = process.argv.slice(2);
assert(['record', 'compare'].includes(mode) && (mode === 'compare' || !clientPath));
const executable = path => path && path !== 'ts' ? realpathSync(path) : undefined;
const reference = new URL('./root-screens.json', import.meta.url);
const actual = await capture(executable(clientPath), executable(daemonPath));
if (mode === 'record') {
  assert.deepEqual(actual, await capture());
  writeFileSync(reference, JSON.stringify(actual, null, 2) + '\n', { flag: 'wx' });
} else assert.deepEqual(actual, JSON.parse(readFileSync(reference, 'utf8')));
console.log(`live-history-root: ${mode === 'record' ? 'recorded twice' : 'matched'} (${actual.olderPageRequests} older-page request)`);

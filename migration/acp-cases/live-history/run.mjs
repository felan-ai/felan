import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { cleanup, daemon, isolate, stop } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { append, historyGate, oldest, reader, seed, session, writer } from './fixture.mjs';

process.title = 'node migration/session-cases/k24-live-history';

const reference = new URL('./exchange.json', import.meta.url);
const cli = fileURLToPath(new URL('../../../original/apps/felan/dist/cli.js', import.meta.url));

async function capture(client, binary) {
  const i = isolate(undefined, 'm1');
  let d, model, control, gate, child, exited, stderr = '';
  try {
    seed(i);
    model = await provider(i, [{ parts: [{ text: 'Finished the append.', after: 'finish' }] }], [], 'm1');
    d = await daemon(i, binary);
    control = await writer(i, d.identity);
    gate = await historyGate(i);
    gate.arm();
    child = spawn(client ?? process.execPath, [...(client ? [] : [cli]), 'acp', '--daemon-runtime', i.directory], {
      cwd: i.work, env: { ...i.env, ...gate.env, FELAN_DAEMON_COMMAND: '/usr/bin/false' }, stdio: ['pipe', 'pipe', 'pipe'],
    });
    exited = once(child, 'close');
    exited.catch(() => {});
    child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
    const feed = reader(child.stdout);
    function send(id, method, params) { child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n'); }
    send(1, 'initialize', { protocolVersion: 1, clientCapabilities: {} });
    assert((await feed.wait(frame => frame.id === 1)).result);
    send(2, 'session/load', { sessionId: session, cwd: i.work, mcpServers: [] });
    const page = await gate.wait();
    const { moved, settled } = await control.append();
    assert.equal(page.request.session, session);
    assert(page.request.params.revision < moved.rev);
    assert.notEqual(page.request.params.branch, moved.change.branch);
    page.release();
    const result = await feed.wait(frame => frame.id === 2);
    assert(!result.error, JSON.stringify(result.error));
    const replay = feed.rows.slice(0, feed.rows.indexOf(result)).filter(frame => frame.method === 'session/update')
      .map(frame => frame.params.update).filter(update => update.content?.type === 'text');
    assert(replay.some(update => update.content.text === oldest));
    assert(replay.some(update => update.content.text === append));
    model.release('finish');
    await settled();
    model.verify();
    assert.equal((await gate.requests()).length, 1, 'Expected one older page request');
    child.stdin.end();
    assert.deepEqual(await exited, [0, null]);
    return { result, replay };
  } catch (error) {
    if (stderr) error.message += '\nACP stderr:\n' + stderr;
    throw error;
  } finally {
    gate?.close();
    if (child) { child.kill('SIGKILL'); await exited.catch(() => {}); }
    control?.close();
    model?.close();
    try { await stop(d?.child); } finally { await cleanup(i); }
  }
}

const [mode, clientPath, daemonPath] = process.argv.slice(2);
assert(['record', 'compare'].includes(mode) && (mode === 'compare' || !clientPath));
const executable = path => path && path !== 'ts' ? realpathSync(path) : undefined;
const actual = await capture(executable(clientPath), executable(daemonPath));
if (mode === 'record') {
  assert.deepEqual(actual, await capture());
  writeFileSync(reference, JSON.stringify(actual, null, 2) + '\n', { flag: 'wx' });
} else assert.deepEqual(actual, JSON.parse(readFileSync(reference, 'utf8')));
console.log(`live-history-load: ${mode === 'record' ? 'recorded twice' : 'matched'} (${actual.replay.length} text updates)`);

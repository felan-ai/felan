import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected, ...only] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || ['compare', 'capture'].includes(mode) && selected,
  'Use record ts or compare|capture ts|<binary>, followed by optional case names.');
assert.equal(process.platform, 'darwin', 'This recorder uses the macOS sandbox to deny non-loopback connections.');
assert.equal(process.versions.node, '22.23.4');
const bin = selected === 'ts' ? undefined : realpathSync(selected);
process.env.FELAN_POWERLINE_FIXTURE_ROOT = join(realpathSync('/tmp'), `k49-case.${randomUUID().slice(0, 15)}`);
await import('./isolation-root.mjs');
const { cleanup, daemon, isolate, stop } = await import('../../tools/session-compare/isolation.mjs');
const { protocolTarget } = await import('../../../original/apps/daemon/dist/daemon/target.js');

const session = 'ea447b12-56da-409c-889e-5fff6d841008';
const model = { provider: 'openai-codex', id: 'gpt-5.6-sol' };
const thinking = 'off';
const timestamp = Date.UTC(2022, 0, 3);
const stamp = new Date(timestamp).toISOString();
const revision = 1;

function seed(i) {
  const dir = join(i.agent, 'sessions', `--${i.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const piPath = join(dir, `${stamp.replaceAll(':', '-')}_${session}.jsonl`);
  const rows = [{ type: 'session', version: 3, id: session, timestamp: stamp, cwd: i.work }];
  function append(type, fields) {
    rows.push({ type, id: rows.length.toString(16).padStart(8, '0'), parentId: rows.at(-1).id === session ? null : rows.at(-1).id,
      timestamp: stamp, ...fields });
  }
  append('model_change', { provider: model.provider, modelId: model.id });
  append('thinking_level_change', { thinkingLevel: thinking });
  const usage = { input: 12, output: 3, cacheRead: 4, cacheWrite: 5, totalTokens: 24,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } };
  for (let n = 0; n < 4096; n++) {
    const content = [{ type: 'text', text: `Fixture message ${n + 1}.` }];
    const common = { content, timestamp: timestamp + n };
    append('message', { message: n % 2 === 0 ? { role: 'user', ...common } : {
      role: 'assistant', ...common, api: 'openai-codex-responses', provider: model.provider, model: model.id, usage, stopReason: 'stop',
    } });
  }
  writeFileSync(piPath, rows.map(row => JSON.stringify(row) + '\n').join(''), { mode: 0o600, flag: 'wx' });
  const row = { id: session, root: session, cwd: i.work, piPath, title: '', revision, updatedAt: timestamp, activityAt: timestamp,
    state: 'open', residency: 'evicted', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 },
    branch: rows.at(-1).id, observedTip: rows.at(-1).id, model, thinking };
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'));
  try {
    db.prepare('INSERT INTO sessions (id, ord, data) VALUES (?, 1, ?)').run(session, JSON.stringify(row));
  } finally { db.close(); }
}

async function get(peer, op, params, session) {
  const frame = await peer.request(op, params, session);
  assert.equal(frame.outcome, 'accepted', `${op}: ${JSON.stringify(frame.error)}`);
  return frame.result;
}

async function run(name) {
  const i = isolate('jsonl', 'packaged', {});
  i.env.FELAN_POWERLINE_FIXTURE_ROOT = process.env.FELAN_POWERLINE_FIXTURE_ROOT;
  i.env.NODE_OPTIONS = `--import=${new URL('./isolation-root.mjs', import.meta.url).href} ${i.env.NODE_OPTIONS}`;
  let c;
  const sockets = new Set();
  const requests = [];
  const lastInitialStatus = Promise.withResolvers();
  const finalView = Promise.withResolvers();
  const delayed = name === 'after-publication';
  const proxy = createServer(socket => {
    sockets.add(socket);
    socket.on('close', () => sockets.delete(socket));
    socket.on('error', () => {});
    socket.setEncoding('ascii');
    let buffer = '';
    socket.on('data', chunk => {
      buffer += chunk;
      if (!buffer.includes('\r\n\r\n')) return;
      requests.push(buffer.split('\r\n')[0]);
      if (delayed) void lastInitialStatus.promise.then(() => socket.destroy());
      else socket.destroy();
    });
  });
  try {
    proxy.listen(0, '127.0.0.1');
    await once(proxy, 'listening');
    const proxyAddress = `http://127.0.0.1:${proxy.address().port}`;
    Object.assign(i.env, { HTTPS_PROXY: proxyAddress, HTTP_PROXY: proxyAddress, ALL_PROXY: proxyAddress,
      NO_PROXY: '127.0.0.1,localhost', NODE_USE_ENV_PROXY: '1' });
    const host = JSON.parse(readFileSync(i.host, 'utf8'));
    host.extensions = host.extensions.filter(({ package: name }) => name === '@felan-ai/ext-powerline');
    host.services = host.services.filter(({ id }) => id !== 'felan.usage');
    writeFileSync(i.host, JSON.stringify(host));
    writeFileSync(join(i.agent, 'auth.json'), JSON.stringify({ [model.provider]: {
      type: 'oauth', access: delayed ? 'fixture-token' : 'fixture\nbad-header', refresh: 'fixture-unused', expires: Date.UTC(2099, 0, 1),
    } }), { mode: 0o600 });
    writeFileSync(join(i.agent, 'settings.json'), JSON.stringify({ defaultProvider: model.provider, defaultModel: model.id }));
    await stop((await daemon(i)).child);
    seed(i);
    if (!delayed) i.env.FELAN_POWERLINE_BUSY_GATE = '1';

    const d = await daemon(i, bin);
    const notifications = [];
    const signal = AbortSignal.timeout(20000);
    let last = performance.now();
    c = await connect(i.resolved.endpoint, signal, frame => {
      notifications.push(frame);
      const { presentation } = frame.change ?? {};
      if (presentation?.key === 'powerline-context-percent') lastInitialStatus.resolve();
      const data = presentation?.items?.find(({ id }) => id === 'subscription')?.values.data;
      if (data && !JSON.parse(data).loading) finalView.resolve();
      last = performance.now();
    });
    const hello = await get(c, 'hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
    assert.deepEqual(hello.identity, d.identity);
    const { attachmentId, snapshot } = await get(c, 'attach', { expected: d.identity }, session);
    await Promise.race([finalView.promise, sleep(7000, undefined, { ref: false }).then(() => {
      throw new Error('The subscription did not finish.');
    })]);
    last = performance.now();
    while (performance.now() - last < 500) await sleep(50, undefined, { signal });
    await get(c, 'detach', { attachmentId }, session);
    assert.equal(requests.length > 0, delayed, JSON.stringify(requests));
    for (const request of requests) assert.equal(request, 'CONNECT chatgpt.com:443 HTTP/1.1');
    const ids = new Map();
    const result = { snapshotRevisionDelta: snapshot.revision - revision, presentation: snapshot.presentation,
      notifications: notifications.map(frame => ({ revisionDelta: frame.rev - snapshot.revision, change: frame.change })) };
    return JSON.stringify(result, (_, value) => {
      if (typeof value !== 'string') return value;
      if (!value.startsWith('ui:')) return value.replaceAll(i.work, '$cwd').replaceAll(i.agent, '$agent');
      if (!ids.has(value)) ids.set(value, `ui:${ids.size + 1}`);
      return ids.get(value);
    }, 2) + '\n';
  } catch (error) {
    for (const child of i.children) if (child.stderrText) console.error(child.stderrText);
    throw error;
  } finally {
    c?.close();
    for (const socket of sockets) socket.destroy();
    proxy.close();
    await cleanup(i);
  }
}

const names = ['during-publication', 'after-publication'];
for (const name of only.length ? only : names) {
  assert(names.includes(name), `Unknown case: ${name}`);
  const actual = await run(name);
  if (mode === 'capture') {
    console.log(actual);
    continue;
  }
  const file = new URL(`${name}.json`, import.meta.url);
  if (mode === 'record') {
    assert.equal(await run(name), actual, `${name} did not reproduce on TypeScript`);
    if (!existsSync(file)) writeFileSync(file, actual, { flag: 'wx' });
  }
  assert.equal(actual, readFileSync(file, 'utf8'), name);
  console.log(`${name} ${mode === 'record' ? 'recorded twice' : 'matched'}: ${JSON.parse(actual).notifications.length} notifications`);
}

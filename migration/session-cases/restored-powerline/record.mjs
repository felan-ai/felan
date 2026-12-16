import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { cleanup, daemon, isolate, stop } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected, only] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || ['compare', 'capture'].includes(mode) && selected,
  'Use record ts or compare|capture ts|<binary>, followed by an optional case name.');
const bin = selected === 'ts' ? undefined : realpathSync(selected);
const count = Number(process.env.FELAN_POWERLINE_ENTRIES ?? 4096);
assert(Number.isSafeInteger(count) && count > 0 && count % 2 === 0 && count <= 16384);
assert(mode !== 'record' || count === 4096, 'Record with the default transcript size.');
const root = 'e9d47b12-56da-409c-889e-5fff6d841008';
const child = '53b7f422-50c6-479a-b7c3-70326763a079';
const model = { provider: 'm1', id: 'script' };
const thinking = 'off';
const timestamp = Date.UTC(2022, 0, 3);
const stamp = new Date(timestamp).toISOString();
const usage = { input: 12, output: 3, cacheRead: 4, cacheWrite: 5, totalTokens: 24,
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } };

function seed(i, session, messages) {
  const dir = join(i.agent, 'sessions', `--${i.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const piPath = join(dir, `${stamp.replaceAll(':', '-')}_${session}.jsonl`);
  const rows = [{ type: 'session', version: 3, id: session, timestamp: stamp, cwd: i.work }];
  function append(type, fields) {
    rows.push({ type, id: rows.length.toString(16).padStart(8, '0'), parentId: rows.at(-1).type === 'session' ? null : rows.at(-1).id,
      timestamp: stamp, ...fields });
  }
  append('model_change', { provider: model.provider, modelId: model.id });
  append('thinking_level_change', { thinkingLevel: thinking });
  for (let n = 0; n < messages; n++) {
    const content = [{ type: 'text', text: `Fixture message ${n + 1}. ${'A violet bicycle. '.repeat(12)}` }];
    const common = { content, timestamp: timestamp + n };
    append('message', { message: n % 2 === 0 ? { role: 'user', ...common } : {
      role: 'assistant', ...common, api: 'openai-completions', provider: model.provider, model: model.id, usage, stopReason: 'stop',
    } });
  }
  const transcript = rows.map(row => JSON.stringify(row) + '\n').join('');
  writeFileSync(piPath, transcript, { mode: 0o600, flag: 'wx' });
  const row = { id: session, root, ...(session === child ? { parent: root, execution: {
    request: { prompt: 'Read the fixture.', description: 'Read the fixture' }, createdAt: stamp,
    completedAt: stamp, outcome: 'completed', deliveryId: 'fixture-delivery', completionPending: false,
  } } : {}), cwd: i.work, piPath, title: '', revision: 1, updatedAt: timestamp, activityAt: timestamp,
  state: 'open', residency: 'evicted', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 },
  branch: rows.at(-1).id, observedTip: rows.at(-1).id, model, thinking };
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'));
  try {
    db.prepare('INSERT INTO sessions (id, ord, data) SELECT ?, COALESCE(MAX(ord), 0) + 1, ? FROM sessions')
      .run(session, JSON.stringify(row));
  } finally { db.close(); }
}

function storedTranscript(i, session) {
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly: true });
  try {
    const row = JSON.parse(db.prepare('SELECT data FROM sessions WHERE id=?').get(session).data);
    const transcript = readFileSync(row.piPath, 'utf8');
    return { revision: row.revision, entries: transcript.trimEnd().split('\n').length - 1,
      bytes: Buffer.byteLength(transcript) };
  } finally { db.close(); }
}

async function get(peer, op, params, session) {
  const frame = await peer.request(op, params, session);
  assert.equal(frame.outcome, 'accepted', `${op}: ${JSON.stringify(frame.error)}`);
  return frame.result;
}

async function hello(i, daemon, peer) {
  const result = await get(peer, 'hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
    interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
  assert.deepEqual(result.identity, daemon.identity);
}

async function run(session) {
  const i = isolate('jsonl', 'packaged', {});
  let c, scripted;
  try {
    scripted = await provider(i, [], [], 'packaged');
    await stop((await daemon(i)).child);
    seed(i, root, session === root ? count : 0);
    if (session === child) seed(i, child, count);
    const tasks = join(i.agent, 'storage', 'sessions', root, 'tasks');
    mkdirSync(tasks, { recursive: true, mode: 0o700 });
    writeFileSync(join(tasks, 'state.json'), JSON.stringify({ schemaVersion: 1, revision: 1, tasks: [
      { id: 'T-000000', title: 'Read the fixture', priority: 2, status: 'pending', blockedBy: [], createdAt: stamp, updatedAt: stamp },
    ] }), { mode: 0o600, flag: 'wx' });
    const previous = await daemon(i);
    const peer = await connect(i.resolved.endpoint, AbortSignal.timeout(60000));
    try {
      await hello(i, previous, peer);
      const { attachmentId } = await get(peer, 'attach', { expected: previous.identity }, session);
      await get(peer, 'detach', { attachmentId }, session);
    } finally { peer.close(); await stop(previous.child); }
    const { revision, entries, bytes } = storedTranscript(i, session);
    const d = await daemon(i, bin);
    const notifications = [];
    let last = performance.now();
    c = await connect(i.resolved.endpoint, AbortSignal.timeout(60000), frame => {
      notifications.push(frame);
      last = performance.now();
    });
    await hello(i, d, c);
    const { attachmentId, snapshot } = await get(c, 'attach', { expected: d.identity }, session);
    last = performance.now();
    while (performance.now() - last < 500) await sleep(50);
    await get(c, 'detach', { attachmentId }, session);
    scripted.verify();
    const ids = new Map();
    const normalize = value => {
      if (typeof value !== 'string') return value;
      if (value.startsWith('ui:')) {
        if (!ids.has(value)) ids.set(value, `ui:${ids.size + 1}`);
        return ids.get(value);
      }
      return value.replaceAll(i.work, '$cwd').replaceAll(i.agent, '$agent');
    };
    const result = { entries, bytes, snapshotRevisionDelta: snapshot.revision - revision,
      presentation: snapshot.presentation, notifications: notifications.map(frame => ({
        revisionDelta: frame.rev - snapshot.revision, change: frame.change,
      })) };
    return JSON.stringify(result, (_, value) => normalize(value), 2) + '\n';
  } finally {
    c?.close();
    scripted?.close();
    await cleanup(i);
  }
}

const cases = { 'restored-child': child, 'restored-root': root };
assert(only === undefined || Object.hasOwn(cases, only), `Unknown case: ${only}`);
for (const [name, id] of Object.entries(cases)) {
  if (only && only !== name) continue;
  const file = new URL(`${name}.json`, import.meta.url);
  const actual = await run(id);
  if (mode === 'capture') {
    console.log(actual);
  } else if (mode === 'record' && !existsSync(file)) {
    assert.equal(await run(id), actual, `${name} did not reproduce on TypeScript`);
    writeFileSync(file, actual, { flag: 'wx' });
    console.log(`${name} recorded and reproduced on TypeScript`);
  } else {
    assert.deepEqual(JSON.parse(actual), JSON.parse(readFileSync(file, 'utf8')), name);
    console.log(`${name} matched`);
  }
}

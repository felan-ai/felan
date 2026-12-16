import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { cleanup, daemon, isolate, stop } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected] = process.argv.slice(2);
assert(mode === 'record' && selected === 'ts' || mode === 'compare' && selected,
  'Use record ts or compare ts|<binary>.');
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const cases = JSON.parse(readFileSync(new URL('../../../crates/felan-daemon/tests/fixtures/tool-titles.json', import.meta.url), 'utf8'));
const sid = '11111111-1111-4111-8111-111111111111';
const timestamp = '2026-01-01T00:00:00.000Z';

async function capture() {
  const i = isolate('jsonl', 'm1', {});
  let fixture, d, c;
  try {
    const directory = join(i.agent, 'sessions', `--${i.work.slice(1).replaceAll('/', '-')}--`);
    mkdirSync(directory, { recursive: true, mode: 0o700 });
    const entries = [{ type: 'session', version: 3, id: sid, timestamp, cwd: i.work },
      { type: 'thinking_level_change', id: 'thinking', parentId: null, timestamp, thinkingLevel: 'off' }];
    let parentId = 'thinking';
    for (const [index, row] of cases.entries()) {
      const callId = `call-${index}`;
      const assistantId = `assistant-${index}`;
      const resultId = `result-${index}`;
      const call = JSON.parse(JSON.stringify(row.call).replaceAll('/home/fixture', i.env.HOME));
      entries.push({ type: 'message', id: assistantId, parentId, timestamp, message: {
        role: 'assistant', content: [{ type: 'toolCall', id: callId, ...call }], api: 'openai-responses',
        provider: 'm1', model: 'script', stopReason: 'toolUse', timestamp: Date.parse(timestamp),
        usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } } } });
      entries.push({ type: 'message', id: resultId, parentId: assistantId, timestamp, message: {
        role: 'toolResult', toolCallId: callId, toolName: call.name, content: [{ type: 'text', text: 'recorded' }],
        isError: false, timestamp: Date.parse(timestamp) } });
      parentId = resultId;
    }
    writeFileSync(join(directory, `${sid}.jsonl`), entries.map(row => JSON.stringify(row)).join('\n') + '\n', { mode: 0o600 });
    fixture = await provider(i, [], [], 'm1', [], {
      settings: { retry: { enabled: false }, builtinExtensions: { powerline: false, sessionTitle: false } },
    });
    d = await daemon(i, binary);
    c = await connect(i.resolved.endpoint, AbortSignal.timeout(60000));
    const get = async (op, params, session) => {
      const reply = await c.request(op, params, session);
      assert.equal(reply.outcome, 'accepted', `${op}: ${JSON.stringify(reply.error)}`);
      return reply.result;
    };
    const hello = await get('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
    assert.deepEqual(hello.identity, d.identity);
    const { attachmentId } = await get('attach', { expected: d.identity }, sid);
    const titles = [];
    let cursor;
    do {
      const page = await get('session.tree', { limit: 100, ...(cursor ? { cursor } : {}) }, sid);
      titles.push(...page.entries.filter(row => row.role === 'toolResult').map(row => row.title));
      cursor = page.cursor;
    } while (cursor);
    assert.equal(titles.length, cases.length);
    await get('detach', { attachmentId }, sid);
    fixture.verify();
    return cases.map((row, index) => ({ id: row.id, title: titles[index] }));
  } finally {
    c?.close();
    fixture?.close();
    try { await stop(d?.child); } finally { await cleanup(i); }
  }
}

const file = new URL('./titles-daemon.json', import.meta.url);
const actual = await capture();
if (mode === 'record') {
  assert.deepEqual(await capture(), actual, 'The original did not reproduce its first result.');
  assert(!existsSync(file));
  writeFileSync(file, JSON.stringify(actual, null, 2) + '\n', { flag: 'wx' });
} else assert.deepEqual(actual, JSON.parse(readFileSync(file, 'utf8')));
console.log(`${actual.length}/${cases.length} daemon titles ${mode === 'record' ? 'recorded twice' : 'matched'}.`);

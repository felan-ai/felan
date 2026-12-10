import assert from 'node:assert/strict';
import { closeSync, mkdirSync, openSync, writeSync } from 'node:fs';
import { join } from 'node:path';

const epoch = 1_700_000_000_000;

export function seed(fixture, name, bytes, payloadBytes) {
  const folder = join(fixture.agent, 'sessions', `--${fixture.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const file = openSync(join(folder, `${name}.jsonl`), 'wx', 0o600);
  let length = 0, parentId = null, entries = 0, messages = 0;
  const put = text => { length += writeSync(file, text); };
  const encode = row => JSON.stringify(row) + '\n';
  const stamp = () => new Date(epoch + entries).toISOString();
  function row(type, fields) {
    return { type, id: (entries + 1).toString(16).padStart(8, '0'), parentId, timestamp: stamp(), ...fields };
  }
  function add(entry) {
    put(encode(entry));
    parentId = entry.id;
    entries++;
  }
  try {
    put(encode({ type: 'session', id: name, version: 3, timestamp: stamp(), cwd: fixture.work }));
    add(row('model_change', { provider: 'm1', modelId: 'script' }));
    add(row('thinking_level_change', { thinkingLevel: 'off' }));
    const text = 'The violet bicycle went up the hill. '.repeat(Math.ceil((payloadBytes + 1024) / 36));
    while (length < bytes) {
      const message = { role: messages % 2 ? 'assistant' : 'user', content: [{ type: 'text', text: '' }], timestamp: epoch + entries };
      if (message.role === 'assistant') Object.assign(message, {
        api: 'openai-completions', provider: 'm1', model: 'script', stopReason: 'stop',
        usage: { input: 50, output: 20, cacheRead: 0, cacheWrite: 0, totalTokens: 70,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
      });
      const entry = row('message', { message });
      const remaining = bytes - length - Buffer.byteLength(encode(entry));
      assert(remaining >= 0, 'No room for an entry');
      // Leave space for the next entry, or put the final few hundred bytes in this one.
      message.content[0].text = `${messages}: ${text}`.slice(0, remaining < payloadBytes + 1024 ? remaining : payloadBytes);
      add(entry);
      messages++;
    }
  } finally {
    closeSync(file);
  }
  assert.equal(length, bytes);
  return { name, bytes, messages, entries, branch: parentId };
}

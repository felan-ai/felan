import assert from 'node:assert/strict';
import { closeSync, mkdirSync, openSync, writeSync } from 'node:fs';
import { join } from 'node:path';

const epoch = 1_700_000_000_000;

export function seed(fixture, name, bytes, payloadBytes, parent) {
  const folder = join(fixture.agent, 'sessions', `--${fixture.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const path = join(folder, `${name}.jsonl`);
  const file = openSync(path, 'wx', 0o600);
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
    put(encode({ type: 'session', id: name, version: 3, timestamp: stamp(), cwd: fixture.work,
      ...(parent ? { parentSession: parent.path } : {}) }));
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
  return { name, path, bytes, messages, entries, branch: parentId };
}

export async function registerChildren(fixture, root, children) {
  await register(fixture, [root, ...children], item => item === root ? undefined : root, true);
}

export const fastSweepSizes = () => {
  const sizes = [...Array(280).fill(300), ...Array(100).fill(2048), ...Array(20).fill(10240)];
  return shuffle(sizes);
};

function shuffle(sizes) {
  let state = 0x5e5510;
  for (let i = sizes.length - 1; i > 0; i--) {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    const j = state % (i + 1);
    [sizes[i], sizes[j]] = [sizes[j], sizes[i]];
  }
  return sizes;
}

export function mixedSweepPlan(count) {
  const blocks = Math.ceil(count / 40);
  const sizes = shuffle([...Array(28 * blocks).fill(100), ...Array(10 * blocks).fill(2048),
    ...Array(2 * blocks).fill(12288)]);
  return sizes.slice(0, count).map((size, index) => {
    const position = index % 40;
    return { kib: index === 0 ? 51200 : size, legacy: position >= 33,
      parent: position >= 1 && position <= 20 ? index - position : null };
  });
}

export function mixedSweepCheckpoints(count) {
  return [...new Set([1, 100, 500, 1000, 2000, count].filter(point => point <= count))];
}

export async function registerMixed(fixture, sessions) {
  await register(fixture, sessions.filter(item => !item.legacy), item => item.parent);
}

export async function registerRoots(fixture, roots) {
  await register(fixture, roots);
}

async function register(fixture, sessions, parent = () => undefined, sameActivity = false) {
  const { DatabaseSync } = await import('node:sqlite');
  const db = new DatabaseSync(join(fixture.agent, 'daemon-control/control.sqlite'));
  try {
    db.exec('BEGIN');
    const insert = db.prepare('INSERT INTO sessions(id, ord, data) VALUES (?, ?, ?)');
    for (const [index, item] of sessions.entries()) {
      const { name: id, path: piPath, branch } = item;
      const root = parent(item);
      const activityAt = sameActivity ? epoch : epoch + sessions.length - index;
      insert.run(id, index + 1, JSON.stringify({
        id, root: root?.name ?? id, ...(root ? { parent: root.name,
          execution: { request: { prompt: 'Read the fixture.', description: 'Read the fixture' },
            createdAt: new Date(epoch).toISOString(), startedAt: new Date(epoch).toISOString(),
            completedAt: new Date(epoch + 1).toISOString(), outcome: 'completed',
            deliveryId: `delivery-${id}`, completionPending: false } } : {}),
        cwd: fixture.work, piPath, revision: 0, updatedAt: activityAt, activityAt,
        state: 'open', residency: 'evicted', run: { state: 'idle' },
        policy: { effective: 'host-default', generation: 0 }, title: '', branch, observedTip: branch,
        model: { provider: 'm1', id: 'script' }, thinking: 'off',
      }));
    }
    db.exec('COMMIT');
  } finally { db.close(); }
}

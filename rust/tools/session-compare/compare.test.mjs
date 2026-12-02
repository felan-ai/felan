import assert from 'node:assert/strict';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import test from 'node:test';
const built = ['../../../packages/session-protocol/dist/requests.js', '../../../apps/daemon/dist/daemon/ipc.js'].every(
  (path) => existsSync(new URL(path, import.meta.url)),
);
const { differences, applyDeclared } = built ? await import('./normalize.mjs') : {};
const options = { skip: built ? false : 'The TypeScript dist is missing' };

const refs = new URL('../../session-cases/reference/', import.meta.url);
function read(id) {
  const root = new URL(id + '/', refs);
  return Object.fromEntries(
    readdirSync(root, { recursive: true }).filter((p) => /\.jsonl?$/.test(p)).map(
      (p) => [p, readFileSync(new URL(p, root), 'utf8')],
    ),
  );
}
test('provider bytes are not normalized and the M1 tools are the only tools offered', options, () => {
  const tools = new Set([
    'read',
    'bash',
    'edit',
    'write',
    'grep',
    'find',
    'ls',
    'ask_user',
    'TaskCreate',
    'TaskUpdate',
    'TaskList',
    'TaskGet',
    'list_background_bash',
    'read_background_bash',
    'wait_background_bash',
    'stop_background_bash',
    'write_background_bash',
  ]);
  for (const id of readdirSync(refs)) {
    const ref = read(id), key = 'provider-requests.jsonl';
    const lines = ref[key].trim().split('\n').map((l) => JSON.parse(l));
    for (const req of lines) {
      assert.equal(req.method, 'POST');
      assert.equal(req.path, '/v1/chat/completions');
      const names = JSON.parse(req.body).tools.map((t) => t.function.name);
      assert.equal(names.length, tools.size);
      assert.deepEqual(new Set(names), tools);
    }
    lines[0].body += ' ';
    const candidate = { ...ref, [key]: lines.map((r) => JSON.stringify(r) + '\n').join('') };
    assert(differences(ref, candidate).some((s) => s.startsWith(key + ':')));
  }
});
test('changing a frame, removing a SQL row or breaking a Pi parent link fails', options, () => {
  const ref = read('s02'),
    server = 'server-frames.jsonl',
    transcript = 'transcripts/1.jsonl',
    store = 'control-store.json';
  const db = JSON.parse(ref[store]);
  db.requests.pop();
  const candidate = {
    ...ref,
    [store]: JSON.stringify(db, null, 2) + '\n',
    [server]: ref[server].replace('A violet bicycle.', 'A violet car.'),
    [transcript]: ref[transcript].replace(/"parentId":"[a-f0-9]{8}"/, '"parentId":"00000000"'),
  };
  const errors = differences(ref, candidate);
  for (const file of [server, transcript, store]) assert(errors.some((e) => e.startsWith(file + ':')), file);
});
test('queue and shell tokens preserve repeated ids and start times', options, () => {
  const [a, b] = ['11111111-1111-4111-8111-111111111111', '22222222-2222-4222-8222-222222222222'];
  const rows = (id, startedAt, change = {}) => ({
    'sample.jsonl': JSON.stringify({ id, startedAt }) + '\n' +
      JSON.stringify({ itemId: id, resourceId: `foreground:${id}`, startedAt, ...change }) + '\n',
  });
  const ref = rows(a, 1700000000000), second = 1800000000000;
  assert.deepEqual(differences(ref, rows(b, second)), []);
  for (const change of [{ itemId: a }, { resourceId: `foreground:${a}` }, { startedAt: second + 1 }]) {
    assert.equal(differences(ref, rows(b, second, change)).length, 1);
  }
});
test('frame order and line count matter', options, () => {
  const ref = read('s01'), file = 'server-frames.jsonl', lines = ref[file].trimEnd().split('\n');
  const a = [...lines];
  [a[0], a[1]] = [a[1], a[0]];
  for (const rows of [a, lines.slice(0, -1)]) {
    assert(differences(ref, { ...ref, [file]: rows.join('\n') + '\n' }).some((e) => e.startsWith(file + ':')));
  }
});

test('isolation refuses a live fixture and paths outside it', options, async () => {
  const { check, isolate, cleanup } = await import('./isolation.mjs');
  const i = isolate();
  try {
    assert.throws(() => isolate(), { code: 'EEXIST' });
    i.env.HOME = '/tmp';
    assert.throws(() => check(i));
  } finally {
    await cleanup(i);
  }
});
test('declared differences hide only the declared values', options, () => {
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('s01'), key = 'server-frames.jsonl';
  const rows = ref[key].trim().split('\n').map((l) => JSON.parse(l));
  const hello = rows.find((r) => Array.isArray(r.frame.result?.operations));
  hello.frame.result.operations = ['hello'];
  hello.frame.result.composition.providerDigest = '0'.repeat(64);
  const candidate = { ...ref, [key]: rows.map((r) => JSON.stringify(r) + '\n').join('') };
  assert(differences(ref, candidate).some((s) => s.startsWith(key + ':')));
  const used = new Set();
  assert.deepEqual(differences(ref, candidate, declared, used), []);
  assert.deepEqual([...used].sort(), ['advertised-operations', 'provider-digest']);
  hello.frame.result.daemonVersion = '9.9.9';
  const other = { ...ref, [key]: rows.map((r) => JSON.stringify(r) + '\n').join('') };
  assert(differences(ref, other, declared).some((s) => s.startsWith(key + ':')));
  assert.equal(applyDeclared(ref, undefined), ref);
});
test('the client build probe rule drops only a status request that follows hello on the real client', options, () => {
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('s09'), client = 'client-frames.jsonl', server = 'server-frames.jsonl';
  assert.deepEqual(applyDeclared(ref, declared)[client], ref[client]);
  const rows = ref[client].trim().split('\n').map((l) => JSON.parse(l));
  const replies = ref[server].trim().split('\n').map((l) => JSON.parse(l));
  const probe = { connection: 'cli1', frame: { v: 1, id: '11111111-1111-4111-8111-111111111111', op: 'host.status', params: {} } };
  const status = replies.find((r) => r.frame.result?.active);
  const reply = { connection: 'cli1', frame: { ...status.frame, re: probe.frame.id } };
  const text = (list) => list.map((r) => JSON.stringify(r) + '\n').join('');
  const withProbe = { ...ref, [client]: text([rows[0], probe, ...rows.slice(1)]), [server]: text([replies[0], reply, ...replies.slice(1)]) };
  assert(differences(ref, withProbe).length > 0);
  const used = new Set();
  assert.deepEqual(differences(ref, withProbe, declared, used), []);
  assert(used.has('client-build-probe'));
  const late = { ...ref, [client]: text([...rows.slice(0, 2), probe, ...rows.slice(2)]) };
  assert(differences(ref, late, declared).some((s) => s.startsWith(client + ':')));
  const driver = { ...probe, connection: 'a' };
  const onDriver = { ...ref, [client]: text([rows[0], driver, ...rows.slice(1)]) };
  assert(differences(ref, onDriver, declared).some((s) => s.startsWith(client + ':')));
});

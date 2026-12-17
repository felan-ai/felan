import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import { isAbsolute, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import crypto from 'node:crypto';
import { syncBuiltinESMExports } from 'node:module';

const output = fileURLToPath(new URL('./fixtures/', import.meta.url));
const moduleUrl = new URL(
  '../../../original/apps/daemon/node_modules/@earendil-works/pi-coding-agent/dist/core/session-manager.js',
  import.meta.url,
);
if (!existsSync(moduleUrl)) {
  console.error('Skipping fixture generation: the built Pi session manager is missing.');
  process.exit(0);
}
const scratch = mkdtempSync('/tmp/felan-session-reference-');
const previous = process.cwd();
const save = (name, value) =>
  writeFileSync(join(output, name + '.json'), JSON.stringify(value, null, 2) + '\n');
const epoch = 1700000000000;
const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args) { super(...(args.length ? args : [epoch])); }
  static now() { return epoch; }
};
let seed = 0x12345678;
const randomBytes = length => Buffer.from(Array.from({ length }, () => {
  seed ^= seed << 13;
  seed ^= seed >>> 17;
  seed ^= seed << 5;
  return seed & 255;
}));
crypto.randomUUID = () => {
  const bytes = randomBytes(16);
  bytes[6] = (bytes[6] & 15) | 64;
  bytes[8] = (bytes[8] & 63) | 128;
  const hex = bytes.toString('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
};
Object.defineProperty(globalThis.crypto, 'getRandomValues', {
  configurable: true, writable: true,
  value(target) {
    new Uint8Array(target.buffer, target.byteOffset, target.byteLength).set(randomBytes(target.byteLength));
    return target;
  },
});
syncBuiltinESMExports();
try {
  process.chdir(scratch);
  process.env.HOME = join(scratch, 'home');
  process.env.FELAN_AGENT_DIR = process.env.PI_CODING_AGENT_DIR = join(scratch, 'agent');
  mkdirSync(process.env.HOME);
  const { SessionManager, buildSessionProjection, loadEntriesFromFile } = await import(moduleUrl);
  const cwd = '/project/session-fixture';
  const dir = 'sessions';
  const m = SessionManager.create(cwd, dir);
  const operations = [];
  const header = m.getHeader();
  function call(method, ...args) {
    const result = m[method](...args);
    const entry = m.getLeafEntry();
    const op = { method, args };
    if (method.startsWith('append') || method === 'branchWithSummary') {
      Object.assign(op, { id: entry.id, timestamp: entry.timestamp });
    }
    if (method === 'createBranchedSession') {
      op.header = m.getHeader();
      op.labelIds = m.getEntries().filter((e) => e.type === 'label').map((e) => e.id);
    }
    op.persisted = existsSync(m.getSessionFile());
    operations.push(op);
    return typeof result === 'object' ? result.id : result;
  }
  function snapshot(name, manager = m) {
    writeFileSync(join(output, name + '.jsonl'), readFileSync(manager.getSessionFile()));
    save(name, {
      tree: manager.getTree(),
      context: manager.buildSessionContext(),
      projection: manager.buildSessionProjection(),
    });
    if (manager === m) operations.push({ method: 'snapshot', name });
  }
  const usage = {
    input: 100,
    output: 9,
    cacheRead: 4,
    cacheWrite: 2,
    totalTokens: 115,
    cost: { input: 1e-8, output: 2, total: 2.00000001 },
  };
  const system = {
    role: 'system',
    content: 'base',
    sections: { remove: 'old', keep: 'yes' },
    toolsAdded: [{ name: 'read' }, { name: 'old' }],
    timestamp: 0,
  };
  const errorOf = (func) => {
    try {
      func();
    } catch (error) {
      return error.message;
    }
    throw new Error('Pi accepted an operation that should fail');
  };
  const user = { role: 'user', content: [{ type: 'text', text: 'one 🐈\n"two"' }], timestamp: 1200 };
  call('appendModelChange', 'provider', 'm0');
  call('appendThinkingLevelChange', 'high');
  call('appendMessage', system);
  const userId = call('appendMessage', user);
  const labelId = call('appendLabelChange', userId, 'initial');
  call('appendCustomEntry', 'state', { '10': 1, '2': 2, priority: 1e-7 });
  const assistantId = call('appendMessage', {
    role: 'assistant',
    content: [{ type: 'toolCall', id: 'c1', name: 'read', arguments: { path: 'a' } }],
    api: 'test',
    provider: 'alternate',
    model: 'm1',
    usage,
    stopReason: 'toolUse',
    timestamp: 1400,
  });
  const toolId = call('appendMessage', {
    role: 'toolResult',
    toolCallId: 'c1',
    toolName: 'read',
    content: [{ type: 'text', text: 'return' }],
    isError: false,
    timestamp: 1500,
  });
  call('appendContextEdit', toolId, { content: 'replacement' });
  call('appendUsage', 'cache_warm', 'provider', 'm0', usage, 'metered');
  call('appendCustomMessageEntry', 'notice', '🔔', true, null);
  call('appendSessionInfo', '  named\r\n\nsession  ');
  call('appendLabelChange', assistantId, 'off-branch');
  call('appendLabelChange', userId);
  call('appendLabelChange', userId, 'user');
  snapshot('before-branch');
  call('branch', assistantId);
  call('branchWithSummary', labelId, 'left branch', { source: 'test' }, false, usage);
  const customId = call('appendCustomMessageEntry', 'hidden', [{ type: 'text', text: 'omit me' }], false);
  call('appendContextEdit', customId, null);
  call('appendMessage', {
    role: 'system',
    content: [{ type: 'text', text: 'next' }, { type: 'text', text: 'line' }],
    sections: { remove: null, more: 'new' },
    toolsRemoved: [{ name: 'old' }],
    toolsAdded: [{ name: 'edit' }],
    timestamp: 1600,
  });
  call('appendCompaction', 'first checkpoint', labelId, 100, { reason: 'budget' }, true, usage);
  call('appendMessage', { role: 'user', content: 'after checkpoint', timestamp: 1800 });
  call('appendCompaction', 'second checkpoint', labelId, 140);
  call('appendLabelChange', customId, 'bookmark');
  call('appendSessionInfo', '  ');
  snapshot('main');
  const source = m.getSessionFile();
  call('createBranchedSession', m.getLeafId());
  call('appendMessage', {
    role: 'assistant',
    provider: 'final',
    model: 'fork',
    content: null,
    timestamp: 2000,
  });
  snapshot('fork');
  save('errors', {
    missing: errorOf(() => m.branch('no-such-id')),
    badReplacement: errorOf(() => m.appendContextEdit(userId, { content: 5 })),
    badTarget: errorOf(() => m.appendContextEdit(m.getEntries()[0].id, null)),
    badId: errorOf(() => m.newSession({ id: 'x/../y' })),
    offBranch: errorOf(() => {
      m.branch(userId);
      m.appendContextEdit(customId, null);
    }),
    userId,
    customId,
  });
  const full = SessionManager.forkFrom(source, '/project/other', 'cross');
  snapshot('cross', full);
  save('cross-project', {
    id: full.getSessionId(),
    timestamp: full.getHeader().timestamp,
    cwd: full.getCwd(),
    path: relative(process.cwd(), full.getSessionFile()),
    absolute: isAbsolute(full.getSessionFile()),
    parentIsSource: full.getHeader().parentSession === resolve(source),
    source: resolve(source),
  });
  const projects = join(process.env.PI_CODING_AGENT_DIR, 'sessions');
  for (const [dir, file, mtime] of [['one', source, 1], ['two', full.getSessionFile(), 2]]) {
    mkdirSync(join(projects, dir), { recursive: true });
    const target = join(projects, dir, 'saved.jsonl');
    copyFileSync(file, target);
    utimesSync(target, mtime, mtime);
  }
  save(
    'all-projects',
    (await SessionManager.listAll()).map((s) => ({
      ...s,
      path: relative(projects, s.path),
      parentSessionPath: s.parentSessionPath === resolve(source) ? 'source' : s.parentSessionPath,
    })),
  );
  const listed = await SessionManager.list(cwd, dir);
  save('script', { cwd, dir, header, operations, listed });

  const probe = 'load.jsonl';
  const line = JSON.stringify(header);
  save(
    'repairs',
    [line, `bad\n${line}\n{`, `${line}\n\n`, '{}', `null\nfalse\n${line}`, ''].map((input) => {
      writeFileSync(probe, input);
      const entries = loadEntriesFromFile(probe);
      return { input, entries, output: readFileSync(probe, 'utf8') };
    }),
  );
  const pending = SessionManager.create(cwd, 'pending');
  const setup = pending.appendModelChange('p', 'm');
  const collision = { setupOnDisk: existsSync(pending.getSessionFile()) };
  mkdirSync(pending.getSessionDir());
  writeFileSync(pending.getSessionFile(), 'occupied');
  try {
    pending.appendMessage(user);
  } catch (error) {
    collision.code = error.code;
  }
  collision.stillAtSetup = pending.getLeafId() === setup;
  collision.entryCount = pending.getEntryCount();
  collision.bytes = readFileSync(pending.getSessionFile(), 'utf8');
  save('collision', collision);

  const v1 = [{ type: 'session', id: 'legacy', timestamp: header.timestamp, cwd }, {
    type: 'message',
    timestamp: header.timestamp,
    message: { role: 'hookMessage', content: 'legacy', timestamp: 400 },
  }, {
    type: 'compaction',
    timestamp: header.timestamp,
    summary: 'old',
    firstKeptEntryIndex: 1,
    tokensBefore: 4,
  }];
  for (
    const [name, lines] of [['v1', v1], ['v2', [{ ...v1[0], version: 2 }, {
      ...v1[1],
      id: 'abcd',
      parentId: null,
    }]]]
  ) {
    const path = name + '.jsonl';
    writeFileSync(path, lines.map((x) => JSON.stringify(x) + '\n').join(''));
    const migrated = SessionManager.open(path);
    snapshot(name, migrated);
    save(name + '-script', { lines, ids: name === 'v1' ? migrated.getEntries().map((e) => e.id) : [] });
  }
  const { uuidv7 } = await import(
    new URL(
      '../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/utils/uuid.js?fixture',
      import.meta.url,
    )
  );
  const bytes = Array.from({ length: 16 }, (_, i) => 255 - i);
  const random = globalThis.crypto.getRandomValues;
  const now = Date.now;
  try {
    globalThis.crypto.getRandomValues = (target) => {
      target.set(bytes);
      return target;
    };
    save(
      'session-ids',
      [3200, 3200, 2700, 3400].map((ms) => {
        Date.now = () => ms;
        return { ms, bytes, id: uuidv7() };
      }),
    );
  } finally {
    Date.now = now;
    globalThis.crypto.getRandomValues = random;
  }
  const edges = SessionManager.inMemory(cwd, {}, [header, {
    type: 'message',
    id: 'orphan',
    parentId: 'missing',
    timestamp: header.timestamp,
    message: { role: 'user' },
  }, {
    type: 'message',
    id: 'system',
    parentId: null,
    timestamp: header.timestamp,
    message: { role: 'system' },
  }, {
    type: 'message',
    id: 'child',
    parentId: 'system',
    timestamp: header.timestamp,
    message: { role: 'assistant', content: null },
  }]);
  save('projection-edges', {
    entries: edges.getEntries(),
    tree: edges.getTree(),
    cases: [undefined, null, 'orphan', 'missing'].map((leaf) => ({
      leaf,
      projection: buildSessionProjection(edges.getEntries(), leaf),
    })),
  });
} finally {
  process.chdir(previous);
  rmSync(scratch, { recursive: true, force: true });
}

import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const pkg = new URL('../../../original/packages/ext-memory/dist/', import.meta.url);
const fixture = new URL('./lifecycle.json', import.meta.url);
try { await access(new URL('index.js', pkg)); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory dist is absent');
  process.exit(0);
}

const tmp = await mkdtemp('/tmp/felan-memory-oracle-');
try {
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(tmp, name);
    await mkdir(process.env[key]);
  }
  const {
    createActiveBranchDigester, createEmptyMemoryArtifact, createMemoryExtension, createMemorySnapshot,
    createSessionCheckpoint, digestActiveBranch, isMemoryContextEntry, readMemorySessionCheckpoint,
    materializeMemorySessionCheckpoint, removeMemoryContextEntries, visibleMemoryContextLeafId,
  } = await import(new URL('index.js', pkg));
  const record = async (fn) => {
    try { return { value: await fn() }; }
    catch (error) { return { error: error.message }; }
  };
  const digest = (entries) => digestActiveBranch(removeMemoryContextEntries(entries));
  const memory = (id, parentId) => ({ id, parentId, type: 'custom_message', customType: 'felan-memory-context' });
  const seed = [
    { type: 'message', id: 'user', parentId: null, message: { role: 'user', content: 'Remember the release preference.' } },
    memory('memory', 'user'),
    { type: 'message', id: 'old-leaf', parentId: 'memory', message: { role: 'assistant', content: 'Noted.' } },
    { type: 'custom', id: 'custom', parentId: 'user', customType: 'audit', data: { preserve: true } },
    { type: 'compaction', id: 'compacted', parentId: 'custom', firstKeptEntryId: 'user', summary: 'A later branch.' },
    { type: 'message', id: 'new-leaf', parentId: 'compacted', message: { role: 'user', content: 'The correction is authoritative.' } },
  ];
  const makeCheckpoint = (branch, leafId, sessionFile = '/legacy/original.jsonl') => createSessionCheckpoint({
    getSessionId: () => 'session-1', getSessionFile: () => sessionFile, getLeafId: () => leafId, getBranch: () => branch,
  });
  const old = makeCheckpoint(seed.slice(0, 3), 'old-leaf');
  const current = makeCheckpoint([seed[0], ...seed.slice(3)], 'new-leaf');
  const localCases = [
    { name: 'empty', branch: [], leafId: null, sessionFile: null },
    { name: 'ancestry', branch: [seed[0], memory('h1', 'user'), memory('h2', 'h1'), { id: 'leaf', parentId: 'h2' }], leafId: 'leaf' },
    { name: 'hidden leaf', branch: seed.slice(0, 2), leafId: 'memory' },
    { name: 'cycle', branch: [memory('x', 'y'), memory('y', 'x'), { id: 'leaf', parentId: 'x' }], leafId: 'x' },
    { name: 'canonical encoding', branch: [{ parentId: null, id: 'root', details: { z: 1, _k: 0.0000001, A: 'x', a: [true, undefined, null], '2': 1e24, '10': 10, é: '🍎', e: '\n\t' }, omitted: undefined }, ['ignore this non-object'], null], leafId: null },
  ];
  const checkpoint = [];
  for (const test of localCases) {
    const incremental = createActiveBranchDigester();
    for (const entry of test.branch) incremental.update(entry);
    checkpoint.push({
      ...test, file: Object.hasOwn(test, 'sessionFile') ? test.sessionFile : '/legacy/original.jsonl',
      record: makeCheckpoint(test.branch, test.leafId, Object.hasOwn(test, 'sessionFile') ? test.sessionFile : '/legacy/original.jsonl'),
      entries: removeMemoryContextEntries(test.branch),
      visibleLeaf: visibleMemoryContextLeafId(test.branch, test.leafId),
      flags: test.branch.map(isMemoryContextEntry),
      digest: incremental.digest(),
      updateError: (await record(() => incremental.update('after'))).error,
      finishError: (await record(() => incremental.digest())).error,
    });
  }
  const changes = (id, text) => seed.map(entry => entry.id === id ? { ...entry, message: { ...entry.message, content: text } } : entry);
  const historyCases = [
    { name: 'legacy diverged', previous: old },
    { name: 'retained branch', checkpoint: old },
    { name: 'incomplete lineage', previous: old, entries: [seed[0], ...seed.slice(3)] },
    { name: 'previous content changed', previous: old, entries: changes('old-leaf', 'Changed old evidence.') },
    { name: 'missing journal', entries: [], checkpoint: makeCheckpoint([], null) },
    { name: 'empty journal', entries: [], checkpoint: makeCheckpoint([], null), branch: null },
    { name: 'revision drift', mode: 'revision' },
    { name: 'unavailable service', mode: 'error' },
    { name: 'wrong pin', mode: 'pin' },
    { name: 'repeating cursor', mode: 'repeat' },
    { name: 'source changed', mode: 'change', replay: changes('new-leaf', 'Changed during replay.') },
    { name: 'output limit', maxOutputBytes: 1 },
    { name: 'cancelled', cancelled: true },
    { name: 'foreign page', mode: 'foreign' },
    { name: 'hidden ancestor', branch: 'old-leaf', checkpoint: old },
    { name: 'cycle in history', branch: 'cycle', entries: [{ type: 'custom', id: 'cycle', parentId: 'cycle' }], skipRead: true },
  ];
  const history = [];
  for (const input of historyCases) {
    const test = { checkpoint: current, entries: seed, branch: 'new-leaf', ...input };
    const calls = [];
    let pageCount = 0;
    const pin = { sessionId: 'session-1', revision: 'revision-7', branch: test.branch };
    const sessions = {
      async checkpoint(id) {
        calls.push({ kind: 'checkpoint', id });
        return { ...pin, ...(test.mode === 'pin' ? { sessionId: 'foreign' } : {}) };
      },
      async history(id, { at, cursor, limit }) {
        calls.push({ kind: 'history', id, at, cursor, limit });
        if (test.mode === 'error') throw Error('private backend diagnostic');
        if (test.mode === 'repeat') return { ...pin, entries: [], nextCursor: 'repeat' };
        const entries = (++pageCount > 2 && test.replay) || test.entries;
        return {
          ...pin,
          ...(test.mode === 'revision' && cursor ? { revision: 'revision-8' } : {}),
          ...(test.mode === 'foreign' && at ? { sessionId: 'foreign' } : {}),
          entries: entries.slice(cursor ? 3 : 0, cursor ? undefined : 3),
          ...(!cursor && entries.length > 3 ? { nextCursor: 'next' } : {}),
        };
      },
    };
    const result = await materializeMemorySessionCheckpoint({
      sessions, checkpoint: test.checkpoint, previousCheckpoint: test.previous, maxOutputBytes: test.maxOutputBytes,
      signal: test.cancelled ? AbortSignal.abort(new Error('private cancellation reason')) : undefined,
    });
    const replayCalls = calls.splice(0);
    pageCount = 0;
    const startup = test.skipRead ? undefined : await record(() => readMemorySessionCheckpoint(sessions, 'session-1'));
    history.push({ ...test, result, replayCalls, startup, startupCalls: calls });
  }

  const lifecycle = [];
  for (const name of ['root', 'reader', 'read error', 'unavailable UI', 'concurrent']) {
    const role = ['reader', 'read error'].includes(name) ? 'reader' : 'root';
    const calls = [], capabilities = [], tools = [], handlers = new Map();
    const snapshot = createMemorySnapshot(createEmptyMemoryArtifact('/work/.memory'), '/work/.memory');
    let visible = false, finishRead, shouldFail = name === 'concurrent';
    const host = {
      async readCurrent() {
        calls.push({ kind: 'read' });
        if (['read error', 'unavailable UI'].includes(name)) throw new Error('private provider error');
        if (name === 'concurrent') return new Promise(resolve => { finishRead = resolve; });
        return snapshot;
      },
      async recordCheckpoint(checkpoint) {
        calls.push({ kind: 'checkpoint', checkpoint });
        if (shouldFail) { shouldFail = false; throw new Error('private write error'); }
      },
    };
    createMemoryExtension({ role, host })({
      ui: {
        async removeStatus(id) { calls.push({ kind: 'remove', id }); },
        async status(item) {
          calls.push({ kind: 'status', item });
          if (name === 'unavailable UI') throw new Error('no client');
        },
      },
      on(name, fn) { handlers.set(name, fn); },
      registerCapability(definition) { capabilities.push(definition); },
      registerTool(definition) { tools.push(definition); },
      sendMessage(message, options) { calls.push({ kind: 'message', message, options }); visible = true; },
    });
    const ctx = { sessionManager: {
      buildContextEntries: () => visible ? [memory('context', null)] : [],
      getSessionId: () => current.sessionId, getSessionFile: () => current.sessionFile,
      getLeafId: () => current.leafId, getBranch: () => [seed[0], ...seed.slice(3)],
    } };
    const emit = event => handlers.get(event)?.({}, ctx);
    if (name === 'concurrent') {
      const first = emit('session_start'), second = emit('session_tree');
      finishRead(null);
      await Promise.all([first, second]);
    } else {
      await emit('session_start');
      if (name === 'root') {
        await emit('session_start');
        visible = false;
        await emit('session_compact');
        visible = false;
        await emit('session_tree');
      }
    }
    await emit('agent_settled');
    if (name === 'concurrent') await emit('agent_settled');
    lifecycle.push({ name, role, snapshot, checkpoint: current, capabilities, tools, hooks: [...handlers.keys()], calls });
  }
  const output = JSON.stringify({ checkpoint, history, lifecycle }, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(fixture, output);
  else if (await readFile(fixture, 'utf8') !== output) throw Error('Memory lifecycle oracle differs');
  else console.log(`Memory lifecycle oracle: ${checkpoint.length} checkpoint, ${history.length} history, ${lifecycle.length} lifecycle cases`);
} finally { await rm(tmp, { recursive: true, force: true }); }

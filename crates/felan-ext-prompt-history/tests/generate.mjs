import { createHash } from 'node:crypto';
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { setImmediate } from 'node:timers/promises';
import * as matrix from './matrix.mjs';

const pkg = new URL('../../../original/packages/ext-prompt-history/', import.meta.url);
const temp = await mkdtemp('/tmp/felan-prompt-history-oracle-');
try {
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = `${temp}/${name}`;
    await mkdir(process.env[key]);
  }
  await access(new URL('dist/extension.js', pkg));
  await access(new URL('../agent-core/dist/index.js', pkg));
  await access(new URL('../session-protocol/dist/index.js', pkg));
  const load = path => import(new URL(path, pkg));
  const { default: extension, createPromptHistoryExtension, PROMPT_HISTORY_HINT, PROMPT_HISTORY_SCOPES } = await load('dist/extension.js');
  const { collectPrompts, limitedPrompts, searchPromptHistory } = await load('dist/history.js');
  const { createSessionsPromptHistory } = await load('dist/sessions.js');
  const { splitPromptHistoryText } = await load('dist/text.js');
  const core = await load('../agent-core/dist/index.js');
  const protocol = await load('../session-protocol/dist/index.js');

  const collection = { ...matrix.collection, result: collectPrompts(matrix.collection.entries, matrix.collection.metadata) };
  collection.invalidEntries = await Promise.all(matrix.invalidEntries.map(async input => ({ input, error: await message(() => collectPrompts([input], collection.metadata)) })));
  const fuzzy = {
    items: matrix.fuzzy.items,
    cases: matrix.fuzzy.queries.map(query => ({ query, ids: limitedPrompts(matrix.fuzzy.items, query).map(item => item.id) })),
  };
  const scans = [];
  for (const input of matrix.searchCases) {
    const calls = [], progress = [];
    const source = {
      cwd: '/project', sessionDirectory: '/ignored', getCurrentItems: () => [],
      host: {
        async listSessions(dir) {
          calls.push(['list', dir]);
          if (input.listFailed) throw Error('private list error');
          return input.saved.map(row => ({ id: row.id, label: row.title, timestamp: row.updatedAt }));
        },
        async readSession({ id }) {
          calls.push(['read', id]);
          const row = input.saved.find(row => row.id === id);
          if (row.failed) throw Error('private read error');
          if (row.missing) return undefined;
          return { cwd: row.cwd, name: row.title, entries: input.count ? matrix.makeBatchEntries(row, input.count) : row.entries };
        },
      },
    };
    const summary = ({ items, ...rest }) => ({ items: items.map(item => item.id), ...rest });
    const result = await searchPromptHistory(source, input.scope, input.query, state => progress.push(summary(state)), () => progress.length < (input.maxBatches ?? Infinity));
    scans.push({ input, calls, progress, result: summary(result) });
  }

  const sessions = [];
  for (const input of matrix.serviceCases) {
    const controller = new AbortController();
    const calls = [];
    const { info, checkpoint, page, last } = matrix.service;
    const lists = input.list ?? (input.largeCursor ? [{ items: [], nextCursor: matrix.materialize(input.largeCursor) }, { items: [info] }]
      : input.oversizedList ? [{ items: Array.from({ length: 257 }, (_, i) => ({ ...info, id: `page-${i}` })) }] : [{ items: [info] }]);
    const pages = input.pages ?? (input.oversizedJournal ? [{ ...last, entries: [matrix.entry('large', 'Z'.repeat(64 * 1024 * 1024))] }]
      : input.oversizedPage ? [{ ...last, entries: Array.from({ length: 257 }, (_, i) => matrix.entry(`page-${i}`, 'prompt')) }] : [page, last]);
    let listN = 0, pageN = 0;
    function checked(value) {
      if (value.error) throw Error(value.error);
      return value;
    }
    function opts({ cursor, limit, signal }) {
      return { ...(cursor === undefined ? {} : { cursor: cursor.length > 128 ? digest(cursor) : cursor }), limit, signal: signal === controller.signal };
    }
    const provider = {
      async list({ scope }, options) { calls.push(['list', scope, opts(options)]); return checked(lists[Math.min(listN++, lists.length - 1)]); },
      async checkpoint(id, { signal }) { calls.push(['checkpoint', id, signal === controller.signal]); return input.checkpoint ?? checkpoint; },
      async history(id, options) { calls.push(['history', id, options.at, opts(options)]); return checked(pages[Math.min(pageN++, pages.length - 1)]); },
    };
    const host = createSessionsPromptHistory(provider, controller.signal);
    let references;
    const outcomes = [];
    for (const step of input.steps) {
      if (step === 'abort-read') controller.abort(new Error('private cancellation'));
      try {
        let value;
        if (step === 'list') value = references = await host.listSessions('/ignored');
        else if (step === 'forged') value = await host.readSession({ ...references[0] });
        else if (step === 'other-host') value = await createSessionsPromptHistory(provider, controller.signal).readSession(references[0]);
        else value = await host.readSession(references[0]);
        outcomes.push({ value });
      } catch (e) {
        outcomes.push({ error: e.message, name: e.name });
      }
    }
    sessions.push({ input, outcomes, calls });
  }

  const text = matrix.textCases.map(input => {
    try {
      const raw = matrix.materialize(input);
      const { chunks, bytes } = splitPromptHistoryText(raw);
      if (chunks.join('') !== raw) throw Error('Text chunks did not preserve the original.');
      return { input, bytes, chunks: chunks.map(part => ({ bytes: Buffer.byteLength(JSON.stringify(part)), ...digest(part) })) };
    } catch (e) {
      return { input, error: e.message };
    }
  });

  function registrations(factory, service) {
    const bindings = { commands: new Map(), shortcuts: new Map(), hooks: new Map(), lookups: [] };
    const pi = {
      config: { displayMode: 'overlay' },
      services: { get(key) { bindings.lookups.push(key.key); return service; } },
      registerCommand: (key, value) => bindings.commands.set(key, value),
      registerShortcut: (key, value) => bindings.shortcuts.set(key, value),
      on: (key, handler) => bindings.hooks.set(key, handler),
    };
    return { pi, bindings, register: () => factory(pi) };
  }
  function regSummary({ bindings }) {
    const pairs = map => [...map].map(([key, { description }]) => [key, description]);
    return { commands: pairs(bindings.commands), shortcuts: pairs(bindings.shortcuts), hooks: [...bindings.hooks.keys()], lookups: bindings.lookups };
  }
  const missing = registrations(extension);
  const missingResult = message(() => missing.register());
  const bound = registrations(extension, {}); bound.register();
  const named = registrations(createPromptHistoryExtension({})); named.register();
  const registration = {
    required: extension.serviceRequirements.required.map(key => key.key),
    config: core.getExtensionConfigDefinition(extension) ?? null,
    hint: PROMPT_HISTORY_HINT, scopes: PROMPT_HISTORY_SCOPES,
    missing: { error: await missingResult, ...regSummary(missing) }, default: regSummary(bound), named: regSummary(named),
  };

  const ui = await collectUi(registrations, createPromptHistoryExtension, extension, protocol);
  const root = { registration, collection, fuzzy, scans, service: matrix.service, sessions, text, ui };
  const file = new URL('oracle.json', import.meta.url);
  const output = JSON.stringify(root) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, output);
  else if (await readFile(file, 'utf8') !== output) throw Error('Prompt history recording differs.');
} catch (error) {
  if (error.code === 'ENOENT' && error.path?.includes('/dist/') || error.code === 'ERR_MODULE_NOT_FOUND' && /(?:\/dist\/|package .* imported from)/u.test(error.message)) {
    console.error(`Skipping live prompt-history oracle: built TypeScript or its dependencies are missing. ${error.message}`);
  } else {
    throw error;
  }
} finally {
  await rm(temp, { recursive: true, force: true });
}

function digest(value) {
  return { sha256: createHash('sha256').update(value).digest('hex') };
}

function deferred() {
  return Promise.withResolvers();
}

async function message(fn) {
  try { await fn(); return null; } catch (e) { return e.message; }
}

async function collectUi(registrations, createPromptHistoryExtension, extension, { parseUiPresentation }) {
  function fixture({ entries = matrix.live, saved = [], late = false, closeFailed = false, direct = false } = {}) {
    const history = [], rows = new Map(), calls = [], closed = [];
    const initial = late ? deferred() : null;
    const entered = deferred();
    const batch = deferred(), reads = deferred();
    const updateEntered = deferred();
    let gateReads = false, traceChanged = deferred(), updateGate;
    const change = () => { traceChanged.resolve(); traceChanged = deferred(); };
    const service = {
      async list({ scope }) {
        calls.push(['list', scope]);
        return { items: saved.map(({ id, cwd, title, updatedAt }) => ({ id, root: id, title, cwd, updatedAt, state: 'open' })) };
      },
      async checkpoint(id) {
        calls.push(['checkpoint', id]);
        return { sessionId: id, revision: `revision-${id}`, branch: null, byteLength: 4096, transcriptDigest: 'digest' };
      },
      async history(id) {
        calls.push(['history', id]);
        if (gateReads) {
          if (calls.filter(row => row[0] === 'history').length === 4) reads.resolve();
          await batch.promise;
        }
        return { sessionId: id, revision: `revision-${id}`, branch: null, entries: saved.find(r => r.id === id).entries };
      },
    };
    const host = {
      async listSessions(dir) { calls.push(['direct-list', dir]); return saved.map(row => ({ id: row.id, label: row.title, timestamp: row.updatedAt })); },
      async readSession(reference) { calls.push(['direct-read', reference.id]); const row = saved.find(r => r.id === reference.id); return { cwd: row.cwd, name: row.title, entries: row.entries }; },
    };
    const { pi, bindings, register } = registrations(direct ? createPromptHistoryExtension(host) : extension, service);
    pi.ui = { async present(element, options) {
      parseUiPresentation(element);
      entered.resolve();
      if (initial) await initial.promise;
      const row = { current: element, options, open: true };
      rows.set(element.id, row);
      history.push(element); change();
      return {
        async update(element) {
          if (!row.open || element.id !== row.current.id || element.revision <= row.current.revision) throw Error('Bad update.');
          const gate = updateGate;
          updateGate = undefined;
          if (gate) { updateEntered.resolve(); await gate.promise; }
          parseUiPresentation(element);
          row.current = element; history.push(element); change();
        },
        async close() {
          if (closeFailed) throw Error('private close failure');
          if (!row.open) throw Error('Already closed.');
          row.open = false; closed.push(element.kind); change();
        },
      };
    } };
    const ctx = {
      cwd: '/project', get ui() { throw Error('Native UI must not be used.'); }, get hasUI() { throw Error('Do not check hasUI.'); }, get mode() { throw Error('Do not check client mode.'); },
      sessionManager: {
        getSessionDir: () => '/ignored', getSessionFile: () => '/ignored/current.jsonl', getSessionId: () => 'current',
        getCwd: () => '/project', getSessionName: () => 'Live', getEntries: () => entries,
      },
    };
    register();
    const row = kind => [...rows.values()].find(r => r.current.kind === kind && (r.open || kind === 'view'));
    const view = () => row('view').current;
    const doc = () => row('document').current;
    const wait = async predicate => { while (!predicate()) await traceChanged.promise; };
    const settled = () => wait(() => row('view') && !view().actions.some(a => a.id === 'cancel-search'));
    const invoke = (element, actionId, patch = {}) => {
      const action = element.actions.find(a => a.id === actionId);
      const { signalAborted, ...request } = patch;
      const options = rows.get(element.id).options;
      return options.onAction({ elementId: element.id, revision: element.revision, actionId, outcome: action?.outcome ?? 'submit', values: {}, ...request }, {
        requestId: 'action', signal: signalAborted ? AbortSignal.abort() : options.signal,
      });
    };
    return {
      calls, closed, history, entered, initial, view, doc, invoke, wait, settled, reads, batch,
      search: (scope, query = '') => invoke(view(), 'search', { values: { query, scope } }),
      gateReads: () => { gateReads = true; },
      gateUpdate: () => { const gate = updateGate = deferred(); return { gate, entered: updateEntered }; },
      mutateEntries: value => { entries = value; },
      open: key => key ? bindings.shortcuts.get(key).handler(ctx) : bindings.commands.get('prompt-history').handler('ignored', ctx),
      shutdown: bindings.hooks.get('session_shutdown'),
    };
  }

  function normalize(value, id) {
    return JSON.parse(JSON.stringify(value, (key, part) => {
      if (key === 'markdown' && Buffer.byteLength(part) > 256) return { bytes: Buffer.byteLength(part), ...digest(part) };
      if (typeof part === 'string' && part.startsWith(id)) return `$VIEW${part.slice(id.length)}`;
      return part;
    }));
  }
  const f = fixture({ saved: matrix.saved });
  await f.open(); await f.settled();
  const duplicateOpen = await message(() => f.open('ctrl+r'));
  const old = f.view();
  f.mutateEntries(matrix.fresh);
  await f.search('session'); await f.settled();
  const invalid = [];
  for (const [action, input] of matrix.invalidActions) {
    const { stale, longQuery, ...patch } = input;
    if (longQuery) patch.values = { query: matrix.materialize(longQuery), scope: 'all' };
    invalid.push(await message(() => f.invoke(stale ? old : f.view(), action, patch)));
  }
  await f.invoke(f.view(), 'detail', { itemId: f.view().items[0].id });
  await f.invoke(f.doc(), 'back');
  await f.search('project'); await f.settled();
  await f.search('all'); await f.settled();
  await f.search('all', 'ndl oth'); await f.settled();
  const long = matrix.materialize(matrix.longPrompt);
  f.mutateEntries([matrix.entry('long', long)]);
  await f.search('session'); await f.settled();
  await f.invoke(f.view(), 'detail', { itemId: f.view().items[0].id });
  while (f.doc().actions.some(a => a.id === 'next')) await f.invoke(f.doc(), 'next');
  await f.invoke(f.doc(), 'previous');
  await f.invoke(f.doc(), 'back');
  await f.invoke(f.view(), 'close');
  const afterClose = await message(() => f.invoke(f.view(), 'detail', { itemId: f.view().items[0].id }));
  await f.shutdown();
  const flow = {
    live: matrix.live, fresh: matrix.fresh, saved: matrix.saved, long: matrix.longPrompt, invalidActions: matrix.invalidActions,
    duplicateOpen, invalid, afterClose, calls: f.calls, closed: f.closed, history: normalize(f.history, old.id),
  };

  const progress = [];
  for (const count of [1, 20]) {
    const saved = matrix.many.map(row => ({ ...row, entries: count === 1 && row.updatedAt > 5 ? [] : matrix.makeBatchEntries(row, count) }));
    const h = fixture({ saved });
    await h.open('super+r'); await h.settled();
    await h.search('all'); await h.settled();
    await h.shutdown();
    progress.push({ saved, titles: h.history.map(x => x.title), readCount: h.calls.filter(row => row[0] === 'history').length });
  }

  const races = [];
  for (const cancel of [true, false]) {
    const saved = matrix.many.map(row => ({ ...row, entries: matrix.makeBatchEntries(row, 1) }));
    const h = fixture({ saved });
    await h.open(); await h.settled();
    h.gateReads();
    await h.search('all'); await h.reads.promise;
    if (cancel) {
      await h.invoke(h.view(), 'cancel-search');
      await h.search('session'); await h.settled();
    }
    let done = false;
    const shutdown = h.shutdown().then(() => { done = true; });
    await setImmediate();
    const whileBlocked = { done, closed: [...h.closed] };
    h.batch.resolve(); await shutdown;
    races.push({ cancel, saved, whileBlocked, titles: h.history.map(x => x.title), calls: h.calls.filter(row => row[0] === 'history'), closed: h.closed });
  }

  const h = fixture();
  await h.open(); await h.settled();
  const before = h.view(), update = h.gateUpdate();
  const a = h.invoke(before, 'search', { values: { scope: 'session', query: 'hello' } });
  await update.entered.promise;
  const b = message(() => h.invoke(before, 'search', { values: { scope: 'all', query: '' } }));
  update.gate.resolve();
  await a;
  const queued = { rejected: await b };
  await h.settled(); await h.shutdown();
  queued.calls = h.calls;

  const late = [];
  for (const direct of [false, true]) {
    const l = fixture({ late: true, direct });
    const opening = message(() => l.open());
    await l.entered.promise;
    const shutdown = l.shutdown();
    l.initial.resolve();
    late.push({ direct, error: await opening, shutdown: await message(() => shutdown), closed: l.closed });
  }
  const broken = fixture({ closeFailed: true });
  await broken.open(); await broken.settled();
  const cleanup = [await message(broken.shutdown), await message(broken.shutdown)];
  return { flow, progress, races, queued, late, cleanup };
}

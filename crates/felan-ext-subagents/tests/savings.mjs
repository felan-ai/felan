import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';

const source = new URL('../../../original/packages/ext-subagents/dist/explore-savings.js', import.meta.url);
try {
  await access(source);
} catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.warn('SKIP: built subagents dist is missing.');
  process.exit(0);
}

const temp = await mkdtemp('/tmp/felan-subagents-savings-');
try {
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = `${temp}/${name}`;
    await mkdir(process.env[key]);
  }
  await generate();
} finally {
  await rm(temp, { recursive: true, force: true });
}

async function generate() {
  const { registerExploreRoutingSavings: register } = await import(source);
  const parent = { provider: 'test', id: 'parent' };
  const child = { provider: 'test', id: 'child' };
  const usage = { input: 10, output: 5, cacheRead: 2, cacheWrite: 3, cacheWrite1h: 1, cost: 0.4 };
  const path = 'savings/explore-routing/child.json';
  const record = (overrides = {}) => ({ id: 'child', parent: 'parent', label: 'explore', state: 'running', model: child, ...overrides });
  const completed = (overrides = {}) => record({ state: 'completed', result: { text: 'Found it', truncated: false }, usage, ...overrides });
  const gate = () => Promise.withResolvers();

  function fixture({ files = new Map(), current = 'parent', initial = [], pageSize = 100, failStorage = false, failListing = false, missing } = {}) {
    const listeners = new Set(), hooks = new Map(), queries = [], reports = [];
    let rows = initial, onList, onReport, subscribes = 0;
    const storage = {
      async readFile(name) { if (failStorage || !files.has(name)) throw Error('unreadable'); return Buffer.from(files.get(name)); },
      async writeFile(name, bytes) { if (failStorage) throw Error('unwritable'); files.set(name, Buffer.from(bytes).toString()); },
      async mkdir() {},
    };
    const service = {
      subscribe(listener) { subscribes++; listeners.add(listener); return () => listeners.delete(listener); },
      async executions({ includeDescendants, cursor }) {
        queries.push([includeDescendants, cursor ?? null]);
        if (failListing) { failListing = false; throw Error('unavailable'); }
        if (onList) { const call = onList; onList = undefined; return call(); }
        const visible = rows.filter(row => includeDescendants || row.parent === current);
        const offset = Number(cursor ?? 0), end = offset + pageSize;
        return { items: visible.slice(offset, end), nextCursor: end < visible.length ? String(end) : undefined };
      },
    };
    const tracker = register({
      ...(missing === 'runtime' ? {} : { runtime: { storage: () => storage } }),
      ...(missing === 'reporter' ? {} : { savings: { async report(measurement) { reports.push(measurement); await onReport?.(); } } }),
      on: (name, hook) => hooks.set(name, hook),
    }, service);
    function emit(next, kind = 'execution') {
      rows = next;
      for (const listener of listeners) listener({ kind, id: 'child' });
    }
    return {
      tracker, files, listeners, hooks, reports, queries, emit,
      get subscribes() { return subscribes; },
      blockList() {
        const entered = gate(), release = gate();
        onList = async () => { entered.resolve(); await release.promise; return { items: [] }; };
        return { entered: entered.promise, release: release.resolve };
      },
      onReport(handler) { onReport = handler; },
      start: () => hooks.get('session_start')(),
      shutdown: () => hooks.get('session_shutdown')(),
      track: (id = 'child', model = parent) => tracker.trackSpawn(model, async () => record({ id })),
      async observe(next) { emit(next); await tracker.settle(); },
      snapshot: () => ({ reports: [...reports], files: Object.fromEntries([...files].sort(([a], [b]) => a.localeCompare(b))) }),
    };
  }

  const cases = {};
  async function scenario(name, run, options) {
    const f = fixture(options);
    await f.start();
    await run(f);
    await f.shutdown();
    cases[name] = f.snapshot();
  }

  await scenario('duplicate', async f => {
    await f.track(); f.emit([completed()]); f.emit([completed()]); await f.tracker.settle(); await f.observe([completed()]);
  });
  for (const [name, patch] of Object.entries({
    'same-model': { model: { provider: 'TEST', id: 'PARENT' } },
    'non-explore': { label: 'general' },
    'empty': { result: { text: '\ufeff \n ', truncated: false } },
    failed: { state: 'failed' }, cancelled: { state: 'cancelled' }, queued: { state: 'queued' }, running: { state: 'running' },
  })) {
    await scenario(name, async f => { await f.track(); await f.observe([completed(patch)]); });
  }
  await scenario('missing-model-usage-zero', async f => {
    await f.track();
    await f.observe([completed({ model: undefined, usage: undefined })]);
    await f.observe([completed({ model: undefined })]);
    await f.observe([completed({ usage: { ...usage, cost: 0.5 } })]);
  });
  await scenario('failed-continuation', async f => {
    await f.track(); await f.observe([completed({ state: 'failed' })]); await f.observe([record()]);
    await f.observe([completed({ usage: { input: 11, output: 7, cacheRead: 5, cacheWrite: 7, cacheWrite1h: 6, cost: 0.5 } })]);
  });
  for (const key of Object.keys(usage)) {
    await scenario(`negative-${key}`, async f => {
      await f.track(); await f.observe([completed({ state: 'failed' })]);
      const reset = { ...usage, [key]: 0 };
      await f.observe([completed({ usage: reset })]);
      await f.observe([completed({ usage: { ...reset, output: reset.output + 1 } })]);
    });
  }
  await scenario('unrecorded-parent', async f => {
    await f.observe([record()]); await f.observe([completed({ usage: { ...usage, output: 10 } })]);
  }, { initial: [completed()] });
  for (const absent of [true, false]) {
    const first = fixture();
    await first.start(); await first.track();
    if (!absent) await first.observe([completed()]);
    await first.shutdown();
    await scenario(absent ? 'restored-parent' : 'restored-watermark', async f => {
      if (!absent) await f.observe([completed({ usage: { ...usage, output: 7 } })]);
    }, { initial: [completed()], files: first.files });
  }

  const outer = fixture({ pageSize: 1 }), inner = fixture({ files: outer.files, current: 'child' });
  await outer.track(); await outer.track('sibling'); await inner.track('nested', child);
  await outer.start(); await inner.start();
  const rows = [completed(), completed({ id: 'sibling' }), completed({ id: 'nested', parent: 'child', model: parent })];
  await outer.observe(rows); await inner.observe(rows); await outer.shutdown(); await inner.shutdown();
  cases.pagination = { ...outer.snapshot(), nested: inner.reports, queries: outer.queries };

  for (const [name, content] of Object.entries({
    corrupt: 'not json', version: '{"version":2}', invalid: '{"version":1,"entry":{"executionId":"child","usage":{"input":-1}}}',
    'null-parent': '{"version":1,"entry":{"executionId":"child","parentModel":null}}',
    oversized: `{"version":1,"entry":{"executionId":"child","padding":"${'x'.repeat(4096)}"}}`,
  })) {
    await scenario(name, async f => { await f.track(); await f.observe([completed()]); }, { files: new Map([[path, content]]) });
  }
  await scenario('encoded-id', async f => {
    const id = 'a/../🌟!?%'; await f.track(id); await f.observe([completed({ id })]);
  });
  await scenario('failures', async f => {
    await f.track(); f.onReport(() => { throw Error('reporter unavailable'); });
    await f.observe([completed()]); await f.observe([completed()]);
  }, { failStorage: true, failListing: true });

  await scenario('burst', async f => {
    await f.track();
    const blocked = f.blockList(); f.emit([]); await blocked.entered;
    for (let i = 0; i < 5; i++) f.emit([completed()]);
    blocked.release(); await f.tracker.settle();
    cases.burstQueries = f.queries;
  });
  await scenario('lazy-subscribe', async f => {
    await f.start(); const before = f.subscribes;
    await f.track(); f.emit([completed()], 'history'); await f.tracker.settle();
    cases.lazySubscribe = { before, after: f.subscribes, queries: f.queries };
  });
  {
    const f = fixture(), entered = gate(), release = gate();
    await f.start(); await f.track();
    f.onReport(async () => { entered.resolve(); await release.promise; });
    f.emit([completed()]); await entered.promise;
    let done = false;
    const shutdown = f.shutdown().then(() => { done = true; });
    cases.shutdownPending = { done, listeners: f.listeners.size };
    release.resolve(); await shutdown;
    f.emit([completed({ usage: { ...usage, input: 100 } })]); await f.tracker.settle();
    cases.shutdown = f.snapshot();
  }
  for (const missing of ['runtime', 'reporter']) {
    const f = fixture({ missing });
    cases[`missing-${missing}`] = { tracker: Boolean(f.tracker), hooks: [...f.hooks.keys()] };
  }

  await scenario('spawn-model', async f => {
    let model = { ...parent };
    await f.tracker.trackSpawn(model, async () => { model = child; return record({ model }); });
    f.emit([completed()]);
  });
  await scenario('fast-admission', async f => {
    const blocked = f.blockList(); f.emit([]); await blocked.entered;
    let entered = false;
    const tracked = f.tracker.trackSpawn(parent, async () => { entered = true; const row = completed(); f.emit([row]); return row; });
    cases.fastAdmissionEnteredWhileBusy = entered;
    blocked.release(); await tracked;
  }, { initial: [completed({ id: 'earlier' })] });
  for (const mode of ['untracked', 'missing-parent', 'failed-admission']) {
    await scenario(mode, async f => {
      if (mode === 'missing-parent') await f.track('child', { provider: '', id: '' });
      if (mode === 'failed-admission') await f.tracker.trackSpawn(parent, () => Promise.reject(Error('denied'))).catch(() => {});
      f.emit([completed()]);
    });
  }

  const target = new URL('savings.json', import.meta.url);
  const bytes = JSON.stringify(cases, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(target, bytes);
  else if (await readFile(target, 'utf8') !== bytes) throw Error('Original explore savings output differs.');
  console.log(`Checked ${Object.keys(cases).length} explore savings observations.`);
}

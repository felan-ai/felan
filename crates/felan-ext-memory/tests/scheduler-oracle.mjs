import { access, mkdir, mkdtemp, readFile, realpath, rename, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const pkg = new URL('../../../original/packages/ext-memory/dist/', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const fixture = new URL('./scheduler.json', import.meta.url);
try { await Promise.all([access(new URL('daemon-provider.js', pkg)), access(core)]); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory or agent-core build is absent');
  process.exit(77);
}

const temporary = await mkdtemp('/tmp/felan-memory-scheduler-');
try {
  const root = await realpath(temporary);
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(root, name);
    await mkdir(process.env[key]);
  }
  const { HostAgentRuntime } = await import(core);
  const { createMemoryDaemonProvider } = await import(new URL('daemon-provider.js', pkg));
  const { resolveLocalMemoryProject } = await import(new URL('local/project.js', pkg));
  const { acquireSharedLocalMemoryCoordinator } = await import(new URL('local/shared.js', pkg));
  const { LocalMemoryStore } = await import(new URL('local/store.js', pkg));
  const { createSessionCheckpoint } = await import(new URL('index.js', pkg));
  const results = {};
  const model = { provider: 'openai', id: 'gpt-5-mini', input: ['text'] };
  const now = '2026-01-02T03:04:05.000Z';
  const entries = [{ type: 'message', id: 'entry', parentId: null, timestamp: now,
    message: { role: 'user', content: 'Remember the project preference.', timestamp: Date.parse(now) } }];
  const summary = '# Memory summary\n\nPublished by the scheduler.\n';
  const defer = () => Promise.withResolvers();
  const wait = async (label, condition) => {
    const end = performance.now() + 15_000;
    while (true) {
      const result = await condition();
      if (result) return result;
      if (performance.now() >= end) throw new Error(`Timed out waiting for ${label}`);
      await new Promise(resolve => setTimeout(resolve, 10));
    }
  };
  const capture = async operation => {
    try { await operation(); return null; }
    catch (error) { return error.message; }
  };
  const pick = status => ({ enabled: status.enabled, state: status.state, pending: status.pendingCheckpoints,
    failures: status.consecutiveFailures ?? 0, message: status.message ?? null });
  const git = async cwd => {
    await mkdir(join(cwd, '.git/objects'), { recursive: true });
    await mkdir(join(cwd, '.git/refs'));
    await writeFile(join(cwd, '.git/HEAD'), 'ref: refs/heads/main\n');
  };
  async function run(name, scenario) {
    const base = join(root, name);
    const cwd = join(base, 'workspace');
    const agentDir = join(base, 'agent');
    await Promise.all([cwd, agentDir].map(path => mkdir(path, { recursive: true })));
    const paths = new Map();
    const calls = { list: [], history: [], checkpoint: [], workers: [], abort: 0, dispose: 0, selectors: [], warnings: [], scopes: 0 };
    let page;
    let prompt;
    let available;
    const entered = defer();
    const released = defer();
    const sessions = {
      current: { id: 'host', root: 'host' },
      async list({ scope }, { cursor, limit } = {}) {
        calls.list.push([scope, cursor ?? null, limit ?? null]);
        const infos = [...paths].map(([id, cwd]) => ({ id, root: id, cwd, title: '', updatedAt: 0, state: 'closed' }));
        if (page && cursor === undefined) return { items: infos.filter(info => info.id === page), nextCursor: 'next' };
        return { items: page ? infos.filter(info => info.id !== page) : infos };
      },
      async checkpoint(id) { calls.checkpoint.push(id); return { sessionId: id, revision: 'fixed', branch: 'entry' }; },
      async history(id) { calls.history.push(id); return { sessionId: id, revision: 'fixed', branch: 'entry', entries }; },
    };
    const runtime = new HostAgentRuntime(cwd, { agentDir, pathAccess: 'host', sessionStorageRoot: base, agentStorageRoot: agentDir });
    runtime.logger.warn = message => calls.warnings.push(message);
    const lifetime = new AbortController();
    const shared = acquireSharedLocalMemoryCoordinator({ agentDir });
    const attach = shared.coordinator.attach.bind(shared.coordinator);
    const attachments = [];
    let coordinatorDisposals = 0;
    const dispose = shared.coordinator.dispose.bind(shared.coordinator);
    shared.coordinator.dispose = async () => { coordinatorDisposals++; await dispose(); };
    shared.coordinator.attach = options => {
      const attachment = attach(options);
      if (options.persistent) attachments.push({ options, attachment });
      return attachment;
    };
    const openWorker = async options => {
      calls.workers.push({ provider: options.model.provider, id: options.model.id });
      const index = calls.workers.length;
      let tools;
      return {
        async bindExtensions() {}, getActiveToolNames: () => tools,
        setActiveToolsByName(names) { tools = names; }, subscribe: () => () => {},
        thinkingLevel: 'medium', messages: [{ role: 'assistant', stopReason: 'stop' }],
        async abort() { calls.abort++; released.resolve(); },
        async dispose() { calls.dispose++; },
        async prompt() {
          if (prompt) await prompt(index);
          await options.runtime.writeFile('.memory/summary.md', new TextEncoder().encode(summary));
        },
      };
    };
    const maintenance = { agentDir, signal: lifetime.signal, openWorker,
      async allowedModels() { calls.scopes++; return typeof available === 'function' ? available() : available; },
      sessions(selector) { calls.selectors.push(selector.kind); return sessions; },
      modelRuntime: { getModel: (provider, id) => provider === model.provider && id === model.id ? model : undefined },
    };
    const models = { getAvailable: async () => [model] };
    const environment = { runtime, sessions, openWorker };
    let provider;
    const make = async (options = {}, writable = true) => {
      provider = await createMemoryDaemonProvider({ runtime, ...options }).create({ services: { get(contract) {
        if (contract.id === 'felan.host.maintenance') return maintenance;
        if (contract.id === 'felan.host.models' && writable) return models;
      } } });
      return provider;
    };
    const allStatus = () => provider.implementations[0].value.status();
    const status = async () => pick((await allStatus())[0].status);
    const seed = async (path, count, pending = count) => {
      await mkdir(path, { recursive: true });
      const store = new LocalMemoryStore(environment, agentDir, await resolveLocalMemoryProject(environment, path));
      await store.initialize();
      for (let i = 0; i < count; i++) {
        const id = `source-${paths.size}`;
        paths.set(id, path);
        if (i < pending) await store.recordCheckpoint(cursor(id));
      }
      return store;
    };
    const cursor = id => createSessionCheckpoint({ getSessionId: () => id, getSessionFile: () => id, getLeafId: () => 'entry', getBranch: () => entries });
    const success = store => wait('published memory', async () => (await store.readControl()).lastOutcome?.status === 'success');
    const inspect = async store => {
      const control = await store.readControl();
      return { pending: await store.pendingAcceptedUpdates(), outcome: control.lastOutcome?.status ?? null, failures: control.consecutiveFailures };
    };
    const normalize = (text, run) => text.replaceAll(run, '<run>').replaceAll(/20\d\d-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/gu, '<time>');
    const bytes = async store => {
      const run = (await store.readControl()).lastOutcome.runId;
      return { state: normalize(await readFile(store.statePath, 'utf8'), run),
        control: normalize(await readFile(store.controlPath, 'utf8'), run), summary: await readFile(join(store.currentDirectory, 'summary.md'), 'utf8') };
    };
    const realTimeout = globalThis.setTimeout;
    const realInterval = globalThis.setInterval;
    const realClearTimeout = globalThis.clearTimeout;
    let tick;
    let wake;
    let wakeTimer;
    const deadlines = new Map();
    globalThis.setTimeout = (fn, delay, ...args) => {
      if (delay === 2_000) { wake = fn; wakeTimer = realTimeout(() => {}, 600_000).unref(); return wakeTimer; }
      if (delay === 30_000) {
        const timer = realTimeout(() => {}, 600_000).unref();
        deadlines.set(timer, fn);
        return timer;
      }
      return realTimeout(fn, delay, ...args);
    };
    globalThis.clearTimeout = timer => { deadlines.delete(timer); realClearTimeout(timer); };
    globalThis.setInterval = (fn, delay) => {
      if (delay !== 600_000) return realInterval(fn, delay);
      tick = fn;
      return realInterval(() => {}, delay);
    };
    try {
      results[name] = await scenario({ cwd, base, runtime, shared, environment, models, calls, attachments, lifetime,
        make, allStatus, status, seed, cursor, success, inspect, bytes, entered, released, deadlines,
        retain: () => acquireSharedLocalMemoryCoordinator({ agentDir }), coordinatorDisposed: () => coordinatorDisposals > 0,
        scoped: value => { available = value; }, scripted: value => { prompt = value; }, page: id => { page = id; },
        tick: () => tick(), wake: () => { realClearTimeout(wakeTimer); wake(); } });
    } finally {
      released.resolve();
      try { await provider?.dispose(); await shared.release(); }
      finally {
        globalThis.setTimeout = realTimeout;
        globalThis.setInterval = realInterval;
        globalThis.clearTimeout = realClearTimeout;
      }
    }
  }

  await run('unattended-publication', async f => {
    const store = await f.seed(f.cwd, 5);
    const provider = await f.make();
    const before = { projects: (await f.allStatus()).length, scopes: f.calls.scopes, workerCount: f.calls.workers.length };
    await provider.activate();
    await provider.activate();
    await f.success(store);
    await provider.settle('drain');
    return { before, attachmentCount: f.attachments.length, workers: f.calls.workers, disposed: f.calls.dispose,
      store: await f.inspect(store), files: await f.bytes(store) };
  });
  await run('late-publication', async f => {
    const provider = await f.make();
    await provider.activate();
    const before = (await f.allStatus()).length;
    const store = await f.seed(f.cwd, 5);
    const other = f.shared.coordinator.attach({ environment: f.environment, models: f.models, scheduling: false });
    try { await other.status(f.cwd); await other.recordCheckpoint(f.cwd, f.cursor('late')); }
    finally { await other.detach(); }
    f.wake();
    await f.success(store);
    await provider.settle('drain');
    return { before, attachmentCount: f.attachments.length, workers: f.calls.workers, store: await f.inspect(store) };
  });
  await run('team-selector', async f => {
    const team = [];
    const provider = await f.make({ discover: false, projects: [f.cwd], selector(project) {
      team.push(project.canonicalRoot === f.cwd);
      return { kind: 'all' };
    } });
    await provider.activate();
    const status = await f.status();
    return { team, selectors: f.calls.selectors, status };
  });
  await run('nested-history-pages', async f => {
    await git(f.cwd);
    await f.seed(join(f.base, 'other'), 1, 0);
    const store = await f.seed(join(f.cwd, 'packages/app'), 5, 0);
    f.page('source-0');
    const provider = await f.make({ discover: false, projects: [f.cwd] });
    await provider.activate();
    await f.success(store);
    await provider.settle('drain');
    return { pages: f.calls.list, checkpoint: [...new Set(f.calls.checkpoint)].sort(), history: [...new Set(f.calls.history)].sort(),
      store: await f.inspect(store), attachmentCount: f.attachments.length };
  });
  await run('paginated-read-access', async f => {
    await f.seed(join(f.base, 'other'), 1, 0);
    await f.seed(f.cwd, 1, 0);
    f.page('source-0');
    const provider = await f.make({ discover: false, projects: [f.cwd] }, false);
    await provider.activate();
    await f.status();
    const history = f.attachments[0].options.environment.sessions;
    const first = await history.list({ scope: 'visible' }, { limit: 1 });
    const next = await history.list({ scope: 'visible' }, { cursor: first.nextCursor, limit: 1 });
    return { first: first.items.map(item => item.id), cursor: first.nextCursor,
      next: next.items.map(item => item.id), checkpoint: (await history.checkpoint('source-0')).sessionId,
      history: (await history.history('source-0')).sessionId, pages: f.calls.list };
  });
  await run('refresh-git-session-cache', async f => {
    await f.seed(join(f.cwd, 'nested'), 1, 0);
    const provider = await f.make({ discover: false, projects: [f.cwd] }, false);
    await provider.activate();
    await f.status();
    const history = f.attachments[0].options.environment.sessions;
    const listed = async () => (await history.list({ scope: 'visible' })).items.map(info => info.id);
    const before = await listed();
    await git(f.cwd);
    f.tick();
    await f.status();
    return { before, after: await listed() };
  });
  await run('explicit-roots', async f => {
    await f.seed(join(f.base, 'other'), 1);
    const nested = join(f.cwd, 'nested');
    await f.seed(nested, 1, 0);
    const provider = await f.make({ discover: false, projects: [nested, `${nested}/.`] }, false);
    await provider.activate();
    const roots = async () => (await f.allStatus()).map(entry => entry.projectRoot.replace(f.base, '<base>'));
    const before = await roots();
    await git(f.cwd);
    f.tick();
    const after = await roots();
    return { before, after };
  });
  await run('model-scope-change', async f => {
    f.scoped([model]);
    const provider = await f.make({ discover: false, projects: [f.cwd] });
    await provider.activate();
    const before = await f.status();
    f.tick();
    const unchanged = await f.status();
    f.scoped([]);
    f.tick();
    const empty = await f.status();
    const store = await f.seed(f.cwd, 5);
    f.tick();
    await wait('empty scope block', async () => (await f.status()).state === 'blocked');
    const noModel = await f.status();
    const blockedStore = await f.inspect(store);
    f.scoped([model]);
    f.tick();
    await f.success(store);
    await provider.settle('drain');
    return { before, unchanged, empty, noModel, blockedStore, workers: f.calls.workers, store: await f.inspect(store) };
  });
  for (const failure of ['configuration-read', 'malformed-scope']) {
    await run(`scope-recovery-${failure}`, async f => {
      const store = await f.seed(f.cwd, 5);
      f.scoped(failure === 'configuration-read' ? () => { throw new Error('injected scope read failure'); } : { invalid: true });
      const provider = await f.make();
      await provider.activate();
      const before = await f.status();
      const other = f.shared.coordinator.attach({ environment: f.environment, models: f.models, scheduling: false });
      try { await other.status(f.cwd); await other.recordCheckpoint(f.cwd, f.cursor('late')); }
      finally { await other.detach(); }
      f.scoped(undefined);
      f.wake();
      await f.success(store);
      await provider.settle('drain');
      return { before, warnings: f.calls.warnings, workers: f.calls.workers, store: await f.inspect(store), attachmentCount: f.attachments.length };
    });
  }
  await run('pending-scope', async f => {
    const store = await f.seed(f.cwd, 5);
    const pending = defer();
    f.scoped(() => pending.promise);
    const provider = await f.make();
    await provider.activate();
    const before = { scopes: f.calls.scopes, listings: f.calls.list.length, workers: f.calls.workers.length };
    pending.resolve();
    await f.success(store);
    await provider.settle('drain');
    return { before, workers: f.calls.workers, store: await f.inspect(store) };
  });
  for (const mode of ['dispose', 'drain', 'abort']) {
    await run(`hung-scope-${mode}`, async f => {
      await f.seed(f.cwd, 1);
      f.scoped(() => new Promise(() => {}));
      const provider = await f.make();
      await provider.activate();
      let listed = false;
      const listing = f.allStatus().then(result => { listed = true; return result; });
      await Promise.resolve();
      const before = { listed, deadlines: f.deadlines.size };
      let status;
      if (mode === 'abort') f.lifetime.abort();
      else {
        const timer = [...f.deadlines.values()][0];
        timer();
        status = pick((await listing)[0].status);
      }
      const error = await capture(() => mode === 'dispose' ? provider.dispose() : provider.settle('drain'));
      return { before, status: status ?? null, error, projects: (await listing).length, warnings: f.calls.warnings,
        deadlines: f.deadlines.size, workers: f.calls.workers };
    });
  }
  await run('interrupted-worker', async f => {
    f.scripted(async index => { if (index === 1) throw new DOMException('interrupted', 'AbortError'); });
    const store = await f.seed(f.cwd, 5);
    const provider = await f.make();
    await provider.activate();
    await f.success(store);
    const reactivation = await capture(() => provider.activate());
    await provider.settle('drain');
    return { reactivation, workers: f.calls.workers, disposed: f.calls.dispose, store: await f.inspect(store), attachmentCount: f.attachments.length };
  });
  for (const count of [1, 5]) {
    await run(`missing-root-${count}`, async f => {
      const store = await f.seed(f.cwd, count);
      await rename(f.cwd, `${f.cwd}-moved`);
      const provider = await f.make();
      await provider.activate();
      await wait('unavailable project root', async () => (await f.status()).state === 'blocked');
      const blocked = await f.status();
      const before = await f.inspect(store);
      f.tick();
      await f.status();
      await rename(`${f.cwd}-moved`, f.cwd);
      f.tick();
      if (count === 5) await f.success(store);
      const recovered = await wait('idle after project root recovery', async () => {
        const status = await f.status();
        return status.state === 'idle' ? status : undefined;
      });
      await provider.settle('drain');
      return { blocked, before, recovered, workers: f.calls.workers, store: await f.inspect(store) };
    });
  }
  await run('initialization-retry', async f => {
    const store = await f.seed(f.cwd, 5);
    await rm(store.stagingDirectory, { recursive: true });
    await writeFile(store.stagingDirectory, 'temporarily unavailable');
    const provider = await f.make();
    await provider.activate();
    await f.allStatus();
    const before = { attachmentCount: f.attachments.length, workerCount: f.calls.workers.length };
    await rm(store.stagingDirectory);
    f.tick();
    await f.success(store);
    await provider.settle('drain');
    return { before, attachmentCount: f.attachments.length, workers: f.calls.workers, store: await f.inspect(store) };
  });
  for (const mode of ['host-abort', 'force']) {
    await run(`drain-${mode}`, async f => {
      f.scripted(async () => {
        f.entered.resolve();
        await f.released.promise;
        if (mode === 'host-abort') throw new DOMException('Host closed', 'AbortError');
      });
      const store = await f.seed(f.cwd, 5);
      const provider = await f.make();
      await provider.activate();
      await f.entered.promise;
      const busyBefore = provider.busy();
      if (mode === 'host-abort') f.lifetime.abort();
      const draining = provider.settle('drain');
      if (mode === 'host-abort') f.released.resolve();
      else await provider.settle('force');
      await draining;
      return { busyBefore, busyAfter: provider.busy(), aborted: f.calls.abort, disposed: f.calls.dispose,
        attempts: f.calls.workers.length, store: await f.inspect(store), closed: await capture(() => provider.activate()) };
    });
  }
  await run('attachment-ownership', async f => {
    const provider = await f.make({ projects: [f.cwd], discover: false });
    await provider.activate();
    await f.status();
    const otherRoot = join(f.base, 'other');
    const store = await f.seed(otherRoot, 5);
    f.scripted(async () => { f.entered.resolve(); await f.released.promise; });
    const otherRef = f.retain();
    const other = otherRef.coordinator.attach({ environment: f.environment, models: f.models, scheduling: true });
    try {
      await other.status(otherRoot);
      await f.entered.promise;
      const before = { other: other.busy(), shared: f.shared.coordinator.hasActiveWork(), scheduler: provider.busy() };
      await f.shared.release();
      await provider.settle('drain');
      const after = { other: other.busy(), scheduler: provider.busy(), projects: (await f.allStatus()).length, coordinatorDisposed: f.coordinatorDisposed() };
      f.released.resolve();
      await f.success(store);
      await other.detach();
      await otherRef.release();
      return { before, after, coordinatorDisposed: f.coordinatorDisposed(), store: await f.inspect(store) };
    } finally { f.released.resolve(); await other.detach(); await otherRef.release(); }
  });
  const text = `${JSON.stringify({ model, entries, summary, cases: results }, null, 2)}\n`;
  if (process.argv.includes('--write')) await writeFile(fixture, text);
  else {
    const expected = await readFile(fixture, 'utf8');
    if (expected !== text) {
      let offset = 0;
      while (expected[offset] === text[offset]) offset++;
      const line = expected.slice(0, offset).split('\n').length;
      throw new Error(`Memory scheduler fixture differs at line ${line}: expected ${JSON.stringify(expected.slice(offset, offset + 160))}, got ${JSON.stringify(text.slice(offset, offset + 160))}`);
    }
  }
} finally { await rm(temporary, { recursive: true, force: true }); }

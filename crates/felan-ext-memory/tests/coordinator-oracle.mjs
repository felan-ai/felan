import { access, mkdir, mkdtemp, readFile, realpath, rm, symlink, utimes, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

const pkg = new URL('../../../original/packages/ext-memory/dist/', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
try { await Promise.all([access(new URL('index.js', pkg)), access(core)]); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory or agent-core build is absent');
  process.exit(77);
}

const scratch = await mkdtemp('/tmp/felan-memory-coordinator-');
try {
  const root = await realpath(scratch);
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(root, name);
    await mkdir(process.env[key]);
  }
  const { HostAgentRuntime } = await import(core);
  const { createSessionCheckpoint } = await import(new URL('index.js', pkg));
  const { LocalMemoryCoordinator } = await import(new URL('local/coordinator.js', pkg));
  const { acquireSharedLocalMemoryCoordinator } = await import(new URL('local/shared.js', pkg));
  const { acquireLocalMemoryLease } = await import(new URL('local/lease.js', pkg));
  const timestamp = '2026-01-02T03:04:05.000Z';
  const millis = Date.parse(timestamp);
  const event = () => Promise.withResolvers();
  const until = async check => {
    const deadline = performance.now() + 10_000;
    for (;;) {
      const observed = await check();
      if (observed) return observed;
      if (performance.now() > deadline) throw new Error('Coordinator milestone not reached');
      await delay(10);
    }
  };
  const data = (id, version = 1) => Array.from({ length: version }, (_, i) => ({
    type: 'message', id: `entry-${i + 1}`, parentId: i ? `entry-${i}` : null, timestamp,
    message: { role: 'user', content: `Evidence ${id} ${i + 1}.`, timestamp: millis },
  }));
  const cursor = (id, version = 1) => createSessionCheckpoint({ getSessionId: () => id,
    getSessionFile: () => id, getLeafId: () => `entry-${version}`, getBranch: () => data(id, version) });
  const summary = '# Memory summary\n\nProcessed evidence.\n';
  const model = id => ({ provider: 'openai', id, name: id, api: 'openai-completions', baseUrl: 'http://127.0.0.1:1/v1',
    reasoning: false, input: ['text'], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 128000, maxTokens: 4096 });
  const out = {};
  const ids = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j'];
  const checkpoints = Object.fromEntries([...ids, 'root', 'bad', 'child', 'fresh'].map(id => [id, data(id).map((_, i) => cursor(id, i + 1))]));
  checkpoints.a = Array.from({ length: 10 }, (_, i) => cursor('a', i + 1));
  out.checkpoints = checkpoints;
  const runtime = dir => new HostAgentRuntime(dir, { pathAccess: 'host', sessionStorageRoot: dir, agentStorageRoot: dir });
  const seed = async (f, attachment, records) => {
    for (const [id, version = 1] of records) await f.record(attachment, id, version);
  };
  const summarize = status => [status.state, status.enabled, status.pendingCheckpoints, status.consecutiveFailures ?? null, !!status.lastProcessedAt];
  const cases = {};
  out.cases = cases;
  async function scenario(name, run, opts = {}) {
    const watchdog = setTimeout(() => { throw new Error(`Coordinator scenario timed out: ${name}`); }, 12_000);
    const dir = join(root, name);
    const cwd = join(dir, 'workspace');
    const agentDir = join(dir, 'agent');
    await mkdir(cwd, { recursive: true });
    const versions = new Map();
    const errors = new Map();
    const calls = [];
    const workers = [];
    const attachments = [];
    const aRuntime = runtime(dir);
    let nextWorker = event();
    let lists = 0;
    let list;
    let history;
    const create = () => new LocalMemoryCoordinator({ agentDir, recover: false, ...opts,
      async dreamRunner(input) {
        const gate = event();
        const abort = () => gate.resolve('cancel');
        input.signal.addEventListener('abort', abort, { once: true });
        if (input.signal.aborted) abort();
        const source = input.manifest.sessions.map(s => s.checkpoint.sessionId);
        const worker = { source, model: input.selectedModel?.id ?? null, scope: input.scopedModels?.map(m => m.id) ?? null,
          outcome: null, stop: gate.resolve };
        workers.push(worker);
        nextWorker.resolve(worker);
        nextWorker = event();
        try {
          worker.outcome = await gate.promise;
          if (worker.outcome === 'failure') throw new Error('Worker inference failed');
          if (worker.outcome === 'cancel') throw new Error('Worker cancelled');
          if (worker.outcome === 'interrupted') throw new DOMException('Worker interrupted', 'AbortError');
          return { ...input.baseSnapshot, files: input.baseSnapshot.files.map(file => file.path === 'summary.md' ? { ...file, content: summary } : file) };
        } finally { input.signal.removeEventListener('abort', abort); }
      },
    });
    let coordinator = create();
    const f = {
      cwd, agentDir, get coordinator() { return coordinator; }, workers, calls, errors, versions,
      async restart() { await coordinator.dispose(); coordinator = create(); },
      get lists() { return lists; },
      set list(value) { list = value; }, set history(value) { history = value; },
      attach(tag, { scheduling = true, persistent = false, selected, scope } = {}) {
        const attachment = coordinator.attach({ persistent, scheduling, selectedModel: selected && model(selected),
          scopedModels: scope?.map(model), models: { getAvailable: async () => [model('gpt-5-mini')] }, environment: { runtime: aRuntime,
            sessions: {
              async list(_filter, { signal }) { lists++; return { items: list ? await list(lists, signal) : [] }; },
              async checkpoint(id) {
                if (errors.get(id) === 'offline') throw new Error('Sessions service unavailable');
                return { sessionId: id, revision: 'fixed', branch: `entry-${versions.get(id) ?? 1}` };
              },
              async history(id, { signal }) {
                calls.push([tag, id]);
                if (history) await history(id, signal);
                return { sessionId: id, revision: 'fixed', branch: `entry-${versions.get(id) ?? 1}`,
                  entries: data(id, versions.get(id) ?? 1) };
              },
            },
          },
        });
        attachments.push(attachment);
        return attachment;
      },
      async record(attachment, id, version = 1, changed = false, project = cwd) {
        versions.set(id, version);
        const checkpoint = checkpoints[id][version - 1];
        await attachment.recordCheckpoint(project, changed ? { ...checkpoint, transcriptDigest: 'f'.repeat(64) } : checkpoint);
      },
      async worker(index) {
        return workers[index] ?? await Promise.race([nextWorker.promise, delay(10_000, null, { ref: false }).then(() => { throw new Error(`Worker ${index} did not enter in ${name}`); })]);
      },
      async state(attachment) { return summarize(await attachment.status(cwd)); },
      async disk(attachment, project = cwd) {
        const canonical = await attachment.canonicalDirectory(project);
        const read = async file => JSON.parse(await readFile(join(canonical, '..', file), 'utf8'));
        const [state, control] = await Promise.all([read('state.json'), read('control.json')]);
        return [Object.keys(state.pending).sort(), Object.keys(state.processed).sort(),
          Object.keys(state.dropped ?? {}).sort(), control.consecutiveFailures, control.lastOutcome?.status ?? null];
      },
      workerInfo() { return workers.map(({ stop, ...info }) => info); },
      runtime: aRuntime,
    };
    try { cases[name] = await run(f); } catch (error) { console.error(name, workers.map(({stop, ...worker}) => worker)); throw error; }
    finally {
      for (const worker of workers) worker.stop('cancel');
      await coordinator.dispose();
      await Promise.all(attachments.map(a => a.detach()));
      clearTimeout(watchdog);
    }
  }

  await scenario('handoff', async f => {
    const a = f.attach('a', { selected: 'gpt-5-mini', scope: ['gpt-5-mini'] });
    const b = f.attach('b', { selected: 'gpt-5-nano', scope: ['gpt-5-nano'] });
    const reader = f.attach('reader', { scheduling: false });
    await b.status(f.cwd);
    let survivorChanges = 0;
    let detachedChanges = 0;
    b.subscribeStatusChanges(() => survivorChanges++);
    a.subscribeStatusChanges(() => detachedChanges++);
    await f.record(a, 'a');
    const pending = await f.state(b);
    const changed = survivorChanges > 0;
    const running = a.runNow(f.cwd);
    await f.worker(0);
    const active = [a.busy(), b.busy(), reader.busy(), ...await f.state(b)];
    await a.settle('force');
    await running;
    const afterForce = await f.disk(b);
    await a.detach();
    const detachedAt = detachedChanges;
    const before = survivorChanges;
    const next = b.runNow(f.cwd);
    (await f.worker(1)).stop('success');
    await next;
    return { pending, changed, active, afterForce, done: await f.disk(b), readOnly: await f.state(reader),
      calls: [...new Set(f.calls.map(([tag]) => tag))], workers: f.workerInfo(),
      survivorNotified: survivorChanges > before, detachedNotified: detachedChanges !== detachedAt };
  });

  for (const owner of ['coordinator', 'attachment']) await scenario(`drain-${owner}`, async f => {
    const a = f.attach('session');
    const b = f.attach('persistent', { persistent: true });
    await a.status(f.cwd);
    await b.status(f.cwd);
    await f.record(a, 'a');
    const run = b.runNow(f.cwd);
    const worker = await f.worker(0);
    const busy = [a.busy(), b.busy()];
    const draining = owner === 'coordinator' ? f.coordinator.drain() : a.settle('drain');
    await f.record(a, 'b');
    worker.stop('success');
    await draining;
    await run;
    if (owner === 'coordinator') await a.runNow(f.cwd);
    else {
      await a.detach();
      const retry = b.runNow(f.cwd);
      (await f.worker(1)).stop('success');
      await retry;
    }
    return { busy, calls: [...new Set(f.calls.map(([tag]) => tag))], workers: f.workerInfo(), disk: await f.disk(b) };
  });

  await scenario('reset-active', async f => {
    const a = f.attach('session');
    const b = f.attach('resetter');
    await b.status(f.cwd);
    await f.record(a, 'a');
    const first = a.runNow(f.cwd);
    await f.worker(0);
    const retry = b.retryProject(f.cwd);
    (await f.worker(1)).stop('success');
    await Promise.all([first, retry]);
    return { calls: [...new Set(f.calls.map(([tag]) => tag))], workers: f.workerInfo(), disk: await f.disk(b) };
  });

  for (const scheduled of [false, true]) await scenario(scheduled ? 'updates-during-auto' : 'updates-during-explicit', async f => {
    const a = f.attach('session');
    const b = f.attach('persistent', { persistent: true });
    await b.status(f.cwd);
    const early = [];
    for (let i = 1; i <= (scheduled ? 5 : 1); i++) {
      await f.record(a, 'a', i);
      if (i < 5) early.push(f.workers.length);
    }
    const explicit = scheduled ? undefined : a.runNow(f.cwd);
    const worker = await f.worker(0);
    for (let i = 1; i <= 5; i++) await f.record(b, 'b');
    await seed(f, b, [['c'], ['d'], ['e'], ['f']]);
    await a.detach();
    await explicit;
    const next = await f.worker(1);
    next.stop('success');
    await until(async () => !b.busy());
    return { early, workers: f.workerInfo(), disk: await f.disk(b) };
  });

  await scenario('publication-interval', async f => {
    const a = f.attach('session');
    for (let i = 1; i <= 5; i++) await f.record(a, 'a', i);
    (await f.worker(0)).stop('success');
    await until(async () => (await f.disk(a))[0].length === 0);
    for (let i = 6; i <= 10; i++) await f.record(a, 'a', i);
    const waiting = await f.state(a);
    const run = a.runNow(f.cwd);
    (await f.worker(1)).stop('success');
    await run;
    return { waiting, workers: f.workerInfo(), disk: await f.disk(a) };
  });

  await scenario('backoff', async f => {
    const a = f.attach('session');
    await f.record(a, 'a');
    const first = a.runNow(f.cwd);
    (await f.worker(0)).stop('failure');
    await first;
    const failure = await f.disk(a);
    const backoff = await f.state(a);
    const second = a.runNow(f.cwd);
    (await f.worker(1)).stop('failure');
    await second;
    const bypass = await f.disk(a);
    const retry = a.retryProject(f.cwd);
    (await f.worker(2)).stop('success');
    await retry;
    return { failure, backoff, bypass, done: await f.disk(a) };
  });

  await scenario('bad-cursors', async f => {
    const a = f.attach('session');
    f.versions.set('bad', 1);
    await f.record(a, 'bad', 1, true);
    const allInvalid = summarize(await a.runNow(f.cwd));
    const dropped = await f.disk(a);
    await f.record(a, 'bad', 1, true);
    const duplicate = await f.disk(a);
    await f.record(a, 'bad');
    await f.record(a, 'a');
    await f.record(a, 'b', 1, true);
    const processing = a.runNow(f.cwd);
    (await f.worker(0)).stop('success');
    await processing;
    return { allInvalid, dropped, duplicate, workers: f.workerInfo(), disk: await f.disk(a) };
  });

  await scenario('offline-batch-bound', async f => {
    const a = f.attach('session');
    f.errors.set('a', 'offline');
    f.errors.set('b', 'offline');
    await seed(f, a, ids.slice(0, 4).map(id => [id]));
    const first = a.runNow(f.cwd);
    (await f.worker(0)).stop('success');
    await first;
    const offline = await f.disk(a);
    f.errors.clear();
    await a.settle('drain');
    await seed(f, a, ids.slice(4).map(id => [id]));
    const b = f.attach('persistent', { persistent: true });
    const run = b.runNow(f.cwd);
    (await f.worker(1)).stop('success');
    await run;
    return { offline, workers: f.workerInfo(), disk: await f.disk(b) };
  }, { batchSize: 99 });

  await scenario('offline-then-restart', async f => {
    const a = f.attach('session');
    let offline = true;
    f.list = async () => { if (offline) throw new Error('Sessions unavailable'); return []; };
    await f.record(a, 'bad', 1, true);
    const blocked = summarize(await a.runNow(f.cwd));
    const unavailable = await f.disk(a);
    offline = false;
    await a.runNow(f.cwd);
    const dropped = await f.disk(a);
    await f.restart();
    const b = f.attach('session');
    await f.record(b, 'bad', 1, true);
    return { blocked, unavailable, dropped, restarted: await f.disk(b), workers: f.workerInfo() };
  });

  await scenario('retained-unsafe', async f => {
    const a = f.attach('session');
    await f.record(a, 'a');
    const path = await a.canonicalDirectory(f.cwd);
    const outside = join(f.cwd, 'outside');
    await mkdir(outside);
    await writeFile(join(outside, 'sentinel'), 'preserve');
    await mkdir(join(path, '..', 'runs'), { recursive: true });
    await symlink(outside, join(path, '..', 'runs', 'unsafe-run'));
    const status = summarize(await a.runNow(f.cwd));
    return { status, disk: await f.disk(a), workers: f.workerInfo(), sentinel: await readFile(join(outside, 'sentinel'), 'utf8') };
  });

  await scenario('bounded-after-unreadable', async f => {
    const reader = f.attach('reader', { scheduling: false });
    f.errors.set('a', 'offline');
    await seed(f, reader, ids.map(id => [id]));
    await f.restart();
    const persistent = f.attach('persistent', { persistent: true });
    await persistent.status(f.cwd);
    (await f.worker(0)).stop('success');
    await until(async () => !persistent.busy());
    return { disk: await f.disk(persistent), workers: f.workerInfo() };
  }, { batchSize: 99 });

  await scenario('drain-restart', async f => {
    const a = f.attach('persistent', { persistent: true });
    for (let i = 1; i <= 5; i++) await f.record(a, 'a', i);
    const active = await f.worker(0);
    const drain = f.coordinator.drain();
    active.stop('interrupted');
    await drain;
    const cancelled = await f.disk(a);
    await f.restart();
    const b = f.attach('persistent-restarted', { persistent: true });
    await b.status(f.cwd);
    (await f.worker(1)).stop('success');
    await until(async () => !b.busy());
    return { cancelled, workers: f.workerInfo(), disk: await f.disk(b) };
  });

  await scenario('worker-interrupted', async f => {
    const a = f.attach('persistent', { persistent: true });
    for (let i = 1; i <= 5; i++) await f.record(a, 'a', i);
    (await f.worker(0)).stop('interrupted');
    const next = await f.worker(1);
    const rearmed = await f.disk(a);
    next.stop('success');
    await until(async () => !a.busy());
    return { rearmed, workers: f.workerInfo(), disk: await f.disk(a) };
  });

  await scenario('lease-compromised', async f => {
    const a = f.attach('session');
    await f.record(a, 'a');
    const path = await a.canonicalDirectory(f.cwd);
    const running = a.runNow(f.cwd);
    await f.worker(0);
    const future = new Date(Date.now() + 5000);
    await utimes(join(path, '..', 'writer.lock'), future, future);
    const status = await running;
    return { status: summarize(status), message: status.message, workers: f.workerInfo(), disk: await f.disk(a) };
  }, { leaseOptions: { staleMs: 2000, updateMs: 1000 } });

  await scenario('automatic-backoff', async f => {
    const a = f.attach('persistent', { persistent: true });
    const other = join(f.cwd, 'other');
    await mkdir(other);
    await f.record(a, 'b', 1, false, other);
    for (let i = 1; i <= 5; i++) await f.record(a, 'a', i);
    (await f.worker(0)).stop('failure');
    const retry = await f.worker(1);
    const separate = await f.disk(a, other);
    retry.stop('failure');
    (await f.worker(2)).stop('failure');
    await until(async () => !a.busy());
    const disabled = await f.state(a);
    await f.restart();
    const b = f.attach('persistent-after-restart', { persistent: true });
    const persisted = await f.state(b);
    const reset = b.retryProject(f.cwd);
    (await f.worker(3)).stop('success');
    await reset;
    return { separate, disabled, persisted, workers: f.workerInfo(), disk: await f.disk(b) };
  }, { retryDelaysMs: [100, 100] });

  for (const before of [true, false]) await scenario(before ? 'join-before' : 'join-after', async f => {
    const reader = f.attach('reader', { scheduling: false });
    const separate = join(f.cwd, 'separate');
    await mkdir(separate);
    const opts = { persistent: true };
    let persistent;
    const joinProject = async () => {
      persistent = f.attach('persistent', opts);
      await persistent.status(f.cwd);
      await persistent.status(separate);
    };
    if (before) await joinProject();
    else await reader.status(f.cwd);
    await f.record(reader, 'b', 1, false, separate);
    for (let i = 1; i <= 5; i++) await f.record(reader, 'a', i);
    if (!before) await joinProject();
    await reader.detach();
    (await f.worker(0)).stop('success');
    await until(async () => !persistent.busy());
    return { separate: await f.disk(persistent, separate), workers: f.workerInfo(), disk: await f.disk(persistent) };
  });

  await scenario('writer-resume', async f => {
    const a = f.attach('session');
    await a.status(f.cwd);
    const path = await a.canonicalDirectory(f.cwd);
    const lease = await acquireLocalMemoryLease({ runtime: f.runtime }, join(path, '..'));
    try {
      for (let i = 1; i <= 5; i++) await f.record(a, 'a', i);
      const contention = await until(async () => {
        const status = await a.status(f.cwd);
        return status.state === 'blocked' && status.message?.includes('owns the memory writer') ? status : undefined;
      });
      cases.writerContention = summarize(contention);
    } finally { await lease.release(); }
    (await f.worker(0)).stop('success');
    const disk = await until(async () => {
      const observed = await f.disk(a);
      const [pending, , , , outcome] = observed;
      return pending.length === 0 && outcome === 'success' ? observed : undefined;
    });
    return { workers: f.workerInfo(), disk };
  }, { writerRetryMs: 100 });

  const items = ['bad', 'child', 'fresh', 'root'].map(id => ({ id,
    parent: id === 'child' ? 'root' : undefined, updatedAt: id === 'fresh' ? Date.now() : Date.now() - 60_000 }));
  for (const mode of ['once', 'offline', 'halt', 'reenable', 'dispose', 'drain', 'disabled']) {
    await scenario(`recovery-${mode}`, async f => {
      const a = f.attach('session');
      const entered = event();
      let aborted = false;
      f.list = async count => {
        if (mode === 'offline' || (mode === 'once' && count === 1)) throw new Error('Listing unavailable');
        return mode === 'once' ? items : items.filter(item => item.id === 'root');
      };
      f.history = async (id, signal) => {
        if (id === 'bad') throw new Error('History unavailable');
        if (['halt', 'reenable', 'dispose', 'drain'].includes(mode) && f.lists === 1) {
          const interruption = event();
          signal.addEventListener('abort', () => { aborted = true; interruption.reject(signal.reason); }, { once: true });
          entered.resolve();
          await interruption.promise;
        }
      };
      await a.canonicalDirectory(f.cwd);
      let before;
      if (mode === 'disabled') {
        before = f.lists;
        f.coordinator.setEnabled(true);
      }
      if (['halt', 'reenable', 'dispose', 'drain'].includes(mode)) {
        await entered.promise;
        if (mode === 'dispose') {
          const path = await a.canonicalDirectory(f.cwd);
          await f.coordinator.dispose();
          return { lists: f.lists, calls: f.calls, aborted, pending: Object.keys(JSON.parse(await readFile(join(path, '..', 'state.json'), 'utf8')).pending) };
        } else if (mode === 'drain') await f.coordinator.drain();
        else f.coordinator.setEnabled(false);
        await until(() => aborted);
        if (mode === 'reenable') f.coordinator.setEnabled(true);
      }
      if (['once', 'reenable', 'disabled'].includes(mode)) await until(async () => (await f.disk(a))[0].length === 1);
      if (mode === 'offline') await until(() => f.lists === 2);
      return { lists: f.lists, calls: f.calls, aborted, before, disk: await f.disk(a) };
    }, { recover: true, enabled: mode !== 'disabled', recoveryRetryMs: 20 });
  }

  const agentDir = join(root, 'registry');
  const first = acquireSharedLocalMemoryCoordinator({ agentDir });
  const second = acquireSharedLocalMemoryCoordinator({ agentDir: `${agentDir}/unused/..`, sessionDir: `${agentDir}/sessions/.` });
  const separate = acquireSharedLocalMemoryCoordinator({ agentDir: `${root}/another-registry` });
  const options = { environment: {}, models: {}, scheduling: false };
  const releasing = first.release();
  out.registry = { equal: first.coordinator === second.coordinator, separate: first.coordinator !== separate.coordinator,
    idempotent: first.release() === releasing };
  await releasing;
  await second.coordinator.attach(options).detach();
  await second.release();
  try { second.coordinator.attach(options); } catch (error) { out.registry.closed = error.message; }
  const last = acquireSharedLocalMemoryCoordinator({ agentDir });
  out.registry.replacement = last.coordinator !== first.coordinator;
  await Promise.all([separate.release(), last.release()]);
  try { new LocalMemoryCoordinator({ agentDir, batchSize: 0 }); } catch (error) { out.batchError = error.message; }

  const fixture = new URL('./coordinator.json', import.meta.url);
  const recorded = `${JSON.stringify(out, null, 2)}\n`;
  if (process.argv.includes('--write')) await writeFile(fixture, recorded);
  else {
    const expected = await readFile(fixture, 'utf8');
    if (expected !== recorded) {
      let offset = 0;
      while (expected[offset] === recorded[offset]) offset++;
      const line = expected.slice(0, offset).split('\n').length;
      throw new Error(`Coordinator recording differs at line ${line}: expected ${JSON.stringify(expected.slice(offset, offset + 160))}, got ${JSON.stringify(recorded.slice(offset, offset + 160))}`);
    }
  }
} finally { await rm(scratch, { recursive: true, force: true }); }

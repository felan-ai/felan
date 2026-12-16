import { access, mkdir, mkdtemp, readFile, realpath, rename, rm, rmdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const pkg = new URL('../../../original/packages/ext-memory/dist/', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const fixture = new URL('./control.json', import.meta.url);
try { await Promise.all([access(new URL('extension.js', pkg)), access(core)]); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory or agent-core dist is absent');
  process.exit(77);
}

function deferred() {
  let resolve;
  const promise = new Promise(settle => { resolve = settle; });
  return { promise, resolve };
}

function probe() {
  const hooks = new Map(), commands = new Map(), events = [];
  const changed = new Set();
  const record = event => {
    events.push(event);
    for (const listener of changed) listener(event, events.length - 1);
  };
  return {
    events,
    api: {
      on(name, fn) { hooks.set(name, [...(hooks.get(name) ?? []), fn]); },
      registerCommand(name, command) { commands.set(name, command.handler); },
      registerCapability() {}, sendMessage() {},
      ui: {
        async status(item) { record(['status', item.fallback]); },
        async removeStatus(id) { record(['remove', id]); },
        async notify({ text, level }) { record(['notify', level, text]); },
      },
    },
    async emit(name, ctx) { for (const hook of hooks.get(name) ?? []) await hook({}, ctx); },
    command(args, ctx) { return commands.get('memory')(args, ctx); },
    until(predicate) {
      const already = events.find(predicate);
      if (already) return Promise.resolve(already);
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(`Missing UI event after ${JSON.stringify(events)}`)), 30_000);
        const listen = (event, index) => {
          if (!predicate(event, index)) return;
          clearTimeout(timer);
          changed.delete(listen);
          resolve(event);
        };
        changed.add(listen);
      });
    },
  };
}

const temporary = await mkdtemp('/tmp/felan-memory-control-');
try {
  const root = await realpath(temporary);
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(root, name);
    await mkdir(process.env[key]);
  }
  const { HostAgentRuntime, HOST_WORKERS_SERVICE, MODELS_SERVICE, RUNTIME_LIFETIME_SERVICE, SESSIONS_SERVICE } = await import(core);
  const { default: extension, createSessionCheckpoint } = await import(new URL('extension.js', pkg));
  const { createMemoryControlExtension } = await import(new URL('local/control.js', pkg));
  const { LocalMemoryCoordinator } = await import(new URL('local/coordinator.js', pkg));
  const { acquireSharedLocalMemoryCoordinator } = await import(new URL('local/shared.js', pkg));
  const idle = pendingCheckpoints => ({ enabled: true, state: 'idle', pendingCheckpoints });
  const ctx = (cwd, id = 'a') => ({ cwd, sessionManager: {
    getSessionId: () => id,
    buildContextEntries: () => [],
  } });
  const start = (p, context) => p.emit('session_start', context);
  const shutdown = (p, context) => p.emit('session_shutdown', context);
  const tick = () => new Promise(resolve => setImmediate(resolve));
  const cases = {};

  for (const name of ['footer', 'ordered-refresh', 'stale-shutdown', 'pending-view-shutdown']) {
    const p = probe(), listeners = [];
    let status = idle(1);
    const view = deferred(), opened = deferred();
    const coordinator = {
      async status() { return status; },
      subscribeStatusChanges(listener) { listeners.push(listener); return () => {}; },
    };
    createMemoryControlExtension({ agentDir: root, coordinator, presentation: {
      showHistory() { opened.resolve(); return view.promise; },
    } })(p.api);
    const first = ctx(root);
    const second = ctx(root, 'b');
    await start(p, first);
    if (name === 'footer') {
      for (const count of [2, 0]) {
        status = idle(count);
        listeners[0]();
        await tick();
      }
      await shutdown(p, first);
      status = idle(7);
      listeners[0]();
      await tick();
    } else if (name === 'ordered-refresh') {
      const older = deferred(), newer = deferred();
      status = older.promise;
      listeners[0]();
      status = newer.promise;
      listeners[0]();
      newer.resolve(idle(2));
      await tick();
      older.resolve(idle(1));
      await tick();
      await shutdown(p, first);
    } else if (name === 'stale-shutdown') {
      await start(p, second);
      await shutdown(p, first);
      status = idle(2);
      listeners[0]();
      listeners[1]();
      await tick();
      await shutdown(p, second);
    } else {
      const runningView = p.command('', first);
      await opened.promise;
      const oldShutdown = shutdown(p, first);
      const clearedWhileViewOpen = p.events.at(-1);
      status = idle(2);
      const replacement = start(p, second);
      view.resolve();
      await Promise.all([oldShutdown, runningView, replacement]);
      if (clearedWhileViewOpen?.[0] !== 'remove') throw new Error('Shutdown did not clear the open view footer');
      await shutdown(p, second);
    }
    cases[name] = p.events;
  }

  function runtime(directory) {
    return new HostAgentRuntime(directory, { pathAccess: 'host', sessionStorageRoot: join(directory, 'session'), agentStorageRoot: join(directory, 'agent') });
  }
  const sessions = { current: { id: 'a', root: 'a' }, async list() { return { items: [] }; } };
  const entries = [{ type: 'message', id: 'entry', parentId: null, timestamp: '2026-01-02T03:04:05.000Z',
    message: { role: 'user', content: 'Keep fixture memory isolated.', timestamp: 1767323045000 } }];
  const checkpoint = id => createSessionCheckpoint({ getSessionId: () => id, getSessionFile: () => id, getLeafId: () => 'entry', getBranch: () => entries });
  const disabled = { version: 1, generation: 1, consecutiveFailures: 3, updatedAt: '2026-01-02T03:04:05.000Z',
    autoDisabled: { runId: 'run-3', at: '2026-01-02T03:04:05.000Z', reason: 'Three attempts failed' } };

  for (const name of ['command-failure', 'unreadable-disable', 'active-backoff', 'expired-backoff']) {
    const cwd = join(root, name), agentDir = join(cwd, 'agent');
    await mkdir(cwd);
    const p = probe(), context = ctx(cwd);
    const host = runtime(cwd);
    if (name === 'command-failure') await writeFile(agentDir, 'not a directory');
    const coordinator = new LocalMemoryCoordinator({ agentDir, recover: false });
    const attachment = coordinator.attach({ environment: { runtime: host, sessions }, models: {}, scheduling: true });
    createMemoryControlExtension({ agentDir, coordinator: attachment, presentation: {} })(p.api);
    try {
      if (name === 'command-failure') {
        for (const command of ['disable', 'enable', 'status', 'process', 'runs', 'retry', 'run extra']) await p.command(command, context);
        await p.command('run', context);
        await p.until(event => event[0] === 'notify' && event[1] === 'warning' && event[2].startsWith('Memory processing request failed'));
        cases[name] = { events: p.events };
        continue;
      }
      await attachment.status(cwd);
      const control = join(await attachment.canonicalDirectory(cwd), '..', 'control.json');
      const input = name === 'unreadable-disable' ? disabled : { version: 1, generation: 1, consecutiveFailures: 1, updatedAt: disabled.updatedAt,
        nextRetryAt: name === 'active-backoff' ? '9999-01-01T00:00:00.000Z' : '2000-01-01T00:00:00.000Z' };
      await writeFile(control, `${JSON.stringify(input)}\n`);
      if (name === 'unreadable-disable') {
        const held = `${control}.held`;
        await rename(control, held);
        await mkdir(control);
        await start(p, context);
        const unavailable = [...p.events];
        await rmdir(control);
        await rename(held, control);
        await attachment.recordCheckpoint(cwd, checkpoint('a'));
        await p.until(event => event[0] === 'notify' && event[1] === 'warning');
        const beforeSecond = p.events.length;
        await attachment.recordCheckpoint(cwd, checkpoint('b'));
        await p.until((event, index) => index >= beforeSecond && event[0] === 'status');
        await shutdown(p, context);
        cases[name] = { input, unavailable, events: p.events };
      } else {
        await start(p, context);
        const initial = [...p.events];
        await p.command('run', context);
        const report = await p.until(event => event[0] === 'notify' && event[2].startsWith('Local memory:'));
        const { consecutiveFailures, nextRetryAt } = await attachment.status(cwd);
        await shutdown(p, context);
        cases[name] = { input, initial, report, consecutiveFailures, nextRetryAt };
      }
    } finally { await attachment.detach(); await coordinator.dispose(); }
  }

  function bind(p, cwd, host, getAvailable, openWorker, lifetime) {
    const values = new Map([[MODELS_SERVICE.key, { getAvailable }], [SESSIONS_SERVICE.key, sessions],
      [HOST_WORKERS_SERVICE.key, openWorker], [RUNTIME_LIFETIME_SERVICE.key, lifetime]]);
    return { ...p.api, runtime: host, agentDir: join(cwd, 'agent'), services: { get: contract => values.get(contract.key) } };
  }
  cases.capabilities = {};
  for (const missing of ['worker', 'lifetime', 'both', 'files']) {
    const cwd = join(root, missing);
    await mkdir(cwd);
    const p = probe(), host = runtime(cwd), context = ctx(cwd);
    let models = 0, workers = 0;
    const getAvailable = async () => { models++; return []; };
    const openWorker = async () => { workers++; throw new Error('Unexpected worker'); };
    if (missing === 'files') Object.defineProperty(host, 'files', { value: undefined });
    extension(bind(p, cwd, host, getAvailable, missing === 'lifetime' ? openWorker : undefined,
      missing === 'worker' ? { register: () => () => {} } : undefined));
    await start(p, context);
    await p.command('run', context);
    const report = await p.until(event => event[0] === 'notify' && !event[2].startsWith('Memory processing requested.'));
    cases.capabilities[missing] = { footer: p.events.filter(event => event[0] === 'status').at(-1), report, models, workers };
    await shutdown(p, context);
  }

  {
    const cwd = join(root, 'rollback'), agentDir = join(cwd, 'agent');
    await mkdir(cwd);
    const shared = acquireSharedLocalMemoryCoordinator({ agentDir, recover: false });
    const attach = shared.coordinator.attach.bind(shared.coordinator);
    const dispose = shared.coordinator.dispose.bind(shared.coordinator);
    let detaches = 0, disposals = 0, failedDetach;
    shared.coordinator.attach = options => {
      const attachment = attach(options);
      const detach = attachment.detach.bind(attachment);
      attachment.detach = () => { detaches++; return failedDetach = detach(); };
      return attachment;
    };
    shared.coordinator.dispose = async () => { disposals++; await dispose(); };
    let error;
    try {
      extension(bind(probe(), cwd, runtime(cwd), () => [], () => {}, { register() { throw new Error('Session open was aborted'); } }));
    } catch (failure) { error = failure.message; }
    await failedDetach;
    await shared.release();
    await tick();
    const fresh = acquireSharedLocalMemoryCoordinator({ agentDir, recover: false });
    cases.rollback = { error, detaches, disposals, reusable: fresh.coordinator !== shared.coordinator };
    await fresh.release();
  }

  const output = `${JSON.stringify({ entries, cases }, null, 2)}\n`;
  if (process.argv.includes('--write')) await writeFile(fixture, output);
  else if (output !== await readFile(fixture, 'utf8')) throw new Error('Memory control fixture is stale');
} finally {
  await rm(temporary, { recursive: true, force: true });
}

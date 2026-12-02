import { access, mkdir, mkdtemp, readFile, readdir, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const pkg = new URL('../../../../packages/ext-memory/dist/', import.meta.url);
const core = new URL('../../../../packages/agent-core/dist/index.js', import.meta.url);
const pi = new URL('../../../../packages/agent-core/node_modules/@earendil-works/pi-ai/dist/api/openai-completions.js', import.meta.url);
const fixture = new URL('./processing.json', import.meta.url);
try { await Promise.all([access(new URL('index.js', pkg)), access(core), access(pi)]); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory, agent-core or Pi build is absent');
  process.exit(77);
}

const temporary = await mkdtemp('/tmp/felan-memory-processing-');
try {
  const root = await realpath(temporary);
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(root, name);
    await mkdir(process.env[key]);
  }
  const { HostAgentRuntime } = await import(core);
  const { streamSimple } = await import(pi);
  const { createMemoryControlExtension } = await import(new URL('local/control.js', pkg));
  const { createDefaultLocalMemoryDreamRunner, materializeMemoryInput } = await import(new URL('local/dreamer.js', pkg));
  const { LocalMemoryRun, memoryRunUsage } = await import(new URL('local/run.js', pkg));
  const { pruneMemoryRuns } = await import(new URL('local/run-retention.js', pkg));
  const { createEmptyMemoryArtifact, createMemorySnapshot, createSessionCheckpoint } = await import(new URL('index.js', pkg));
  const now = '2026-01-02T03:04:05.000Z';
  const millis = Date.parse(now);
  const ActualDate = globalThis.Date;
  globalThis.Date = class extends ActualDate {
    constructor(...args) { super(...(args.length ? args : [millis])); }
    static now() { return millis; }
  };
  const runtime = new HostAgentRuntime(root, { pathAccess: 'host', sessionStorageRoot: root, agentStorageRoot: process.env.FELAN_AGENT_DIR });
  const capture = async operation => {
    try { return { value: await operation() }; }
    catch (error) { return { error: error.message }; }
  };
  const writeJson = (file, value) => writeFile(file, `${JSON.stringify(value)}\n`);
  async function tree(path) {
    const result = {};
    for (const entry of (await readdir(path, { withFileTypes: true })).sort((a, b) => a.name.localeCompare(b.name))) {
      result[entry.name] = entry.isDirectory() ? await tree(join(path, entry.name))
        : entry.isSymbolicLink() ? '<symlink>' : await readFile(join(path, entry.name), 'utf8');
    }
    return result;
  }
  const removeIds = (text, runId) => {
    const ids = new Map();
    for (const line of text.trimEnd().split('\n')) {
      const entry = JSON.parse(line);
      if (entry.type !== 'session') ids.set(entry.id, `entry-${ids.size + 1}`);
    }
    return text.replaceAll(root, '<root>').replaceAll(runId, '<run>').replace(/("(?:id|parentId)":")([^"]+)(")/gu,
      (match, lhs, id, rhs) => ids.has(id) ? `${lhs}${ids.get(id)}${rhs}` : match);
  };
  const location = name => ({ projectDirectory: join(root, name, 'project'), sessionDirectory: join(root, name, 'sessions'), projectKey: 'a'.repeat(64) });
  const base = createMemorySnapshot(createEmptyMemoryArtifact('.memory'), '.memory');
  const entries = [{ type: 'message', id: 'entry', parentId: null, timestamp: now,
    message: { role: 'user', content: 'Keep the memory path relative.', timestamp: millis } }];
  const checkpoint = id => createSessionCheckpoint({ getSessionId: () => id, getSessionFile: () => id, getLeafId: () => 'entry', getBranch: () => entries });
  const checkpoints = ['a', 'b', 'c'].map(checkpoint);
  const historyCalls = [];
  const sessions = {
    current: { id: 'a', root: 'a' },
    async checkpoint(id) { historyCalls.push(['checkpoint', id]); return { sessionId: id, revision: 'fixed', branch: 'entry' }; },
    async history(id, { at, limit }) { historyCalls.push(['history', id, at, limit]); return { sessionId: id, revision: 'fixed', branch: 'entry', entries }; },
  };
  const materialize = [];
  const changed = { ...checkpoints[0], transcriptDigest: 'f'.repeat(64) };
  for (const config of [
    { name: 'all', checkpoints }, { name: 'failed-then-good', checkpoints: [changed, ...checkpoints.slice(1)], maxSessions: 1 },
    { name: 'soft-byte-budget', checkpoints, maxInputBytes: 1 }, { name: 'hard-transcript-budget', checkpoints, maxTranscriptBytes: 1 },
    { name: 'invalid-budget', checkpoints, maxInputBytes: 0 }, { name: 'cancelled', checkpoints, cancelled: true },
    { name: 'unchanged', checkpoints, previousCheckpoints: { a: checkpoints[0] } },
  ]) {
    const directory = join(root, config.name);
    await mkdir(directory);
    const signal = new AbortController();
    if (config.cancelled) signal.abort();
    const { name, cancelled, ...input } = config;
    historyCalls.length = 0;
    const result = await capture(() => materializeMemoryInput({ runtime, sessions }, { maxInputBytes: 10485760, ...input,
      stagingDirectory: directory, baseSnapshot: base, signal: signal.signal }));
    materialize.push({ config, result, calls: [...historyCalls], files: await tree(directory) });
  }

  const runs = [];
  for (const operation of ['finish', 'abandoned', 'success-reconcile', 'failed-reconcile', 'cancelled-reconcile']) {
    const paths = location(operation);
    const run = await LocalMemoryRun.create({ runtime }, { ...paths, projectRoot: join(root, operation), checkpoints: [checkpoints[0]], baseFingerprint: base.fingerprint });
    await run.record({ phase: 'validate' });
    if (operation === 'finish') await run.finish('failed', new Error('Broken link: pages/a.md; apiKey=sample-value Bearer sample-access-token'));
    else if (operation === 'abandoned') await LocalMemoryRun.reconcileAbandoned({ runtime }, paths, [], millis);
    else {
      const status = operation === 'success-reconcile' ? 'success' : operation === 'failed-reconcile' ? 'failure' : 'cancelled';
      await LocalMemoryRun.reconcile({ runtime }, paths, { runId: run.metadata.sessionId, status, at: now });
      await LocalMemoryRun.reconcile({ runtime }, paths, { runId: run.metadata.sessionId, status, at: now });
    }
    const manifest = (await readFile(join(run.directory, 'manifest.json'), 'utf8')).replaceAll(root, '<root>').replaceAll(run.metadata.sessionId, '<run>');
    const journal = removeIds(await readFile(run.sessionManager.getSessionFile(), 'utf8'), run.metadata.sessionId);
    runs.push({ operation, manifest, journal, files: await readdir(run.directory) });
  }
  const term = ['completed', 'failed', 'blocked', 'cancelled', 'interrupted', 'started', 'worker_completed', 'completed', 'completed'];
  const idAt = i => `00000000-0000-4000-8000-${String(i).padStart(12, '0')}`;
  const retention = [];
  for (const name of ['missing', 'trim', 'protect', 'unsafe-entry']) {
    const paths = location(name);
    const limits = { maxCompletedRuns: 2, protectedRunIds: name === 'protect' ? [idAt(0), idAt(1), idAt(2)] : [] };
    if (name !== 'missing') {
      await mkdir(paths.sessionDirectory, { recursive: true });
      for (const [i, status] of term.entries()) {
        const id = idAt(i);
        const run = join(paths.projectDirectory, 'runs', id);
        await mkdir(join(run, 'workspace'), { recursive: true });
        await writeFile(join(run, 'workspace', 'saved.md'), 'staged');
        const data = { version: 1, kind: 'memory', sessionId: id, projectKey: i === 8 ? 'foreign' : paths.projectKey,
          sessionFile: `${id}.jsonl`, startedAt: now, finishedAt: new Date(millis + i).toISOString(), status };
        await writeJson(join(run, 'manifest.json'), data);
        const header = { type: 'session', id, timestamp: now, version: 3, cwd: '/fixture' };
        const marker = { type: 'custom', id: 'entry', parentId: null, timestamp: now, customType: 'felan-memory-run', data };
        await writeFile(join(paths.sessionDirectory, data.sessionFile), `${JSON.stringify(header)}\n${i === 7 ? '' : `${JSON.stringify(marker)}\n`}`);
      }
      if (name === 'unsafe-entry') await symlink(join(paths.sessionDirectory, `${idAt(0)}.jsonl`), join(paths.projectDirectory, 'runs', idAt(0), 'link'));
    }
    const result = await pruneMemoryRuns({ runtime }, { ...paths, ...limits });
    retention.push({ name, ...limits, result, runs: await readdir(join(paths.projectDirectory, 'runs')).catch(() => null), sessions: await readdir(paths.sessionDirectory).catch(() => null) });
  }

  const usageEntries = [
    { type: 'message', message: { role: 'assistant', usage: { input: 12, output: 3, cacheRead: 2, totalTokens: 15, cost: { total: 0.1 } } } },
    { type: 'compaction', usage: { input: 2, output: 1, totalTokens: 3, cost: { total: 0.1 } } },
    { type: 'message', message: { role: 'assistant', usage: { input: 5, cacheWrite: -5, output: 2, totalTokens: 7, cost: { total: 0.2 } } } },
    { type: 'message', message: { role: 'user', usage: { input: 999 } } },
  ];
  const control = [];
  for (const status of [
    { enabled: true, state: 'idle', pendingCheckpoints: 0 },
    { enabled: true, state: 'processing', pendingCheckpoints: 2 },
    { enabled: true, state: 'scheduled', pendingCheckpoints: 1, consecutiveFailures: 1, nextRetryAt: '2026-02-01T00:00:00.001Z' },
    { enabled: false, state: 'disabled', pendingCheckpoints: 4, consecutiveFailures: 3, lastRunId: 'test-run', autoDisabled: { runId: 'test-run', reason: 'apiKey=fake-token' } },
  ]) {
    const notifications = [];
    const statusUi = [];
    const hooks = {};
    let command;
    const ctx = { cwd: root, sessionManager: { getSessionId: () => 'a' } };
    createMemoryControlExtension({ agentDir: root, coordinator: { status: async () => status, subscribeStatusChanges: () => () => {} },
      presentation: { async showHistory(_ctx, _dir, text) { notifications.push(text); } } })({
      registerCommand(_name, definition) { command = definition.handler; }, on(name, handler) { hooks[name] = handler; },
      ui: { async status(next) { statusUi.push(next); }, async removeStatus(id) { statusUi.push({ remove: id }); }, async notify(next) { notifications.push(next); } },
    });
    await hooks.session_start({}, ctx);
    await command('', ctx);
    await command('disable', ctx);
    control.push({ status, statusUi, notifications });
  }

  const model = { provider: 'openai', id: 'gpt-5-mini', name: 'Mini', api: 'openai-completions', baseUrl: 'http://127.0.0.1:1/v1', reasoning: false,
    input: ['text'], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 128000, maxTokens: 4096 };
  const dreams = [];
  for (const name of ['default', 'empty-scope']) {
    const stagingDirectory = join(root, `dream-${name}`);
    await mkdir(join(stagingDirectory, '.memory/pages/project'), { recursive: true });
    await writeFile(join(stagingDirectory, '.memory/pages/project/stale.md'), 'obsolete');
    const result = {};
    const runner = createDefaultLocalMemoryDreamRunner({ runtime }, { createSession: async options => {
      let tools = [];
      result.settings = options.settingsManager.getSettings();
      result.allowed = options.allowedTools;
      result.model = { provider: options.model.provider, id: options.model.id };
      result.thinking = options.thinkingLevel;
      const remove = options.customTools[0];
      result.tool = await remove.execute('remove', { path: '.memory/pages/project/stale.md' });
      result.denied = await capture(() => options.runtime.readFile('outside.md'));
      return { session: {
        messages: [{ role: 'assistant', content: [{ type: 'text', text: 'Ready.' }], stopReason: 'stop' }], thinkingLevel: 'off',
        async bindExtensions({ mode }) { result.mode = mode; }, setActiveToolsByName(names) { tools = names; }, getActiveToolNames: () => tools,
        async dispose() { result.disposed = true; },
        async prompt(prompt) {
          await streamSimple(model, { messages: [{ role: 'system', content: options.appendSystemPrompt.join('\n'), timestamp: millis,
            toolsAdded: [{ name: remove.name, description: remove.description, parameters: remove.parameters }] }, { role: 'user', content: prompt, timestamp: millis }] }, {
            apiKey: 'fixture-no-network', onPayload(payload) { result.body = JSON.stringify(payload); throw new Error('recording stops before transport'); },
          }).result();
          if (!result.body) throw new Error('The Pi request hook did not run');
        },
      } };
    } });
    const outcome = await capture(() => runner({ stagingDirectory, memoryDirectory: join(stagingDirectory, '.memory'), inputDirectory: join(stagingDirectory, '.dreaming/input'),
      baseSnapshot: base, manifest: { version: 1, baseMemoryFingerprint: base.fingerprint, createdAt: now, sessions: [] },
      models: { getAvailable: async () => [model] }, ...(name === 'empty-scope' ? { scopedModels: [] } : {}), signal: new AbortController().signal }));
    dreams.push({ name, outcome, recorded: result });
  }
  const text = `${JSON.stringify({ now, entries, base, materialize, runs, retention, usageEntries, usage: memoryRunUsage(usageEntries), control, model, dreams }, null, 2)}\n`;
  if (process.argv.includes('--write')) await writeFile(fixture, text);
  else if (text !== await readFile(fixture, 'utf8')) throw Error('Memory processing fixture is stale');
} finally { await rm(temporary, { recursive: true, force: true }); }

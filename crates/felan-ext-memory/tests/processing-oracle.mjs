import { createHash } from 'node:crypto';
import { access, mkdir, mkdtemp, readFile, readdir, realpath, rename, rm, stat, symlink, truncate, utimes, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const pkg = new URL('../../../original/packages/ext-memory/dist/', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const pi = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/api/openai-completions.js', import.meta.url);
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
  const { LocalMemoryCoordinator } = await import(new URL('local/coordinator.js', pkg));
  const { acquireLocalMemoryLease } = await import(new URL('local/lease.js', pkg));
  const { createMemoryDaemonProvider } = await import(new URL('daemon-provider.js', pkg));
  const { resolveLocalMemoryProject } = await import(new URL('local/project.js', pkg));
  const { acquireSharedLocalMemoryCoordinator } = await import(new URL('local/shared.js', pkg));
  const { LocalMemoryStore } = await import(new URL('local/store.js', pkg));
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
  const unsafeRuns = [];
  for (const name of ['ownership', 'oversized', 'append-failure']) {
    const paths = location(name);
    const run = await LocalMemoryRun.create({ runtime }, { ...paths, projectRoot: join(root, name), checkpoints: [checkpoints[0]], baseFingerprint: base.fingerprint });
    const path = run.sessionManager.getSessionFile();
    const manifest = join(run.directory, 'manifest.json');
    const before = await readFile(manifest, 'utf8');
    const outcome = { runId: run.metadata.sessionId, status: 'failure', at: now };
    const reconcile = () => LocalMemoryRun.reconcile({ runtime }, paths, outcome);
    let result;
    if (name === 'ownership') {
      const header = (await readFile(path, 'utf8')).split('\n')[0];
      result = [];
      for (const value of [header, `${header}\n`]) {
        await writeFile(path, value);
        result.push({ ...await capture(reconcile), unchanged: await readFile(path, 'utf8') === value });
      }
    } else if (name === 'oversized') {
      const length = 17 * 1024 * 1024;
      await truncate(path, length);
      result = { ...await capture(reconcile), size: (await stat(path)).size };
    } else {
      await rename(path, `${path}.saved`);
      await mkdir(path);
      run.sessionManager.appendMessage({ role: 'user', content: 'First append', timestamp: millis });
      const saved = await readFile(`${path}.saved`, 'utf8');
      const first = await capture(() => run.flushJournal());
      await rm(path, { recursive: true });
      await rename(`${path}.saved`, path);
      run.sessionManager.appendMessage({ role: 'user', content: 'Second append', timestamp: millis });
      const second = await capture(() => run.flushJournal());
      result = { rejected: !!first.error, sticky: !!second.error && second.error === first.error,
        noAppend: await readFile(path, 'utf8') === saved };
    }
    unsafeRuns.push({ name, result, manifestUnchanged: before === await readFile(manifest, 'utf8') });
  }
  const term = ['completed', 'failed', 'blocked', 'cancelled', 'interrupted', 'started', 'worker_completed', 'completed', 'completed'];
  const idAt = i => `00000000-0000-4000-8000-${String(i).padStart(12, '0')}`;
  const retention = [];
  for (const name of ['missing', 'trim', 'protect', 'unsafe-entry', 'default-limit', 'malformed-manifest', 'removed-workspace']) {
    const paths = location(name);
    const limits = { ...(name === 'default-limit' ? {} : { maxCompletedRuns: 2 }), protectedRunIds: name === 'protect' ? [idAt(0), idAt(1), idAt(2)] : [] };
    if (name !== 'missing') {
      await mkdir(paths.sessionDirectory, { recursive: true });
      for (const [i, status] of (name === 'default-limit' ? Array(54).fill('completed') : term).entries()) {
        const id = idAt(i);
        const run = join(paths.projectDirectory, 'runs', id);
        await mkdir(join(run, 'workspace'), { recursive: true });
        await writeFile(join(run, 'workspace', 'saved.md'), 'staged');
        const data = { version: 1, kind: 'memory', sessionId: id, projectKey: i === 8 ? 'foreign' : paths.projectKey,
          sessionFile: `${id}.jsonl`, startedAt: now, finishedAt: new Date(millis + i).toISOString(), status };
        const manifest = join(run, 'manifest.json');
        if (name === 'malformed-manifest' && i === 0) await writeFile(manifest, '{malformed');
        else await writeJson(manifest, data);
        if (name === 'removed-workspace' && i === 0) await rm(join(run, 'workspace'), { recursive: true });
        const header = { type: 'session', id, timestamp: now, version: 3, cwd: '/fixture' };
        const marker = { type: 'custom', id: 'entry', parentId: null, timestamp: now, customType: 'felan-memory-run', data };
        await writeFile(join(paths.sessionDirectory, data.sessionFile), `${JSON.stringify(header)}\n${name !== 'default-limit' && i === 7 ? '' : `${JSON.stringify(marker)}\n`}`);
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
  for (const name of ['default', 'empty-scope', 'prefer-family', 'fallback-provider']) {
    const stagingDirectory = join(root, `dream-${name}`);
    const google = { ...model, provider: 'google', id: 'gemini-4-flash-lite' };
    const codex = { ...model, provider: 'openai-codex', id: 'gpt-5.6-luna' };
    const selection = name === 'prefer-family' ? { available: [google, codex], selected: { ...codex, id: 'gpt-5.6-sol' } }
      : name === 'fallback-provider' ? { available: [google], selected: { ...codex, id: 'expired-model' } } : undefined;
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
          if (selection) return;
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
      models: { getAvailable: async () => selection?.available ?? [model] }, ...(selection ? { selectedModel: selection.selected } : {}), ...(name === 'empty-scope' ? { scopedModels: [] } : {}), signal: new AbortController().signal }));
    dreams.push({ name, outcome, recorded: result, selection });
  }
  const journalCases = [];
  globalThis.Date = class extends ActualDate {
    constructor(...args) { super(...args); this.pinned = args.length === 0; }
    toISOString() { return this.pinned ? now : super.toISOString(); }
  };
  for (const name of ['complete', 'interrupted', 'guided', 'guided-mixed', 'all-inspect', 'classifier-offline', 'stale-holder', 'control-active', 'guided-edge', 'provider-error']) {
    const projectRoot = join(root, `journal-${name}`);
    const agentDir = join(projectRoot, 'agent');
    const sessionDir = join(agentDir, 'sessions');
    await mkdir(projectRoot);
    const requests = [];
    const classifierCalls = [];
    const classified = ['guided', 'guided-mixed', 'all-inspect', 'classifier-offline', 'guided-edge'].includes(name);
    const journalEntries = classified ? [...entries,
      { type: 'message', id: 'answer', parentId: 'entry', timestamp: now,
        message: { role: 'toolResult', toolName: 'ask_user', isError: false, content: [{ type: 'text', text: 'Keep the notes.' }], timestamp: millis } },
      { type: 'message', id: 'log', parentId: 'answer', timestamp: now,
        message: { role: 'assistant', content: [{ type: 'text', text: 'Routine progress with sk-sample.' }], timestamp: millis } },
      ...(name === 'guided-mixed' ? [{ type: 'message', id: 'mixed', parentId: 'log', timestamp: now,
        message: { role: 'assistant', content: [{ type: 'text', text: 'There is a tool call.' },
          { type: 'toolCall', id: 'tool', name: 'read', arguments: { path: 'example.md' } }], timestamp: millis } }] : []),
    ] : entries;
    if (name === 'guided-edge') for (let i = 0; i < 260; i++) {
      journalEntries.push({ type: 'message', id: `routine-${i}`, parentId: journalEntries.at(-1).id, timestamp: now,
        message: { role: 'assistant', content: [{ type: 'text', text: i === 0 ? 'oversized'.repeat(500)
          : i === 1 ? 'unfit' : i === 2 ? 'uncertain' : i === 3 ? 'unexpected' : `Routine record ${i}.` }], timestamp: millis },
      });
    }
    const leaf = journalEntries.at(-1).id;
    const cursor = createSessionCheckpoint({ getSessionId: () => 'a', getSessionFile: () => 'a', getLeafId: () => leaf, getBranch: () => journalEntries });
    const classifier = {
      canEvaluate(state, questions) {
        classifierCalls.push(['capacity', state, questions]);
        return name === 'guided-edge' ? state.items.length <= 16 && !state.items.some(item => item.content === 'unfit') : state.items.length <= 2;
      },
      async classify(state, questions) {
        classifierCalls.push(['classify', state, questions]);
        if (name === 'classifier-offline') throw new Error('Offline');
        return { answers: Object.fromEntries(Object.keys(questions).map((key, index) => [key, state.items[index].content === 'unexpected'
          ? { type: 'bool', probability: 0.99 }
          : { type: 'choice', choice: name === 'all-inspect' ? 'inspect' : 'noise', confidence: state.items[index].content === 'uncertain' ? 0.5 : 0.99 }])), metadata: { usage: { requests: 1, inputTokens: 10, outputTokens: 2, costUsd: 0.001 }, elapsedMs: 16 } };
      },
    };
    let staging;
    let midRun;
    let runId;
    let runFile;
    let appended;
    let enter;
    let release;
    const entered = new Promise(resolve => { enter = resolve; });
    const released = new Promise(resolve => { release = resolve; });
    const withAppend = new Proxy(runtime.files, { get(target, key) {
      if (key === 'append') return async (path, data, ...rest) => {
        await target.append(path, data, ...rest);
        if (path === runFile && new TextDecoder().decode(data).includes('Check notes.')) appended?.();
      };
      const value = Reflect.get(target, key, target);
      return typeof value === 'function' ? value.bind(target) : value;
    } });
    const recordingRuntime = new Proxy(runtime, { get(target, key) {
      if (key === 'files') return withAppend;
      const value = Reflect.get(target, key, target);
      return typeof value === 'function' ? value.bind(target) : value;
    } });
    const environment = { runtime: recordingRuntime, sessions: { ...sessions,
      async checkpoint(id) { return { sessionId: id, revision: 'fixed', branch: leaf }; },
      async history(id) { return { sessionId: id, revision: 'fixed', branch: leaf, entries: journalEntries }; },
    } };
    const coordinator = new LocalMemoryCoordinator({ agentDir, sessionDir, recover: false, now: () => millis,
      dreamRunner: createDefaultLocalMemoryDreamRunner(environment, { async createSession(options) {
        const manager = options.sessionManager;
        runId = manager.getSessionId();
        runFile = manager.getSessionFile();
        manager.appendModelChange(options.model.provider, options.model.id);
        manager.appendThinkingLevelChange('off');
        staging = await tree(join(options.runtime.cwd, '.dreaming/input'));
        const messages = [];
        let listener;
        let tools;
        return { session: {
          messages, thinkingLevel: 'off', async bindExtensions() {},
          setActiveToolsByName(names) { tools = names; }, getActiveToolNames: () => tools,
          subscribe(callback) { listener = callback; return () => { listener = undefined; }; },
          async abort() {}, async dispose() {},
          async prompt(prompt) {
            const tool = options.customTools[0];
            const system = { role: 'system', content: options.appendSystemPrompt.join('\n'), timestamp: millis,
              toolsAdded: [{ name: tool.name, description: tool.description, parameters: tool.parameters }] };
            const append = message => { messages.push(message); manager.appendMessage(message); };
            manager.appendMessage(system);
            append({ role: 'user', content: prompt, timestamp: millis });
            for (const text of ['Check notes.', 'Ready.']) {
              const sent = await streamSimple(model, { messages: [system, ...messages] }, {
                apiKey: 'fixture-no-network', onPayload(payload) { requests.push(JSON.stringify(payload)); throw new Error('recording stops before transport'); },
              }).result();
              if (!sent.errorMessage?.includes('recording stops before transport')) throw new Error('The Pi request hook did not run');
              append({ role: 'assistant', content: [{ type: 'text', text }], api: model.api, provider: model.provider, model: model.id,
                usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0,
                  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } }, stopReason: name === 'provider-error' && text === 'Ready.' ? 'error' : 'stop', timestamp: millis,
                ...(name === 'provider-error' && text === 'Ready.' ? { errorMessage: 'Provider failed apiKey=sample-value Bearer sample-access-token' } : {}) });
              const flushed = new Promise(resolve => { appended = resolve; });
              listener({ type: 'turn_end' });
              if (text === 'Check notes.') {
                await flushed;
                midRun = await readFile(runFile, 'utf8');
                if (name === 'interrupted') throw new Error('Memory worker stopped between turns');
                if (name === 'control-active') { enter(); await released; }
              }
            }
            await options.runtime.writeFile('.memory/summary.md', new TextEncoder().encode('# Memory summary\n\nPublished summary.\n'));
          },
        } };
      } }),
    });
    const attachment = coordinator.attach({ environment, models: { getAvailable: async () => [model] }, scheduling: true,
      ...(classified ? { classifier } : {}) });
    let lease;
    try {
      await attachment.recordCheckpoint(projectRoot, cursor);
      const directory = await attachment.canonicalDirectory(projectRoot);
      let before;
      if (name === 'stale-holder') {
        lease = await acquireLocalMemoryLease(environment, join(directory, '..'));
        const blocked = await attachment.runNow(projectRoot);
        before = { state: blocked.state, message: blocked.message, pending: blocked.pendingCheckpoints, oldCurrent: await lease.verify() };
        const stale = (Date.now() - 86_400_000) / 1000;
        for (const file of ['writer.lock', 'writer.gate.lock']) await utimes(join(directory, '..', file), stale, stale);
      }
      const active = attachment.runNow(projectRoot);
      let activeControl;
      if (name === 'control-active') {
        await Promise.race([entered, active.then(() => { throw new Error('Worker did not pause'); })]);
        let command;
        const hooks = {};
        const notifications = [];
        let report;
        const reported = new Promise(resolve => { report = resolve; });
        const queued = Promise.withResolvers();
        const control = { ...attachment, async runNow(cwd) {
          queued.resolve();
          // Let the first run read its final status before the second starts another attempt.
          await active;
          return attachment.runNow(cwd);
        } };
        const ctx = { cwd: projectRoot, sessionManager: { getSessionId: () => 'a' } };
        createMemoryControlExtension({ agentDir, coordinator: control, presentation: {} })({
          registerCommand(_name, definition) { command = definition.handler; }, on(name, handler) { hooks[name] = handler; },
          ui: { async status() {}, async removeStatus() {}, async notify(event) {
            notifications.push(event);
            if (event.text.startsWith('Local memory:')) report();
          } },
        });
        await hooks.session_start({}, ctx);
        try {
          await command('run', ctx);
          await queued.promise;
          await command('disable', ctx);
          const current = await attachment.status(projectRoot);
          activeControl = { before: [...notifications], state: current.state, pending: current.pendingCheckpoints };
        } finally { release(); }
        await active;
        await reported;
        await hooks.session_shutdown({}, ctx);
        activeControl.notifications = notifications.map(event => ({ ...event, text: event.text.replaceAll(runId, '<run>') }));
      }
      const status = await active;
      const takeover = lease && { before, oldFenced: !await lease.verify() };
      const projectKey = directory.split('/').at(-2);
      const normalize = value => value.replaceAll(projectKey, '<project>');
      const manifest = await readFile(join(directory, '..', 'runs', runId, 'manifest.json'), 'utf8');
      journalCases.push({ name, requests, state: status.state, pending: status.pendingCheckpoints, cursor, journalEntries, staging, classifierCalls: name === 'guided-edge' ? createHash('sha256').update(JSON.stringify(classifierCalls)).digest('hex') : classifierCalls, takeover, activeControl,
        midRun: normalize(removeIds(midRun, runId)), journal: normalize(removeIds(await readFile(runFile, 'utf8'), runId)),
        manifest: normalize(manifest.replaceAll(root, '<root>').replaceAll(runId, '<run>')) });
    } finally { release(); await lease?.release(); await attachment.detach(); await coordinator.dispose(); }
  }
  const symlinks = {};
  const staging = join(root, 'symlink-staging');
  await mkdir(join(staging, '.memory'), { recursive: true });
  await writeFile(join(staging, '.memory', 'inside.md'), 'inside marker');
  await writeFile(join(root, 'outside.md'), 'outside marker');
  await symlink('inside.md', join(staging, '.memory', 'internal.md'));
  await symlink(join(root, 'outside.md'), join(staging, '.memory', 'external.md'));
  const symlinkRunner = createDefaultLocalMemoryDreamRunner({ runtime }, { async createSession(options) {
    for (const name of ['internal', 'external']) {
      symlinks[name] = await capture(async () => new TextDecoder().decode(await options.runtime.readFile(`.memory/${name}.md`)));
    }
    throw new Error('probed');
  } });
  const probe = await capture(() => symlinkRunner({ stagingDirectory: staging, models: { getAvailable: async () => [model] }, signal: new AbortController().signal }));
  if (probe.error !== 'probed') throw new Error('The symlink worker did not run');
  const scheduler = {};
  const env = { runtime, sessions };
  const agentDir = join(root, 'scheduler-agent');
  const initial = join(root, 'scheduler-initial');
  const late = join(root, 'scheduler-late');
  const periodic = join(root, 'scheduler-periodic');
  await Promise.all([agentDir, initial, late, periodic].map(path => mkdir(path)));
  const seed = async (cwd, checkpoint) => {
    const store = new LocalMemoryStore(env, agentDir, await resolveLocalMemoryProject(env, cwd));
    await store.initialize();
    await store.recordCheckpoint(checkpoint);
  };
  await seed(initial, checkpoints[0]);
  const definition = createMemoryDaemonProvider({ runtime, projects: [initial, `${initial}/.`] });
  scheduler.contract = definition.provides[0].key;
  const maintenance = { agentDir, signal: new AbortController().signal, allowedModels: async () => undefined, sessions: () => sessions,
    async openWorker() { throw new Error('Read-only scheduler called a worker'); } };
  const provider = await definition.create({ services: { get(contract) { return contract.id === 'felan.host.maintenance' ? maintenance : undefined; } } });
  const service = provider.implementations[0].value;
  const status = async () => (await service.status()).map(({ projectRoot, status }) => ({ projectRoot: projectRoot.replace(root, '<root>'), status }))
    .sort((a, b) => a.projectRoot.localeCompare(b.projectRoot));
  const realTimeout = globalThis.setTimeout;
  const realInterval = globalThis.setInterval;
  let wake;
  let tick;
  let debounceCount = 0;
  globalThis.setTimeout = (fn, delay, ...args) => {
    if (delay !== 2000) return realTimeout(fn, delay, ...args);
    debounceCount++;
    scheduler.debounce = delay;
    wake = fn;
    return realTimeout(() => {}, 600_000);
  };
  globalThis.setInterval = (fn, delay) => {
    scheduler.interval = delay;
    tick = fn;
    return realInterval(() => {}, delay);
  };
  const shared = acquireSharedLocalMemoryCoordinator({ agentDir });
  const attachment = shared.coordinator.attach({ environment: env, models: {}, scheduling: false });
  try {
    scheduler.beforeActivation = await status();
    await provider.activate();
    scheduler.initial = await status();
    await attachment.recordCheckpoint(late, checkpoints[1]);
    await attachment.recordCheckpoint(late, checkpoints[2]);
    scheduler.coalesced = debounceCount;
    scheduler.beforeWake = await status();
    wake();
    scheduler.woken = await status();
    await seed(periodic, checkpoints[0]);
    tick();
    scheduler.periodic = await status();
    await provider.settle('drain');
    scheduler.closed = await status();
  } finally {
    globalThis.setTimeout = realTimeout;
    globalThis.setInterval = realInterval;
    await provider.dispose();
    await attachment.detach();
    await shared.release();
  }
  const text = `${JSON.stringify({ now, entries, base, materialize, runs, unsafeRuns, retention, usageEntries, usage: memoryRunUsage(usageEntries), control, model, dreams, journalCases, symlinks, scheduler }, null, 2)}\n`;
  if (process.argv.includes('--write')) await writeFile(fixture, text);
  else {
    const expected = await readFile(fixture, 'utf8');
    if (text !== expected) {
      let offset = 0;
      while (text[offset] === expected[offset]) offset++;
      throw Error(`Memory processing fixture differs at byte ${Buffer.byteLength(text.slice(0, offset))}: expected ${JSON.stringify(expected.slice(offset, offset + 160))}, got ${JSON.stringify(text.slice(offset, offset + 160))}`);
    }
  }
} finally { await rm(temporary, { recursive: true, force: true }); }

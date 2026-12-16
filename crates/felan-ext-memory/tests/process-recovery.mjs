import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { access, mkdir, readFile, readdir, utimes, writeFile } from 'node:fs/promises';
import { basename, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const pkg = new URL('../../../original/packages/ext-memory/dist/', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const firstTurn = 'First fixture turn.';
const secondTurn = 'Second fixture turn.';
const readJson = async path => JSON.parse(await readFile(path, 'utf8'));

if (process.env.FELAN_CRASH_ACTION) {
  await worker();
} else {
  try {
    await Promise.all([core, ...['local/coordinator.js', 'local/dreamer.js'].map(file => new URL(file, pkg))].map(file => access(file)));
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    console.log('SKIP: ext-memory or agent-core dist is absent');
    process.exit(77);
  }
  await compare(...process.argv.slice(2));
}

async function worker() {
  const { FELAN_CRASH_ACTION: action, FELAN_CRASH_BOUNDARY: boundary, FELAN_CRASH_INPUT: inputFile,
    FELAN_CRASH_NOW: seconds, FELAN_CRASH_PROJECT: project, FELAN_AGENT_DIR: agentDir } = process.env;
  const { checkpoint, entries, model, summary } = await readJson(inputFile);
  const { HostAgentRuntime } = await import(core);
  const { LocalMemoryCoordinator } = await import(new URL('local/coordinator.js', pkg));
  const { createDefaultLocalMemoryDreamRunner } = await import(new URL('local/dreamer.js', pkg));
  const millis = Number(seconds) * 1000;
  const ActualDate = globalThis.Date;
  const iso = new ActualDate(millis).toISOString();
  // Lease age checks use the real clock. Pin only timestamps written to the store.
  globalThis.Date = class extends ActualDate {
    constructor(...args) { super(...args); this.pinned = args.length === 0; }
    toISOString() { return this.pinned ? iso : super.toISOString(); }
  };

  const host = new HostAgentRuntime(project, {
    pathAccess: 'host', sessionStorageRoot: join(agentDir, 'storage'), agentStorageRoot: agentDir,
  });
  const stopAtBoundary = async () => {
    process.stdin.resume();
    process.stdout.write('CRASH_READY\n');
    await new Promise(() => {});
  };
  const files = forwarding(host.files, {
    async move(source, target) {
      await host.files.move(source, target);
      if (action !== 'crash') return;
      if (boundary === 'before-ack' && basename(target) === 'commit.json' && (await readJson(target)).phase === 'published') {
        await stopAtBoundary();
      }
      if (boundary === 'after-ack' && basename(target) === 'state.json' && (await readJson(target)).processed[checkpoint.sessionId]) {
        await stopAtBoundary();
      }
    },
    async append(path, bytes, ...rest) {
      await host.files.append(path, bytes, ...rest);
      if (action === 'crash' && boundary === 'between-turns' && path.endsWith('.jsonl') &&
        Buffer.from(bytes).toString('utf8').trimEnd().split('\n').map(JSON.parse)
          .some(entry => entry.type === 'message' && entry.message.content[0]?.text === firstTurn)) {
        await stopAtBoundary();
      }
    },
  });
  const revision = { sessionId: checkpoint.sessionId, revision: 'fixed', branch: checkpoint.leafId };
  const environment = { runtime: forwarding(host, { files }), sessions: {
    current: { id: checkpoint.sessionId, root: checkpoint.sessionId },
    async checkpoint() { return revision; },
    async history() { return { ...revision, entries }; },
  } };
  const coordinator = new LocalMemoryCoordinator({ agentDir, sessionDir: join(agentDir, 'sessions'), recover: false, now: () => millis,
    dreamRunner: createDefaultLocalMemoryDreamRunner(environment, { async createSession(options) {
      let listener, tools;
      const messages = [];
      return { session: {
        messages, thinkingLevel: 'off',
        async bindExtensions() {},
        setActiveToolsByName(names) { tools = names; },
        getActiveToolNames: () => tools,
        subscribe(callback) { listener = callback; return () => { listener = undefined; }; },
        async abort() {},
        async dispose() {},
        async prompt(prompt) {
          if (action === 'seed-failure' || action === 'fail') throw new Error('Fixture model request failed');
          const append = message => { messages.push(message); options.sessionManager.appendMessage(message); };
          append({ role: 'user', content: prompt, timestamp: millis });
          for (const text of [firstTurn, secondTurn]) {
            append({ role: 'assistant', content: [{ type: 'text', text }], api: model.api, provider: model.provider, model: model.id,
              usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0,
                cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } }, stopReason: 'stop', timestamp: millis });
            listener({ type: 'turn_end' });
            if (action === 'crash' && boundary === 'between-turns') await new Promise(() => {});
          }
          await options.runtime.writeFile('.memory/summary.md', Buffer.from(summary));
        },
      } };
    } }),
  });
  const attachment = coordinator.attach({ environment, models: { getAvailable: async () => [model] }, scheduling: action !== 'recover' });
  try {
    if (action === 'recover') {
      await attachment.canonicalDirectory(project);
    } else {
      if (action === 'crash' || action === 'seed-failure') await attachment.recordCheckpoint(project, checkpoint);
      if (['seed-failure', 'fail', 'inspect', 'retry'].includes(action)) {
        const status = await (action === 'inspect' ? attachment.status(project)
          : action === 'retry' ? attachment.retryProject(project) : attachment.runNow(project));
        process.stdout.write(`CONTROL_STATUS ${JSON.stringify(status)}\n`);
        return;
      }
      const status = await attachment.runNow(project);
      assert.equal(action, 'complete', `crash boundary was not reached: ${JSON.stringify(status)}`);
      assert.equal(status.state, 'idle', JSON.stringify(status));
      assert.equal(status.pendingCheckpoints, 0, JSON.stringify(status));
    }
  } finally {
    await attachment.detach();
    await coordinator.dispose();
  }
}

function forwarding(host, overrides) {
  return new Proxy(host, { get(target, key) {
    if (Object.hasOwn(overrides, key)) return overrides[key];
    const value = Reflect.get(target, key, target);
    return typeof value === 'function' ? value.bind(target) : value;
  } });
}

async function compare(root, rustWorker, boundary) {
  assert.ok(root.startsWith('/tmp/') || root.startsWith('/private/tmp/'));
  const project = join(root, 'workspace');
  await mkdir(project);
  const fixture = await readJson(new URL('./processing.json', import.meta.url));
  const { cursor: checkpoint, journalEntries: entries } = fixture.journalCases.find(value => value.name === 'complete');
  const summary = '# Memory summary\n\nPublished fixture memory.\n';
  const input = join(root, 'input.json');
  await writeFile(input, JSON.stringify({ checkpoint, entries, model: fixture.model, summary }));
  const key = createHash('sha256').update(project).digest('hex');
  const acknowledged = boundary === 'after-ack';

  async function recover(backend) {
    const agent = join(process.env.FELAN_AGENT_DIR, backend);
    await mkdir(agent);
    const store = join(agent, 'memory/v1/projects', key);
    const run = (action, second) => runWorker(backend, rustWorker, {
      ...process.env, FELAN_AGENT_DIR: agent, FELAN_CRASH_PROJECT: project, FELAN_CRASH_INPUT: input,
      FELAN_CRASH_BOUNDARY: boundary, FELAN_CRASH_ACTION: action, FELAN_CRASH_NOW: String(1770000000 + second),
    });
    if (boundary === 'failure-ceiling') {
      let failed;
      for (let second = 0; second < 3; second++) {
        failed = await run(second === 0 ? 'seed-failure' : 'fail', second);
        assert.equal(failed.consecutiveFailures, second + 1, backend);
        assert.equal(failed.pendingCheckpoints, 1, backend);
      }
      const disabled = await run('inspect', 3);
      const { message: _, ...persisted } = failed;
      assert.deepEqual(disabled, persisted, backend);
      assert.equal(disabled.enabled, false, backend);
      assert.equal(disabled.state, 'disabled', backend);
      const failedManifest = await readJson(join(store, 'runs', disabled.lastRunId, 'manifest.json'));
      assert.equal(failedManifest.status, 'failed', backend);
      const recovered = await snapshot(store, disabled.lastRunId, backend);
      const retried = await run('retry', 4);
      assert.equal(retried.enabled, true, backend);
      assert.equal(retried.state, 'idle', backend);
      assert.equal(retried.pendingCheckpoints, 0, backend);
      assert.equal(retried.consecutiveFailures, 0, backend);
      assert.equal(await readFile(join(store, 'current/summary.md'), 'utf8'), summary, backend);
      const complete = await snapshot(store, [disabled.lastRunId, retried.lastRunId], backend);
      assert.equal((await readdir(join(store, 'runs'))).length, 4, backend);
      return { recovered, complete };
    }
    await run('crash', 0);
    const control = await readJson(join(store, 'control.json'));
    const state = await readJson(join(store, 'state.json'));
    assert.ok(control.activeAttempt?.runId, backend);
    assert.equal(control.activeAttempt.published, undefined, backend);
    const crashedRun = control.activeAttempt.runId;
    const manifestPath = join(store, 'runs', crashedRun, 'manifest.json');
    const manifest = await readJson(manifestPath);
    const journalPath = join(agent, 'sessions/memory', manifest.sessionFile);
    const turns = async () => (await readFile(journalPath, 'utf8')).trimEnd().split('\n').map(JSON.parse)
      .filter(entry => entry.type === 'message' && entry.message.role === 'assistant')
      .flatMap(entry => entry.message.content.map(block => block.text));
    const staging = join(store, 'staging');
    const transactions = await readdir(staging);
    assert.deepEqual(await turns(), boundary === 'between-turns' ? [firstTurn] : [firstTurn, secondTurn], backend);
    assert.equal(manifest.status, boundary === 'between-turns' ? 'started' : 'worker_completed', backend);
    if (boundary === 'between-turns') {
      assert.deepEqual(transactions, [], backend);
    } else {
      assert.equal(transactions.length, 1, backend);
      const transaction = await readJson(join(staging, transactions[0], 'commit.json'));
      assert.equal(transaction.phase, 'published', backend);
      assert.equal(transaction.attempt.runId, crashedRun, backend);
      assert.equal(transaction.fingerprint, manifest.outputFingerprint, backend);
      assert.equal(state.memoryFingerprint, acknowledged ? transaction.fingerprint : transaction.baseFingerprint, backend);
      assert.equal(await readFile(join(store, 'current/summary.md'), 'utf8'), summary, backend);
    }
    assert.deepEqual(state.pending[checkpoint.sessionId]?.checkpoint, acknowledged ? undefined : checkpoint, backend);
    assert.deepEqual(state.processed[checkpoint.sessionId]?.checkpoint, acknowledged ? checkpoint : undefined, backend);

    // Age the locks the killed process left behind instead of waiting for their stale interval.
    for (const name of ['writer.lock', 'writer.gate.lock', ...(boundary === 'between-turns' ? [] : ['state.json.lock'])]) {
      await utimes(join(store, name), 946684800, 946684800);
    }
    await run('recover', 1);
    const recovered = await snapshot(store, crashedRun, backend);
    const recoveredControl = await readJson(join(store, 'control.json'));
    assert.equal(recoveredControl.activeAttempt, undefined, backend);
    assert.equal(recoveredControl.consecutiveFailures, 0, backend);
    assert.equal(recoveredControl.lastOutcome.runId, crashedRun, backend);
    assert.equal(recoveredControl.lastOutcome.status, acknowledged ? 'success' : 'cancelled', backend);
    const recoveredState = await readJson(join(store, 'state.json'));
    assert.deepEqual(recoveredState.pending[checkpoint.sessionId]?.checkpoint, acknowledged ? undefined : checkpoint, backend);
    assert.deepEqual(recoveredState.processed[checkpoint.sessionId]?.checkpoint, acknowledged ? checkpoint : undefined, backend);
    assert.equal(recoveredState.memoryFingerprint, state.memoryFingerprint, backend);
    const recoveredSummary = await readFile(join(store, 'current/summary.md'), 'utf8');
    assert.equal(recoveredSummary === summary, acknowledged, backend);
    assert.equal((await readJson(manifestPath)).status, acknowledged ? 'completed' : 'cancelled', backend);
    assert.deepEqual(await turns(), boundary === 'between-turns' ? [firstTurn] : [firstTurn, secondTurn], backend);
    await assert.rejects(access(join(store, 'runs', crashedRun, 'workspace')), { code: 'ENOENT' });

    await run('complete', 2);
    const finalControl = await readJson(join(store, 'control.json'));
    const finalRun = finalControl.lastOutcome.runId;
    assert.equal(finalRun === crashedRun, acknowledged, backend);
    assert.equal(finalControl.lastOutcome.status, 'success', backend);
    assert.equal(finalControl.consecutiveFailures, 0, backend);
    const complete = await snapshot(store, finalRun, backend);
    const finalState = await readJson(join(store, 'state.json'));
    assert.deepEqual(finalState.pending, {}, backend);
    assert.deepEqual(finalState.processed[checkpoint.sessionId].checkpoint, checkpoint, backend);
    assert.equal(await readFile(join(store, 'current/summary.md'), 'utf8'), summary, backend);
    assert.equal((await readdir(join(store, 'runs'))).length, acknowledged ? 1 : 2, backend);
    assert.equal((await readJson(join(store, 'runs', finalRun, 'manifest.json'))).status, 'completed', backend);
    if (acknowledged) assert.deepEqual(complete, recovered, `${backend}: restarting changed the acknowledged publication`);
    return { recovered, complete };
  }

  const expected = await recover('typescript');
  const actual = await recover('rust');
  for (const phase of ['recovered', 'complete']) {
    assert.deepEqual(Object.keys(actual[phase]).sort(), Object.keys(expected[phase]).sort(), `${phase}: canonical file set`);
    for (const [file, contents] of Object.entries(expected[phase])) {
      assert.ok(actual[phase][file].equals(contents), `${phase}: ${file} differs\nTypeScript: ${contents}\nRust: ${actual[phase][file]}`);
    }
  }
}

async function snapshot(store, runId, backend) {
  assert.deepEqual(await readdir(join(store, 'staging')), [], `${backend}: recovered staging`);
  const canonical = {};
  async function collect(relative) {
    for (const entry of await readdir(join(store, relative), { withFileTypes: true })) {
      const file = join(relative, entry.name);
      if (entry.isDirectory()) await collect(file);
      else {
        assert.ok(entry.isFile(), `${backend}: unexpected entry ${file}`);
        canonical[file] = await readFile(join(store, file));
      }
    }
  }
  await collect('current');
  for (const name of ['project.json', 'state.json']) canonical[name] = await readFile(join(store, name));
  let control = await readFile(join(store, 'control.json'), 'utf8');
  for (const [index, id] of [runId].flat().entries()) control = control.replaceAll(id, `<run-${index}>`);
  canonical['control.json'] = Buffer.from(control);
  return canonical;
}

async function runWorker(backend, rustWorker, env) {
  const { FELAN_CRASH_ACTION: action, FELAN_CRASH_BOUNDARY: boundary } = env;
  const command = backend === 'rust' ? rustWorker : process.execPath;
  const args = backend === 'rust' ? ['--exact', 'crash_fixture_worker', '--ignored', '--nocapture'] : [fileURLToPath(import.meta.url)];
  const child = spawn(command, args, { env, stdio: ['pipe', 'pipe', 'pipe'] });
  let stdout = '', stderr = '', ready = false, timedOut = false;
  const timer = setTimeout(() => { timedOut = true; child.kill('SIGKILL'); }, 30_000);
  child.stdout.setEncoding('utf8').on('data', chunk => {
    stdout += chunk;
    if (action === 'crash' && !ready && stdout.includes('CRASH_READY\n')) {
      ready = true;
      child.kill('SIGKILL');
    }
  });
  child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
  try {
    const [code, signal] = await once(child, 'close');
    const detail = `${backend}/${action}/${boundary}: ${code ?? signal}\n${stdout}\n${stderr}`;
    assert.ok(!timedOut, `Timed out waiting for ${detail}`);
    if (action === 'crash') {
      assert.ok(ready, `Worker never reached the boundary: ${detail}`);
      assert.equal(signal, 'SIGKILL', detail);
    } else {
      assert.equal(code, 0, detail);
      const status = stdout.split('\n').find(line => line.includes('CONTROL_STATUS '));
      if (status) return JSON.parse(status.split('CONTROL_STATUS ')[1]);
    }
  } finally {
    clearTimeout(timer);
    child.stdin.destroy();
  }
}

import { offlineEnvironment } from '../offline-environment.mjs';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import { EventEmitter, once } from 'node:events';
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { networkInterfaces } from 'node:os';
import { dirname, isAbsolute, join, normalize } from 'node:path';
import { createInterface } from 'node:readline';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { connectLocalIpc, probeDaemon, readControlFrame } from '../../../original/apps/daemon/dist/daemon/ipc.js';
import { assertTargetIdentity, canonicalProspectivePath, pathsOverlap, resolveDaemonTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { provider } from '../session-compare/provider.mjs';

const daemonEntry = fileURLToPath(new URL('../../../original/apps/felan/dist/daemon-host.js', import.meta.url));
const host = fileURLToPath(new URL('../../../original/apps/felan/src/host.json', import.meta.url));
const deadlineMs = 60_000;
const historyLength = 4096;
const legacyId = 'legacy-violet';
const ordinary = Array.from({ length: 40 }, (_, index) => ({
  prompt: `Synthetic prompt ${index + 1}.`, answer: `Synthetic reply ${index + 1}.`, close: index % 10 === 0,
}));
const toolAnswer = 'The fixture is a violet bicycle. The task is recorded.';
const childAnswer = 'Synthetic child completed.';
const parentAnswer = 'Synthetic child queued.';
const childNoticeAnswer = 'Synthetic child result acknowledged.';
const backgroundAnswer = 'Synthetic background process started.';
const backgroundNoticeAnswer = 'Synthetic background process finished.';
const backgroundRelease = 'release-background';
const backgroundCommand = "printf 'synthetic background output\\n'; i=0; " +
  `while [ "$i" -lt 120 ]; do [ -f ${backgroundRelease} ] && exit 0; i=$((i + 1)); sleep 1; done; exit 1`;
const pendingBackgroundRelease = 'release-pending-background';
const pendingBackgroundCommand = backgroundCommand.replace(backgroundRelease, pendingBackgroundRelease);
const priorAnswer = 'Synthetic session ready for a second turn.';
const partialAnswer = 'Synthetic reply interrupted by the daemon exit.';
const reopenModel = 'gpt-5.5-sol-store-fixture';
const reopenChildren = [
  { type: 'general', call: 'call_allowed_child', description: 'Closed child with a stored allow-list', close: true },
  { type: 'reviewer', call: 'call_review_child', description: 'Completed reviewer after a tool call' },
];

const reply = (text, model = 'script') => ({ model, parts: [{ text }] });
const tool = (id, name, args) => ({ id, tool: name, args });
const calls = (...parts) => ({ model: 'script', parts, finish: 'tool_calls', offeredTools: parts.map(part => part.tool) });
const scripts = [
  ...ordinary.map(item => reply(item.answer)),
  calls(tool('call_read', 'read', { path: 'fixture.txt' }), tool('call_task', 'TaskCreate', { title: 'Inspect the synthetic bicycle' })),
  reply(toolAnswer),
  calls(tool('call_child', 'Agent', { prompt: 'Return a synthetic child result.', description: 'Read the fixture', subagent_type: 'general', model: 'm1/fixture-child' })),
  reply(parentAnswer),
  { ...reply(childAnswer, 'fixture-child'), startAfter: 'release-child' },
  reply(childNoticeAnswer),
  ...reopenChildren.flatMap(({ type, call, description }) => [
    calls(tool(call, 'Agent', { prompt: 'Return a synthetic child result.', description, subagent_type: type,
      ...(type === 'reviewer' ? { max_turns: 2 } : { model: `openai/${reopenModel}` }) })),
    reply(parentAnswer),
    ...(type === 'reviewer' ? [
      { model: reopenModel, startAfter: call, parts: [tool('call_child_read', 'read', { path: 'fixture.txt' })], finish: 'tool_calls', offeredTools: ['read'] },
      { ...reply(childAnswer, reopenModel), absentTools: ['read'] },
    ] : [{ ...reply(childAnswer, reopenModel), startAfter: call }]),
    reply(childNoticeAnswer),
  ]),
  calls(tool('call_background', 'bash', { command: backgroundCommand, background: true })),
  reply(backgroundAnswer),
  reply(backgroundNoticeAnswer),
  calls(tool('call_pending_background', 'bash', { command: pendingBackgroundCommand, background: true, tty: false })),
  { ...reply(backgroundAnswer), startAfter: 'never-release-background-turn' },
  calls(tool('call_question', 'ask_user', { question: 'Which color should the synthetic bicycle be?' })),
  reply(priorAnswer),
  { model: 'script', parts: [{ text: partialAnswer }, { after: 'never-release-crash', text: 'Unreachable.' }] },
];

function prepareAgent(args) {
  assert(process.platform === 'linux' && process.cwd() === '/work' && existsSync('/.dockerenv'), 'Run only in a disposable Linux Docker container with /work as its working directory.');
  assert(Object.values(networkInterfaces()).flat().every(address => address.internal), 'Run with Docker --network none.');
  const [agent] = args;
  assert(args.length === 1 && isAbsolute(agent) && agent !== '/' && !agent.endsWith('/') && normalize(agent) === agent,
    'Usage: node migration/tools/store-copy/synthetic.mjs <empty-agent-directory>');
  assert(!pathsOverlap('/work', agent) && canonicalProspectivePath(agent) === agent, 'Use a canonical agent directory outside /work.');
  const target = { kind: 'production', agentDir: agent, storeRoots: [] };
  const resolved = resolveDaemonTarget(target);
  assert(!existsSync(resolved.endpoint), 'The production socket path is already in use. Use a fresh container.');
  const existing = lstatSync(agent, { throwIfNoEntry: false });
  if (existing) {
    assert(existing.isDirectory() && existing.uid === process.getuid() && !(existing.mode & 0o022), 'The agent directory must be owned by this user and not writable by other users.');
    assert.equal(readdirSync(agent).length, 0, 'The agent directory must be empty.');
  } else mkdirSync(agent, { recursive: true, mode: 0o700 });
  return { agent, target, resolved };
}

function seedLegacy(agent, cwd) {
  const fixture = readFileSync(new URL(`../../session-cases/fixtures/${legacyId}.jsonl`, import.meta.url), 'utf8');
  const end = fixture.indexOf('\n');
  const header = JSON.parse(fixture.slice(0, end));
  const directory = join(agent, 'sessions', `--${cwd.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  writeFileSync(join(directory, `${legacyId}.jsonl`), JSON.stringify({ ...header, cwd }) + fixture.slice(end), { flag: 'wx' });
}

function seedMissingRoot(agent, cwd, root) {
  assert(!existsSync(root));
  const id = randomUUID();
  const now = Date.now();
  const row = { id, root: id, cwd, piPath: join(root, `${id}.jsonl`), title: 'Synthetic missing store root',
    state: 'open', residency: 'evicted', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 },
    branch: id, revision: 1, updatedAt: now, activityAt: now };
  const db = new DatabaseSync(join(agent, 'daemon-control/control.sqlite'));
  try {
    db.prepare('INSERT INTO sessions (id, ord, data) SELECT ?, COALESCE(MAX(ord), 0) + 1, ? FROM sessions')
      .run(id, JSON.stringify(row));
  } finally { db.close(); }
  const known = join(agent, 'daemon-store-roots.json');
  const roots = existsSync(known) ? JSON.parse(readFileSync(known, 'utf8')) : [];
  writeFileSync(known, JSON.stringify([...roots, root]), { mode: 0o600 });
}

function seedUnacknowledgedChild(agent, id) {
  const db = new DatabaseSync(join(agent, 'daemon-control/control.sqlite'));
  try {
    const read = db.prepare('SELECT data FROM sessions WHERE id = ?');
    const update = db.prepare('UPDATE sessions SET data = ? WHERE id = ?');
    const child = JSON.parse(read.get(id).data);
    const parent = JSON.parse(read.get(child.parent).data);
    assert(child.execution.request.notifyOnCompletion && child.execution.completedAt && !child.execution.completionPending);
    assert(parent.state === 'open' && parent.run.state === 'idle');
    const entries = readFileSync(parent.piPath, 'utf8').trimEnd().split('\n').map(JSON.parse);
    assert(entries.some(entry => entry.customType === 'felan-execution-completion' &&
      entry.details.notice?.deliveryId === child.execution.deliveryId));
    child.execution.completionPending = true;
    parent.residency = 'evicted';
    assert.equal(update.run(JSON.stringify(child), child.id).changes, 1);
    assert.equal(update.run(JSON.stringify(parent), parent.id).changes, 1);
  } finally { db.close(); }
}

function seedClosedChildProfile(agent, id) {
  const db = new DatabaseSync(join(agent, 'daemon-control/control.sqlite'));
  try {
    const { execution, ...row } = JSON.parse(db.prepare('SELECT data FROM sessions WHERE id = ?').get(id).data);
    assert(row.parent && row.state === 'closed' && execution.completedAt && !execution.completionPending);
    row.profile = { allowedTools: ['read', 'ls', 'grep', 'edit', 'write', 'remove_memory_page'] };
    assert.equal(db.prepare('UPDATE sessions SET data = ? WHERE id = ?').run(JSON.stringify(row), id).changes, 1);
  } finally { db.close(); }
}

function seedLongImport(path, cwd) {
  const time = Date.UTC(2022, 0, 3);
  const rows = [{ type: 'session', version: 3, id: randomUUID(), cwd, timestamp: new Date(time).toISOString() }];
  function append(type, fields, offset) {
    const parentId = rows.at(-1).type === 'session' ? null : rows.at(-1).id;
    const id = rows.length.toString(16).padStart(8, '0');
    rows.push({ type, id, parentId, timestamp: new Date(time + offset).toISOString(), ...fields });
  }
  append('model_change', { provider: 'm1', modelId: 'script' }, 0);
  append('thinking_level_change', { thinkingLevel: 'off' }, 0);
  append('session_info', { name: 'Synthetic long transcript' }, 0);
  for (let index = 1; index <= historyLength; index++) {
    const content = [{ type: 'text', text: `Synthetic history entry ${index}.` }];
    const timestamp = time + index * 1000;
    const message = index % 2 ? { role: 'user', content, timestamp } : {
      role: 'assistant', content, timestamp, api: 'openai-completions', provider: 'm1', model: 'script',
      stopReason: 'stop', usage: { input: 12, output: 3, cacheRead: 0, cacheWrite: 0, totalTokens: 15,
        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
    };
    append('message', { message }, timestamp - time);
  }
  writeFileSync(path, rows.map(row => JSON.stringify(row) + '\n').join(''), { flag: 'wx' });
}

function fixturePreload() {
  // These hooks replace host I/O, not daemon target or store behavior.
  const helpers = [
    ['fixtureSecretStorageSource', '../session-compare/mcp-fixture.mjs', '../../../original/apps/felan/dist/providers/credential-storage.js'],
    ['fixtureChromeDiscoverySource', '../session-compare/chrome-fixture.mjs', '../../../original/apps/felan/dist/providers/browser/chrome-devtools.js'],
  ];
  const imports = helpers.map(([name, path]) => `import { ${name} } from ${JSON.stringify(new URL(path, import.meta.url).href)};`);
  const entries = helpers.map(([name, , path]) => `[${JSON.stringify(new URL(path, import.meta.url).href)}, ${name}]`);
  const source = `${imports.join('\n')}
import { registerHooks } from 'node:module';
const patches = new Map([${entries.join(',')}]);
registerHooks({ load(url, context, next) {
  const result = next(url, context);
  const patch = patches.get(url);
  return patch ? { ...result, source: patch(Buffer.from(result.source).toString()) } : result;
} });`;
  return `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;
}

function launch({ target, resolved }, cwd, env) {
  const child = spawn(process.execPath, ['--import', fixturePreload(), daemonEntry, JSON.stringify(target), '--host-config', host], {
    cwd, env, stdio: ['ignore', 'ignore', 'inherit', 'pipe'],
  });
  const done = new Promise(resolve => {
    child.once('error', error => resolve({ error }));
    child.once('exit', (code, signal) => resolve({ code, signal }));
  });
  const channel = child.stdio[3];
  channel.on('error', () => {});
  const ready = (async () => {
    try {
      const { re, state, outcome, identity } = await Promise.race([
        readControlFrame(channel, 15_000),
        done.then(status => { throw new Error(`Daemon exited before readiness: ${JSON.stringify(status)}`); }),
      ]);
      assert(re === 'launch' && state === 'ready' && outcome === 'accepted', 'The child did not report readiness.');
      assertTargetIdentity(resolved, identity, identity);
      assert.deepEqual(identity.rootSet, [target.agentDir]);
      await probeDaemon(resolved, identity);
      await new Promise((resolve, reject) => channel.write(Buffer.from([1]), error => error ? reject(error) : resolve()));
      channel.end();
      return identity;
    } catch (error) {
      channel.destroy();
      throw error;
    }
  })();
  return { child, done, ready };
}

async function stop(daemon) {
  if (!daemon?.child.pid || daemon.child.exitCode !== null || daemon.child.signalCode !== null) return;
  daemon.child.kill('SIGTERM');
  if (await Promise.race([daemon.done, sleep(5000, undefined, { ref: false })])) return;
  daemon.child.kill('SIGKILL');
  await daemon.done;
}

function requestId() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = 0x70 | (bytes[6] & 15);
  bytes[8] = 0x80 | (bytes[8] & 63);
  return bytes.toString('hex').replace(/^(........)(....)(....)(....)(............)$/, '$1-$2-$3-$4-$5');
}

async function withClient(resolved, abort, run) {
  abort.throwIfAborted();
  const socket = await connectLocalIpc(resolved);
  const lines = createInterface({ input: socket, crlfDelay: Infinity });
  const events = new EventEmitter();
  const frames = [];
  let failure;
  socket.on('error', error => { failure = error; events.emit('frame'); });
  lines.on('close', () => { failure ??= new Error('Daemon closed the connection.'); events.emit('frame'); });
  lines.on('line', line => {
    try { frames.push(JSON.parse(line)); } catch (error) { failure = error; }
    events.emit('frame');
  });
  async function wait(label, predicate) {
    const signal = AbortSignal.any([abort, AbortSignal.timeout(deadlineMs)]);
    try {
      for (;;) {
        const index = frames.findIndex(predicate);
        if (index >= 0) return frames.splice(index, 1)[0];
        if (failure) throw failure;
        await once(events, 'frame', { signal });
      }
    } catch (error) {
      throw new Error(`Could not read ${label} from the daemon.`, { cause: error });
    }
  }
  async function request(op, params, session) {
    const id = requestId();
    socket.write(JSON.stringify({ v: 1, id, op, params, ...(session === undefined ? {} : { session }) }) + '\n');
    const frame = await wait(op, frame => frame.re === id);
    assert.equal(frame.outcome, 'accepted', `${op}: ${JSON.stringify(frame.error)}`);
    return frame.result;
  }
  try {
    await request('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless', interactionKinds: ['form'], target: { kind: 'production' } });
    return await run({ request, wait });
  } finally {
    lines.close();
    socket.destroy();
  }
}

async function until(label, read, abort) {
  const deadline = performance.now() + deadlineMs;
  do {
    const result = await read();
    if (result) return result;
    await sleep(100, undefined, { signal: abort });
  } while (performance.now() < deadline);
  throw new Error(`Timed out waiting for ${label}.`);
}

async function populate({ agent, resolved }, cwd, importPath, daemon, fixture, abort) {
  const expected = await daemon.ready;
  const sessions = new Map([[legacyId, 'legacy transcript']]);
  const children = new Set();
  let closedChild, finishedChild;
  const useClient = run => withClient(resolved, abort, run);
  async function useSession(label, run, existing) {
    try {
      return await useClient(async client => {
        const instructions = label === 'Synthetic prompt 2.' ? 'Use the synthetic fixture.' : undefined;
        const id = existing ?? (await client.request('sessions.create', { cwd, instructions })).sessionId;
        sessions.set(id, label);
        const { snapshot } = await client.request('attach', { expected }, id);
        return run({
          id, snapshot,
          request: (op, params) => client.request(op, params, id),
          wait: (description, filter) => client.wait(description, frame => frame.session === id && filter(frame)),
        });
      });
    } catch (error) {
      throw new Error(`Could not generate ${label}.`, { cause: error });
    }
  }
  const prompt = async (session, text) => (await session.request('prompt', { text })).runId;
  const idle = (session, runId) => session.wait('idle run', ({ change }) =>
    change?.type === 'run.updated' && change.run.id === runId && change.run.state === 'idle');
  async function completion(session, runId, text) {
    await session.wait('scripted assistant reply', ({ change }) => change?.type === 'message.completed' &&
      change.message.role === 'assistant' && change.message.content.some(part => part.text === text));
    await idle(session, runId);
  }
  async function completionNotice(session, priorRuns, text) {
    const { change } = await session.wait('completion notice run', ({ change }) =>
      change?.type === 'run.updated' && change.run.state === 'running' && !priorRuns.includes(change.run.id));
    await completion(session, change.run.id, text);
  }
  async function toolCompleted(session, callId) {
    const frame = await session.wait(`tool result for ${callId}`, ({ change }) => change?.type === 'message.completed' &&
      change.message.role === 'tool' && change.message.content[0]?.id === callId);
    assert.equal(frame.change.message.content[0].isError, false);
    return frame.change.message.content[0];
  }

  for (const item of ordinary) await useSession(item.prompt, async session => {
    await completion(session, await prompt(session, item.prompt), item.answer);
    if (item.close) await session.request('close', {});
  });

  await useSession('tool calls and task', async session => {
    const runId = await prompt(session, 'Read the fixture and record a new task.');
    assert.equal((await toolCompleted(session, 'call_read')).text, 'A violet bicycle.\n');
    await toolCompleted(session, 'call_task');
    await completion(session, runId, toolAnswer);
  });

  await useSession('child execution', async session => {
    const runId = await prompt(session, 'Start a synthetic child session.');
    await toolCompleted(session, 'call_child');
    await completion(session, runId, parentAnswer);
    fixture.release('release-child');
    const child = await until('the child execution to finish', async () => {
      const { items } = await session.request('executions.list', {});
      return items.find(item => item.state === 'completed');
    }, abort);
    const completed = await session.request('executions.read', { executionId: child.id });
    assert.equal(completed.result.text, childAnswer);
    sessions.set(child.session.id, 'child execution transcript');
    children.add(child.session.id);
    await completionNotice(session, [runId], childNoticeAnswer);
    finishedChild = child.id;
  });

  for (const { type, call, description, close } of reopenChildren) await useSession(`${description} parent`, async session => {
    const runId = await prompt(session, 'Start a synthetic child session.');
    await toolCompleted(session, call);
    await completion(session, runId, parentAnswer);
    fixture.release(call);
    const child = await until('the child execution to finish', async () => {
      const { items } = await session.request('executions.list', {});
      return items.find(item => item.state === 'completed');
    }, abort);
    const completed = await session.request('executions.read', { executionId: child.id });
    assert.equal(completed.result.text, childAnswer);
    assert.equal(child.label, type);
    const id = child.session.id;
    sessions.set(id, description);
    children.add(id);
    await completionNotice(session, [runId], childNoticeAnswer);
    if (close) {
      await useClient(async client => {
        await client.request('attach', { expected }, id);
        await client.request('close', {}, id);
      });
      closedChild = id;
    }
  });

  await useSession('background process and process output', async session => {
    const runId = await prompt(session, 'Start a finite synthetic background command.');
    assert.match((await toolCompleted(session, 'call_background')).text, /^Started background process\./);
    await completion(session, runId, backgroundAnswer);
    const { resourceId, runId: shellRunId } = await session.request('shell.execute', {
      command: "printf 'synthetic process output\\n'", includeInContext: true,
    });
    await idle(session, shellRunId);
    const output = await session.request('processes.read', { root: session.id, resourceId, offset: 0, limit: 128 });
    assert.equal(output.state, 'exited');
    assert.equal(Buffer.from(output.data, 'base64').toString(), 'synthetic process output\n');
    writeFileSync(join(cwd, backgroundRelease), '', { flag: 'wx' });
    await completionNotice(session, [runId, shellRunId], backgroundNoticeAnswer);
  });

  const { sessionId: long } = await useClient(client => client.request('session.import', { cwd, path: importPath }));
  await useSession('long imported transcript', async session => {
    let page = session.snapshot.history;
    const { revision, branch } = page;
    const entries = new Set();
    const cursors = new Set();
    for (;;) {
      for (const entry of page.entries) {
        if (entry.content.some(part => /^Synthetic history entry \d+\.$/.test(part.text))) entries.add(entry.entryId);
      }
      if (!page.cursor) break;
      assert(!cursors.has(page.cursor), 'History paging repeated a cursor.');
      cursors.add(page.cursor);
      page = await session.request('session.history', { revision, branch, cursor: page.cursor });
    }
    assert.equal(entries.size, historyLength);
  }, long);

  await useSession('exited background process with a pending notice', async session => {
    await prompt(session, 'Start a background process and keep the turn open.');
    assert.match((await toolCompleted(session, 'call_pending_background')).text, /^Started background process\./);
    writeFileSync(join(cwd, pendingBackgroundRelease), '', { flag: 'wx' });
    const store = new DatabaseSync(join(agent, 'daemon-control/control.sqlite'), { readOnly: true });
    try {
      const resources = store.prepare('SELECT data FROM resources');
      await until('an exit with a pending notice', () => resources.all().some(({ data }) => {
        const row = JSON.parse(data);
        return row.session === session.id && row.command === pendingBackgroundCommand &&
          row.state === 'exited' && row.exitCode === 0 && row.notice === 'pending';
      }), abort);
    } finally { store.close(); }
  });

  await useSession('pending question', async question => {
    await prompt(question, 'Ask a synthetic question and wait for an answer.');
    const frame = await question.wait('waiting form', ({ change }) => change?.type === 'interaction.requested' &&
      change.interaction.state === 'waiting' && change.interaction.request.kind === 'form');
    assert.equal(frame.change.interaction.deferrable, true);

    await useSession('interrupted model turn', async session => {
      await completion(session, await prompt(session, 'Complete the first turn.'), priorAnswer);
      await prompt(session, 'Stream a partial synthetic answer.');
      await session.wait('partial assistant stream', frame => frame.stream?.kind === 'assistant' && frame.text.includes(partialAnswer));
      const listed = await useClient(async client => {
        const entries = [];
        let cursor;
        do {
          const page = await client.request('sessions.list', cursor ? { cursor } : {});
          entries.push(...page.entries);
          cursor = page.cursor;
        } while (cursor);
        return entries;
      });
      const ids = new Set(listed.map(entry => entry.session));
      for (const [id, label] of sessions) {
        if (children.has(id)) continue;
        assert(ids.has(id), `Synthetic ${label} is not in the ${ids.size} listed sessions.`);
      }
      assert.equal(listed.find(entry => entry.session === session.id)?.run.state, 'running');
      fixture.verify();
      abort.throwIfAborted();
      // Reopening now would replace the crash state with the TypeScript recovery result.
      assert(daemon.child.kill('SIGKILL'), 'Could not kill the fixture daemon.');
      assert.equal((await daemon.done).signal, 'SIGKILL');
    });
  });
  return { count: sessions.size, closedChild, finishedChild };
}

async function main(args) {
  const store = prepareAgent(args);
  process.umask(0o077);
  const scratch = mkdtempSync(join(dirname(store.agent), '.synthetic-'));
  const abort = new AbortController();
  const onSignal = () => abort.abort(new Error('Synthetic store generation cancelled.'));
  process.on('SIGINT', onSignal);
  process.on('SIGTERM', onSignal);
  let daemon, fixture;
  try {
    const dirs = Object.fromEntries(['project', 'tmp', 'config', 'cache', 'data', 'run'].map(name => {
      const path = join(scratch, name);
      mkdirSync(path, { mode: 0o700 });
      return [name, path];
    }));
    const env = {
      ...offlineEnvironment(scratch, { path: '/usr/local/bin:/usr/bin:/bin' }), SHELL: '/bin/bash', LANG: 'en_US.UTF-8', TZ: 'UTC', CI: '1',
      HOME: dirname(store.agent), FELAN_AGENT_DIR: store.agent, PI_CODING_AGENT_DIR: store.agent,
      TMPDIR: dirs.tmp, XDG_CONFIG_HOME: dirs.config, XDG_CACHE_HOME: dirs.cache, XDG_DATA_HOME: dirs.data, XDG_RUNTIME_DIR: dirs.run,
      PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_SKIP_VERSION_CHECK: '1', FELAN_DAEMON_FIXTURE_HOST_IO: '1',
    };
    writeFileSync(join(dirs.project, 'fixture.txt'), 'A violet bicycle.\n');
    seedLegacy(store.agent, dirs.project);
    const importPath = join(scratch, 'long.jsonl');
    seedLongImport(importPath, dirs.project);
    fixture = await provider({ agent: store.agent, env }, scripts, [], 'packaged', [], {
      extraModels: [{ id: 'fixture-child', name: 'Fixture child model' }],
      extraProviders: { openai: { api: 'openai-completions', models: [{ id: reopenModel }] } },
      settings: { enabledModels: ['m1/script', 'm1/fixture-child', `openai/${reopenModel}`],
        builtinExtensions: { powerline: false, memory: false, rtkOptimizer: false, sessionTitle: false } },
    });
    daemon = launch(store, dirs.project, env);
    const { count, closedChild, finishedChild } = await populate(store, dirs.project, importPath, daemon, fixture, abort.signal);
    seedClosedChildProfile(store.agent, closedChild);
    seedUnacknowledgedChild(store.agent, finishedChild);
    seedMissingRoot(store.agent, dirs.project, join(scratch, 'missing-root'));
    console.log(`Created ${count + 1} synthetic sessions, including ${historyLength} history messages in one session. The fixture daemon exited by SIGKILL.`);
  } finally {
    try { await stop(daemon); }
    finally {
      fixture?.close();
      rmSync(scratch, { recursive: true });
      process.off('SIGINT', onSignal);
      process.off('SIGTERM', onSignal);
    }
  }
}

await main(process.argv.slice(2));

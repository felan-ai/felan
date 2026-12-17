import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setImmediate as tick } from 'node:timers/promises';
import http from 'node:http';
import { wsModuleUrl } from "../../../migration/tools/original/packages.mjs";
import { fixtureRandom } from "../../../migration/tools/recorders/random.mjs";
fixtureRandom('remote-gaps');

const file = (path) => new URL(`../../../original/${path}`, import.meta.url);
const remote = (name) => import(file(`apps/daemon/dist/remote/${name}.js`));
if (!existsSync(file('apps/daemon/dist/remote/connector.js'))) {
  console.warn('SKIP: build the TypeScript daemon before recording');
  process.exit(0);
}
const root = realpathSync(mkdtempSync('/tmp/felan-remote-gaps-'));
process.env.HOME = join(root, 'home');
process.env.FELAN_AGENT_DIR = join(root, 'agent');
process.env.TMPDIR = join(root, 'tmp');
for (const path of ['home', 'agent', 'tmp', 'runtime', 'project']) mkdirSync(join(root, path));
const base = JSON.parse(readFileSync(new URL('fixtures/exchange.json', import.meta.url)));
const initial = base.initial;
const id = base.session;
const second = 'ffffffff-ffff-4fff-8fff-ffffffffffff';
const secret = base.http.find(x => x.path.endsWith('/poll')).response.credential;
const token = base.http.find(x => x.path.endsWith('/token')).response;
const defaultOptions = { ...base.config, apiUrl: base.origin };
const hash = (value) => createHash('sha256').update(JSON.stringify(value)).digest('hex');
const makeClock = () => {
  const timers = new Map(); let now = initial;
  return {
    now: () => now,
    setTimeout(fn, ms) { const id = Symbol(); timers.set(id, { at: now + ms, fn }); return id; },
    clearTimeout(id) { timers.delete(id); },
    async advance(ms = 0) {
      now += ms;
      for (let n = 0; n < 20; n++) {
        await tick();
        const due = [...timers].filter(([, t]) => t.at <= now);
        if (!due.length) return;
        for (const [id, t] of due) if (timers.delete(id)) t.fn();
      }
      throw Error('too many scheduled callbacks at one clock checkpoint');
    },
  };
};
const until = async (test, label) => {
  const end = Date.now() + 10_000;
  while (!test()) {
    if (Date.now() > end) throw Error(`recording timed out: ${label}`);
    await tick();
  }
};

try {
  const { RemoteConnector } = await remote('connector');
  const { RemoteStore } = await remote('state');
  const { RemoteCommandExecutor } = await remote('commands');
  const { RemoteCommandJournal } = await remote('command-journal');
  const { PlatformClient, parsePlatformError } = await remote('platform');
  const { publishableChange } = await remote('content');
  const { deferredResponse } = await import(file('apps/daemon/dist/daemon/admission.js'));
  const { ControlDatabase } = await import(file('apps/daemon/dist/daemon/persistence.js'));
  const { WebSocketServer } = await import(wsModuleUrl());
  const owner = {
    assertCurrent() {},
    assertOwnsPath(path) { assert(path === root || path.startsWith(root + '/')); return path; },
    watchPath: () => () => {},
    target: { kind: 'isolated', rootSet: [root], agentDir: process.env.FELAN_AGENT_DIR, principal: { uid: process.getuid?.() } },
  };
  const open = name => new ControlDatabase(owner, join(root, 'runtime', name));
  const settings = { installId: base.installId, share: 'on-request', projects: [] };
  const rawSettings = settings => JSON.stringify({ version: 1, settings });
  const emptySnapshot = { ...base.snapshot, history: { entries: [] } };
  const task = { id: 'T-ABC123', title: 'Projection check', status: 'pending', blockedBy: [], notes: 'original' };
  const secretStorage = { read: async () => secret };
  const tokenSource = (log = []) => ({ current: () => token, token: async () => token.token, cachedToken: () => token.token,
    onChange: () => () => {}, stop() {}, invalidate: () => log.push('invalidate') });
  const stub = () => ({ register: async () => {}, heartbeat: async () => {}, claim: async () => [], complete: async () => {},
    publish: async (_row, events) => events.at(-1)?.seq ?? 0, publishTasks: async () => {}, close: async () => {},
    realtime: { subscribeCommands: () => () => {}, sendText() {} } });
  function registryFor(rows, getTasks = () => undefined) {
    let observe;
    return { list: () => rows, binding: () => true, taskSnapshot: getTasks, processes: { list: () => [] },
      options: { store: { findSessionMetadata: id => rows.find(row => row.id === id) } },
      projection: id => ({ snapshot: () => ({ ...emptySnapshot, ...rows.find(row => row.id === id) }), skills: () => [], presentations: () => [] }),
      observe(fn) { observe = fn; return () => {}; }, emit(event) { observe(event); } };
  }
  const setup = (db, registry, clock, connect, extra = {}) => new RemoteConnector({ ...defaultOptions, owner, database: db, registry,
    connect, server: { hasRemoteRequest: () => false, submitRemote: async () => { throw Error('unexpected admission'); } }, secretStorage,
    clock, tokenSource: () => tokenSource(), ...extra });

  function quarantineCases() {
    const db = open('quarantine');
    try {
      const corrupt = [{ kind: 'settings', id: 'settings', raw: '{' }, { kind: 'session', id, raw: '{"version":1,"record":{"shared":true}}' },
        { kind: 'session', id: second, raw: JSON.stringify({ version: 1, record: { shared: true, origin: 'local', backfilled: false, unsharedPending: false, unknown: true } }) }];
      db.transaction(() => corrupt.forEach(r => db.putRecord(r.kind, r.id, r.raw)));
      const store = new RemoteStore(db);
      const replacement = store.settings();
      delete replacement.installId;
      const sessions = corrupt.slice(1).map(r => store.session(r.id) ?? null);
      const quarantined = db.records('quarantine').map(({ id, data }) => ({ id: id.slice(0, -37), data }));
      return { corrupt, replacement, sessions, remaining: store.sessions(), quarantined };
    } finally { db.close(); }
  }

  const errors = [[{ code: 'PT409', message: 'sequence_gap', details: '{"last_seq":"012"}' }, 409],
    [JSON.stringify({ code: 'PT426', message: 'unsupported_schema', details: { supported: [1, 2] } }), 426],
    [{ code: 'PT426', message: 'unsupported_schema', details: { supported: ['2'] } }, 426],
    [{ code: 'PT403', message: 'forbidden' }, 403], [{ code: 'PT410', message: 'session_deleted' }, 410],
    [{ code: 'PT403', message: 'host_revoked' }, 403], [{ code: '42501' }, 503], [{ code: '42501' }, 403],
    [{ code: 'PT409', message: 'conflict' }, 409, 'other'], [{ code: 'PT413', message: 'limit_exceeded' }, 413],
    [{ code: 'PT400', message: 'invalid_request' }, 400, 'other'], [{ code: '22P02' }, 409],
    [{ code: 'PGRST116' }, 406], [{ code: '22P02' }, 409, 'other'], ['not JSON', 429], [null, 401]].map(([body, status, operation = 'publish']) => {
      const { kind, message, lastSeq, supported, rateLimited, httpStatus } = parsePlatformError(body, status, operation);
      return { body, status, operation, expected: { kind, message, lastSeq: lastSeq ?? null, supported: supported ?? null, rateLimited, httpStatus: httpStatus ?? null } };
    });
  const fit = [{ unit: '🌍\n"\\ok', counts: [100_001, 70_000] }, { unit: 'ab', counts: [300_000, 300_000] }].map(({ unit, counts }) => {
    const change = { type: 'message.completed', message: { id: 'm', entryId: 'entry', role: 'assistant', content: counts.map(n => ({ type: 'text', text: unit.repeat(n) })), timestamp: 12 } };
    const result = publishableChange(change);
    return { unit, counts, sha256: hash(result), bytes: Buffer.byteLength(JSON.stringify(result)), sizes: result.message.content.map(c => Buffer.byteLength(c.text)) };
  });

  async function publications() {
    const db = open('publications');
    const clock = makeClock();
    let phase = 'start', tasks = [task];
    const rows = [base.row, { ...base.row, id: second, root: second, title: 'Other session' }];
    const registry = registryFor(rows, root => root === second ? tasks : undefined);
    const requests = [], refreshes = [], checks = [];
    const denied = {}, retry = { message: 'retry' }, invalid = { code: 'PT400', message: 'invalid_request' };
    const replies = { forbidden: { status: 403, body: denied }, retry: { status: 503, body: retry }, invalid: { status: 400, body: invalid }, success: { status: 200, body: null } };
    const connect = async () => ({ ...stub(), async publish(row, events) {
      const reply = row.session === id ? replies.forbidden : { status: 200, body: events.at(-1)?.seq ?? 4 };
      requests.push({ phase, op: 'publish_session_events', body: { p_session: row, p_events: events }, reply });
      if (reply.status !== 200) throw parsePlatformError(reply.body, reply.status);
      return reply.body;
    }, async publishTasks(session, tasks) {
      const reply = phase === 'exchange' ? replies.retry : phase === 'due' ? replies.invalid : replies.success;
      requests.push({ phase, op: 'publish_session_tasks', body: { p_session: session, p_tasks: tasks }, reply });
      if (reply.status !== 200) throw parsePlatformError(reply.body, reply.status);
    } });
    db.transaction(() => db.putRecord('settings', 'settings', rawSettings(settings)));
    const c = setup(db, registry, clock, connect, { remote: { share: 'all', projects: [] }, tokenSource: () => tokenSource(refreshes) });
    try {
      c.start();
      await until(() => c.status().state === 'connected', 'initial publication connection');
      await clock.advance();
      await until(() => c.status().state === 'offline', 'first 403');
      phase = 'exchange';
      await clock.advance(1000);
      await until(() => c.status().state === 'connected', 'connection after 403');
      await clock.advance();
      await until(() => c.status().message?.includes('Task details could not be published'), 'task retry');
      const check = () => checks.push({ phase, now: clock.now(), requests: requests.length,
        message: c.status().message, pending: c.status().pending });
      check();
      const emit = () => registry.emit({ v: 1, session: second, rev: 8, change: { type: 'tasks.updated' } });
      phase = 'early';
      emit(); await clock.advance(499); check();
      phase = 'due';
      emit(); await clock.advance(501);
      await until(() => c.status().message?.includes('Task details were rejected'), 'invalid details');
      check();
      phase = 'same';
      tasks = [{ ...task }]; emit(); await clock.advance(); check();
      phase = 'changed';
      tasks = [{ ...task, notes: 'changed' }]; emit(); await clock.advance(); check();
      assert.equal(requests.filter(r => r.phase === 'changed').length, 1);
      assert.deepEqual(refreshes, ['invalidate']);
      const published = db.records('session');
      const before = c.store.settings();
      await c.stop();
      const switched = [], switchDetails = [];
      const managed = setup(db, registry, clock, async () => ({ ...stub(), async publish(row, events) {
        switched.push({ row, events }); return 4;
      }, async publishTasks(session, tasks) { switchDetails.push({ p_session: session, p_tasks: tasks }); } }), { remote: { share: 'on-request', projects: [] } });
      try {
        managed.store.setSession(second, { ...managed.store.session(second), explicit: true, shared: true });
        const denied = await managed.configure({ action: 'share', share: 'all' }).catch(e => ({ code: e.code, message: e.message }));
        managed.start();
        await until(() => managed.status().state === 'connected', 'managed transition');
        const recordsBeforePublish = db.records('session');
        await clock.advance();
        return { rows, settings, task, requests, checks, refreshes, published, transition: {
          before, denied, recordsBeforePublish, switched, switchDetails, after: managed.store.settings(), records: db.records('session'),
        } };
      } finally { await managed.stop(); }
    } finally { await c.stop(); db.close(); }
  }

  async function projects() {
    const db = open('projects');
    const clock = makeClock();
    const blocked = Promise.withResolvers();
    const calls = [];
    const connector = setup(db, registryFor([]), clock, async () => ({ ...stub(), async register(registration) {
      calls.push(registration.projects);
      if (calls.length === 1) await blocked.promise;
    } }));
    try {
      connector.start();
      await until(() => calls.length === 1, 'registration started');
      const action = { action: 'open_project', path: join(root, 'project'), name: 'Concurrent project' };
      await connector.configure(action);
      const opened = connector.store.settings().projects[0];
      blocked.resolve();
      await until(() => connector.status().state === 'connected', 'stable registration');
      const repeated = await connector.configure({ ...action, name: 'ignored' });
      await until(() => calls.length === 3, 'existing project registration');
      const missing = await connector.configure({ ...action, path: join(root, 'missing') }).catch(e => ({ code: e.code, message: e.message }));
      await connector.configure({ action: 'close_project', id: opened.id });
      await until(() => calls.length === 4, 'project removal registered');
      return { opened, repeated: repeated.projects, missing, calls };
    } finally { blocked.resolve(); await connector.stop(); db.close(); }
  }

  async function commands() {
    const db = open('journal');
    const command = { id: base.command.id, requester: base.host.userId,
      command: { op: 'sessions.create', params: { project: 'p', sessionId: id, prompt: { text: 'Start here' } } }, expiresAt: initial + 600_000, claimedAt: initial };
    const project = { id: 'p', path: '/test/project', name: 'Test' };
    const capabilities = { operations: ['sessions.create', 'prompt'], interactionKinds: [], features: ['sessions.create.session-id'] };
    const journal = new RemoteCommandJournal(db);
    const entries = [];
    const adapter = { get: id => journal.get(id), write(e) { journal.write(e); entries.push(structuredClone(e)); }, forget: id => journal.forget(id) };
    let admissions, shared, retained, deferring;
    const run = () => new RemoteCommandExecutor({ journal: adapter, capabilities, hostIdentity: () => ({ kind: 'personal', userId: base.host.userId }),
      clock: { now: () => initial }, lookup: id => retained.has(id), projects: () => [project], isShared: () => true,
      markWebCreated: id => shared.push(id), async submit(request, remote) {
        admissions.push({ request, remote });
        if (remote.requireRetained && !retained.has(request.id)) return { v: 1, re: request.id, outcome: 'indeterminate', error: { code: 'indeterminate', message: 'Not retained.', retryable: false } };
        if (deferring && request.op === 'prompt') return deferredResponse({ v: 1, re: request.id, outcome: 'rejected', error: { code: 'busy', message: 'Deferred.', retryable: true } });
        return { v: 1, re: request.id, outcome: 'accepted', result: request.op === 'sessions.create' ? { sessionId: id } : {} };
      } }).execute(command);
    const scenario = async (name, entry, ids = [], defer = false) => {
      db.transaction(() => db.deleteRecord('command', command.id));
      if (entry) journal.write(entry);
      entries.length = 0; admissions = []; shared = []; retained = new Set(ids); deferring = defer;
      const outcome = await run();
      return { name, entry: entry ?? null, retained: ids, defer, outcome: outcome ?? null, admissions, shared, writes: entries.slice(), journal: journal.get(command.id) };
    };
    try {
      const fresh = await scenario('fresh');
      assert.equal(fresh.outcome.outcome, 'accepted');
      const [create, prompt, completed] = fresh.writes;
      const deferred = await scenario('defer prompt', null, [], true);
      return { command, project, capabilities, cases: [fresh, deferred,
        await scenario('create intent without retention', create), await scenario('create retained, prompt not started', create, [create.request.id]),
        await scenario('prompt intent without retention', prompt), await scenario('prompt retained', prompt, [prompt.request.id]),
        await scenario('resume deferred prompt', deferred.journal), await scenario('outcome before acknowledgement', completed)] };
    } finally { db.close(); }
  }

  async function realtime() {
    const server = http.createServer();
    const ws = new WebSocketServer({ server });
    const clock = makeClock();
    const trace = [], notices = [];
    let n = 0, socket, platform;
    ws.on('connection', peer => {
      socket = peer; const connection = ++n;
      peer.on('message', (raw, binary) => {
        if (binary) { trace.push({ n: connection, bytes: raw.toString('hex') }); return; }
        const [j, r, topic, op] = JSON.parse(String(raw));
        if (op === 'phx_join' || op === 'phx_leave') {
          trace.push({ n: connection, op, topic });
          peer.send(JSON.stringify([j, r, topic, 'phx_reply', { status: 'ok', response: {} }]));
        }
      });
    });
    try {
      await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
      const url = `http://127.0.0.1:${server.address().port}`;
      platform = await PlatformClient.connect({ ...tokenSource(), current: () => ({ ...token, supabase: { ...token.supabase, url } }) },
        { realtime: { clock, baseMs: 120_000, capMs: 120_000, random: () => 1 } });
      let joined = 0;
      platform.realtime.subscribeCommands(base.host.id, value => notices.push(value), () => joined++);
      await until(() => joined === 1, 'host join');
      const topic = `realtime:host:${base.host.id}`, event = 'command';
      const incoming = Buffer.concat([Buffer.from([4, topic.length, event.length, 0, 1]), Buffer.from(topic + event), Buffer.from(JSON.stringify({ id: base.command.id, op: 'cancel' }))]);
      socket.send(incoming);
      await until(() => notices.length === 1, 'binary command');
      let offset = 0;
      const inputs = ['hello 🌍 ', 'one ', 'two ', 'pending '].map(text => {
        const value = { v: 1, session: id, stream: { message: 'm', id: 's', kind: 'assistant', offset }, text };
        offset += Array.from(text).length;
        return value;
      });
      platform.realtime.sendText(inputs[0]);
      await until(() => trace.filter(r => r.bytes).length === 1, 'first text');
      await clock.advance(100);
      platform.realtime.sendText(inputs[1]);
      platform.realtime.sendText(inputs[2]);
      await clock.advance(149);
      const beforeWindow = trace.filter(r => r.bytes).length;
      await clock.advance(1);
      await until(() => trace.filter(r => r.bytes).length === 2, 'coalesced text');
      await clock.advance(50);
      platform.realtime.sendText(inputs[3]);
      socket.close(1012, 'restart');
      await until(() => joined === 2 && trace.some(r => r.n === 2 && r.topic === `realtime:session:${id}`), 'session rejoins');
      await clock.advance(200);
      await until(() => trace.filter(r => r.bytes).length === 3, 'queued text replays');
      await clock.advance(60_000);
      await until(() => trace.some(r => r.op === 'phx_leave' && r.topic === `realtime:session:${id}`), 'idle retires');
      await platform.close();
      platform = undefined;
      return { inputs, trace, beforeWindow, incoming: incoming.toString('hex'), notices };
    } finally {
      await platform?.close();
      for (const socket of ws.clients) socket.terminate();
      ws.close();
      if (server.listening) await new Promise(resolve => server.close(resolve));
    }
  }

  const oldRandom = Math.random;
  try {
    Math.random = () => 1;
    const output = { quarantine: quarantineCases(), errors, fit, publication: await publications(), projects: await projects(), commands: await commands(), realtime: await realtime() };
    writeFileSync(new URL('fixtures/gaps.json', import.meta.url), JSON.stringify(output, null, 2) + '\n');
    console.log(`Recorded ${errors.length} error bodies, ${output.publication.requests.length} publication calls, ${output.commands.cases.length} command cases, and ${output.realtime.trace.length} realtime frames.`);
  } finally { Math.random = oldRandom; }
} finally { rmSync(root, { force: true, recursive: true }); }

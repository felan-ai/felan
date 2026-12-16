import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { createServer } from 'node:http';
import { connect } from 'node:net';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { offlineEnvironment } from '../../tools/offline-environment.mjs';
import { account, answer, offer, route, token } from './fixture.mjs';

assert.equal(process.env.FELAN_COMPARE_SLOT, '8', 'Export FELAN_COMPARE_SLOT=8');
assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
const [mode, binary] = process.argv.slice(2);
assert(['record', 'check-original', 'check-rust', 'check-rust-config', 'record-flood', 'check-original-flood', 'check-rust-flood'].includes(mode), 'Usage: run.mjs record|check-original|check-rust|check-rust-config|record-flood|check-original-flood|check-rust-flood [daemon binary]');
if (mode.startsWith('check-rust')) assert(binary && existsSync(binary), 'Provide a built Rust daemon or compatible fixture executable');
const flood = mode.endsWith('-flood');
const recording = mode === 'record' || mode === 'record-flood';
const expectedPath = new URL(flood ? './flood-expected.json' : './expected.json', import.meta.url);
const captures = [];
let nextId = 0;
function requestId() {
  const time = Date.now().toString(16).padStart(12, '0');
  return `${time.slice(0, 8)}-${time.slice(8)}-7000-8000-${String(++nextId).padStart(12, '0')}`;
}

function lines(stream) {
  let pending = '';
  const waiting = new Map(), buffered = [];
  stream.setEncoding('utf8');
  stream.on('data', chunk => {
    pending += chunk;
    for (let n; (n = pending.indexOf('\n')) >= 0;) {
      const row = JSON.parse(pending.slice(0, n)); pending = pending.slice(n + 1);
      const key = row.re ?? 'launch';
      const resolve = waiting.get(key);
      if (resolve) { waiting.delete(key); resolve(row); } else buffered.push(row);
    }
  });
  return async key => {
    const index = buffered.findIndex(row => (row.re ?? 'launch') === key);
    if (index >= 0) return buffered.splice(index, 1)[0];
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { waiting.delete(key); reject(Error(`No response for ${key}`)); }, 20000);
      waiting.set(key, row => { clearTimeout(timer); resolve(row); });
    });
  };
}
function neutral(value) {
  if (Array.isArray(value)) return value.map(neutral);
  if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, key === 'timestamp' ? '<clock>' : neutral(item)]));
  return value;
}
async function capture(voice) {
  const root = mkdtempSync(join(realpathSync('/tmp'), 'felan-k58-slot8-'));
  const directory = join(root, 'rt'), agent = join(directory, 'agent');
  for (const dir of [agent, 'home', 'tmp', 'work', 'config', 'cache', 'data', 'run'].map(p => p.startsWith('/') ? p : join(root, p))) mkdirSync(dir, { recursive: true, mode: 0o700 });
  const http = [];
  const held = [];
  const allHeld = Promise.withResolvers();
  const firstHeld = Promise.withResolvers();
  const holdTimer = flood ? setTimeout(() => allHeld.reject(Error(`Only ${held.length} of 63 calls reached loopback`)), 20000) : undefined;
  allHeld.promise.catch(() => {});
  const server = createServer(async (req, res) => {
    try {
      let body = ''; for await (const chunk of req) body += chunk;
      if (req.url.startsWith('/backend/realtime/')) {
        assert.equal(req.headers.authorization, `Bearer ${token}`);
        assert.equal(req.headers['chatgpt-account-id'], account);
        const headers = Object.fromEntries(['content-type', 'originator', 'openai-alpha', 'x-provider'].map(key => [key, req.headers[key]]));
        http.push({ path: req.url, method: req.method, headers, body: JSON.parse(body) });
        const release = () => res.writeHead(201, { 'content-type': 'application/sdp' }).end('v=0\r\ns=synthetic answer\r\n');
        if (flood && held.length < 63) {
          held.push(release);
          firstHeld.resolve();
          if (held.length === 63) { clearTimeout(holdTimer); allHeld.resolve(); }
        } else release();
      } else {
        assert.equal(req.url, '/router');
        http.push({ path: req.url, method: req.method, body: neutral(JSON.parse(body)) });
        res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(answer));
      }
    } catch (error) { res.writeHead(500).end('Synthetic fixture rejected request'); server.fixtureError = error; }
  });
  let child, socket, stderr = '';
  try {
    server.listen(0, '127.0.0.1'); await once(server, 'listening');
    const origin = `http://127.0.0.1:${server.address().port}`;
    const host = join(agent, 'host.json');
    writeFileSync(host, JSON.stringify({ version: 1, services: [{ id: 'felan.runtime', major: 1, use: '@felan-ai/felan/providers/runtime' }, { id: 'felan.session-runtime', major: 1, use: '@felan-ai/felan/providers/session-runtime' }], extensions: [], policy: { dependencyInstalls: 'deny' } }));
    writeFileSync(join(agent, 'settings.json'), JSON.stringify({ cacheWarming: 'off', syntheticUnrelated: { keep: true } }));
    const target = { kind: 'isolated', directory, namespaceId: 'cli-' + createHash('sha256').update(directory).digest('hex').slice(0, 32), storeRoots: [directory] };
    const env = { ...offlineEnvironment(root), HOME: join(root, 'home'), FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent, TMPDIR: join(root, 'tmp'), XDG_CONFIG_HOME: join(root, 'config'), XDG_CACHE_HOME: join(root, 'cache'), XDG_DATA_HOME: join(root, 'data'), XDG_RUNTIME_DIR: join(root, 'run'), TZ: 'UTC', LANG: 'en_US.UTF-8', CI: '1', PI_OFFLINE: '1', FELAN_SKIP_VERSION_CHECK: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_DAEMON_FIXTURE_HOST_IO: '1', FELAN_COMPARE_SLOT: '8', FELAN_K58_ROOT: root, FELAN_K58_ORIGIN: origin, FELAN_K58_VOICE: voice };
    const original = !mode.startsWith('check-rust');
    child = spawn(original ? process.execPath : resolve(binary), [...(original ? ['--import', fileURLToPath(new URL('./original-hooks.mjs', import.meta.url)), fileURLToPath(new URL('../../../original/apps/felan/dist/daemon-host.js', import.meta.url))] : []), JSON.stringify(target), '--host-config', host], { cwd: join(root, 'work'), env, stdio: ['ignore', 'ignore', 'pipe', 'pipe'] });
    child.stderr.on('data', data => { stderr += data; });
    const done = once(child, 'close');
    const ready = await Promise.race([lines(child.stdio[3])('launch'), done.then(status => { throw Error(`Daemon exited ${JSON.stringify(status)} ${stderr}`); })]);
    assert.equal(ready.state, 'ready', JSON.stringify(ready));
    child.stdio[3].end(Buffer.from([1]));
    socket = connect(join(directory, 'runtime', 'ipc.sock')); await once(socket, 'connect');
    const receive = lines(socket);
    async function request(op, params, id = requestId()) {
      socket.write(JSON.stringify({ v: 1, id, op, params }) + '\n');
      return receive(id);
    }
    const hello = await request('hello', { clientVersion: '1.0.0', protocol: 1, kind: 'headless', interactionKinds: [], capabilities: [], target: { kind: 'isolated', runtimeDir: join(directory, 'runtime'), fixtureRoot: directory } });
    assert.equal(hello.outcome, 'accepted', JSON.stringify(hello));
    const cases = [{ name: `hello-${voice}`, operations: hello.result.operations.filter(op => op.startsWith('host.voice.')) }];
    async function sample(name, op, params, id) {
      const response = await request(op, params, id);
      assert.equal(response.outcome, name.includes('refused') ? 'rejected' : 'accepted', `${name}: ${JSON.stringify(response)}`);
      const result = { name, outcome: response.outcome };
      if (response.error) result.error = response.error;
      if (response.result) result.result = op === 'config.get' ? { ...(response.result.values?.voice === undefined ? {} : { voice: response.result.values.voice }), cacheWarming: response.result.values?.cacheWarming } : response.result;
      cases.push(result); return response;
    }
    if (flood) {
      const pending = [request('host.voice.connect', offer)];
      pending[0].catch(() => {});
      await Promise.race([firstHeld.promise, allHeld.promise]);
      await sample('flood-read-during-held-connect', 'config.get', { scope: 'global' });
      pending.push(...Array.from({ length: 62 }, () => request('host.voice.connect', offer)));
      const completedPromise = Promise.all(pending);
      completedPromise.catch(() => {});
      await allHeld.promise;
      const overflow = await Promise.all(Array.from({ length: 130 }, () => request('host.voice.connect', offer)));
      const response = overflow[0];
      for (const row of overflow) assert.deepEqual({ outcome: row.outcome, error: row.error }, { outcome: response.outcome, error: response.error });
      cases.push({ name: 'flood-overflow-held-connect', heldCalls: held.length, requests: overflow.length, outcome: response.outcome, error: response.error });
      const read = await request('config.get', { scope: 'global' });
      cases.push({ name: 'flood-overflow-held-read', outcome: read.outcome, error: read.error });
      for (const release of held) release();
      const completed = await completedPromise;
      const result = row => ({ outcome: row.outcome, ...(row.error ? { error: row.error } : {}), ...(row.result ? { result: row.result } : {}) });
      for (const row of completed) assert.deepEqual(result(row), result(completed[0]));
      cases.push({ name: 'flood-released-connects', responses: completed.length, response: result(completed[0]) });
      await sample('flood-connection-still-usable-read', 'config.get', { scope: 'global' });
      await sample('flood-connection-still-usable-connect', 'host.voice.connect', offer);
      cases.push({ name: 'flood-http-count', requests: http.length });
    } else if (voice === 'present') {
      await sample('scoped-project-voice-refused', 'config.set', { scope: 'project', values: { voice: { voice: 'cove' } } });
      await sample('saved-voice', 'config.set', { scope: 'global', values: { voice: { model: 'openai-codex/gpt-live-1.1-codex', key: 'ControlRight', voice: 'cove', language: 'bg', updates: 'after-you-speak' } } });
      await sample('read-saved-voice', 'config.get', { scope: 'global' });
      await sample('read-saved-project-voice', 'config.get', { scope: 'project' });
      cases.push({ name: 'persisted-settings-after-save', settings: JSON.parse(readFileSync(join(agent, 'settings.json'), 'utf8')) });
      await sample('replaced-voice', 'config.set', { scope: 'global', values: { voice: { voice: 'marin', updates: 'immediate' } } });
      await sample('read-replaced-voice', 'config.get', { scope: 'global' });
      cases.push({ name: 'persisted-settings-after-replace', settings: JSON.parse(readFileSync(join(agent, 'settings.json'), 'utf8')) });
      await sample('cleared-voice', 'config.set', { scope: 'global', values: { voice: {} } });
      await sample('read-cleared-voice', 'config.get', { scope: 'global' });
      cases.push({ name: 'persisted-settings-after-clear', settings: JSON.parse(readFileSync(join(agent, 'settings.json'), 'utf8')) });
      if (mode !== 'check-rust-config') {
        await sample('voice-models', 'host.voice.models', {});
        const connectId = requestId();
        await sample('connect', 'host.voice.connect', offer, connectId);
        await sample('connect-repeated-id', 'host.voice.connect', offer, connectId);
        const routeId = requestId();
        await sample('route', 'host.voice.route', route, routeId);
        await sample('route-repeated-id', 'host.voice.route', route, routeId);
        cases.push({ name: 'synthetic-http', requests: http });
        const dbPath = join(agent, 'daemon-control', 'control.sqlite');
        const db = new DatabaseSync(dbPath, { readOnly: true });
        try {
          const tables = db.prepare("SELECT name FROM sqlite_schema WHERE type='table'").all();
          const stored = [];
          for (const { name } of tables) for (const row of db.prepare(`SELECT * FROM "${name.replaceAll('"', '""')}"`).all()) if (JSON.stringify(row).includes(connectId) || JSON.stringify(row).includes(routeId)) stored.push(name);
          cases.push({ name: 'voice-not-durable', stored });
        } finally { db.close(); }
      }
    }
    if (server.fixtureError) throw server.fixtureError;
    socket.destroy(); socket = undefined;
    child.kill('SIGTERM');
    const status = await done; assert.equal(status[0], 0, stderr);
    child = undefined;
    for (const name of ['stderr.log', 'stdout.log']) {
      const path = join(directory, 'runtime', name);
      const log = existsSync(path) ? readFileSync(path, 'utf8') : '';
      assert(!log.includes(token) && !log.includes(account), `Credential escaped into ${name}`);
    }
    assert(!stderr.includes(token) && !stderr.includes(account), 'Credential escaped into stderr');
    return cases;
  } catch (error) {
    const path = join(directory, 'runtime', 'stderr.log');
    const diagnostic = existsSync(path) ? readFileSync(path, 'utf8').slice(-16384) : '';
    error.message += `\nDaemon stderr: ${stderr}\nRuntime diagnostic: ${diagnostic}`.replaceAll(token, '<synthetic credential>').replaceAll(account, '<synthetic account>');
    throw error;
  }
  finally {
    clearTimeout(holdTimer);
    socket?.destroy();
    if (child && child.exitCode === null && child.signalCode === null) { child.kill('SIGKILL'); await once(child, 'close'); }
    server.closeAllConnections(); await new Promise(resolve => server.close(resolve));
    rmSync(root, { recursive: true, force: true });
  }
}
for (const voice of mode === 'check-rust-config' || flood ? ['present'] : ['absent', 'present']) captures.push(...await capture(voice));
const selected = mode === 'check-rust-config' ? captures.filter(row => row.name !== 'hello-present') : captures;
const result = { originalCommit: readFileSync(new URL('../../ORIGINAL', import.meta.url), 'utf8').trim(), cases: selected };
const json = JSON.stringify(result, null, 2) + '\n';
assert(!json.includes(token) && !json.includes(account), 'Credential escaped capture');
if (recording) writeFileSync(expectedPath, json);
else {
  const expected = JSON.parse(readFileSync(expectedPath, 'utf8'));
  if (mode === 'check-rust-config') expected.cases = expected.cases.filter(row => selected.some(item => item.name === row.name));
  assert.deepEqual(result, expected);
}
console.log(`${mode}: ${selected.length} cases ${recording ? 'recorded' : 'matched'}`);

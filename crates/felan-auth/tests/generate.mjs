import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { once } from 'node:events';
import { mkdtemp, mkdir, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { syncBuiltinESMExports } from 'node:module';
import { Server } from 'node:net';
import { join } from 'node:path';

const group = process.env.FELAN_AUTH_FIXTURE_GROUP;
const groups = ['openai', 'device', 'other'];
assert.ok(!group || groups.includes(group));
const stdout = process.argv.includes('--stdout');
const tmp = await mkdtemp('/tmp/felan-auth-oracle-');
const bin = join(tmp, 'bin');
await mkdir(bin);
for (const name of ['claude', 'agy']) {
  await writeFile(join(bin, name), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
}
for (const name of Object.keys(process.env)) {
  if (name !== 'SystemRoot') delete process.env[name];
}
Object.assign(process.env, { HOME: tmp, TMPDIR: tmp, USERPROFILE: tmp, FELAN_AGENT_DIR: join(tmp, 'agent'), PI_CODING_AGENT_DIR: join(tmp, 'agent'), PATH: bin, PI_OFFLINE: '1', FELAN_DEPENDENCY_INSTALLS: 'deny' });
const epoch = 1700000000000;
const realNow = Date.now;
let random = [];
function randomBytes(length) {
  const bytes = Buffer.from(Array.from({ length }, (_, i) => (1 + random.length * 53 + i * 7) % 256));
  random.push([...bytes]);
  return bytes;
}
crypto.randomBytes = randomBytes;
Object.defineProperties(globalThis.crypto, {
  getRandomValues: { value(array) { new Uint8Array(array.buffer, array.byteOffset, array.byteLength).set(randomBytes(array.byteLength)); return array; } },
  randomUUID: { value() {
    const bytes = randomBytes(16);
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    const h = bytes.toString('hex');
    return `${h.slice(0,8)}-${h.slice(8,12)}-${h.slice(12,16)}-${h.slice(16,20)}-${h.slice(20)}`;
  } },
});
syncBuiltinESMExports();
const realFetch = globalThis.fetch;
new Request('https://fixture.invalid');
const nodeDispatcher = globalThis[Symbol.for('undici.globalDispatcher.1')];
let current, scheme, serverError;
const server = createServer(async (req, res) => {
  try {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const request = {
      method: req.method,
      url: `${scheme}//${req.headers.host}${req.url}`,
      headers: req.headers,
      body: chunks.length ? Buffer.concat(chunks).toString('utf8') : null,
    };
    const result = await current.spec.respond(request, current.requests.length);
    const response = Number.isInteger(result.status) && Object.hasOwn(result, 'json')
      ? { status: result.status, headers: result.headers ?? {}, body: JSON.stringify(result.json) }
      : { status: 200, headers: {}, body: JSON.stringify(result) };
    current.requests.push({ ...request, response });
    res.writeHead(response.status, { 'content-type': 'application/json', ...response.headers });
    res.end(response.body);
  } catch (error) {
    serverError = error;
    res.writeHead(500).end('{}');
  }
});
async function record() {
  assert.equal(process.version, 'v22.23.4');
  assert.ok(nodeDispatcher);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const origin = `http://127.0.0.1:${server.address().port}`;
  const listen = Server.prototype.listen;
  Server.prototype.listen = function (port, ...args) {
    return listen.call(this, port === 0 ? 43862 : port, ...args);
  };
  globalThis.fetch = (input, init) => realFetch(input, {
    ...init,
    dispatcher: { dispatch(options, handler) {
      const target = new URL(options.origin);
      scheme = target.protocol;
      return nodeDispatcher.dispatch({ ...options, origin, headers: { ...options.headers, host: target.host } }, handler);
    } },
  });
  const dist = '../../../original/packages/agent-core/node_modules/@earendil-works/';
  let AuthStorage, modules, piAi, piCodingAgent;
  try {
    ({ AuthStorage } = await import(`${dist}pi-coding-agent/dist/core/auth-storage.js`));
    ({ PI_AI_VERSION: piAi } = await import(`${dist}pi-ai/dist/utils/version.js`));
    ({ version: piCodingAgent } = await import(`${dist}pi-coding-agent/package.json`, { with: { type: 'json' } }).then(m => m.default));
    assert.equal(piAi, '1.10.0');
    assert.equal(piCodingAgent, piAi);
    modules = await Promise.all((group ? [group] : groups).map((name) => import(`./${name}.mjs`)));
  } catch (error) {
    if (error.code !== 'ERR_MODULE_NOT_FOUND' || !String(error.message).includes('node_modules')) throw error;
    console.error('Skipping auth oracle: built Pi 1.10.0 or a runtime dependency is missing.');
    return;
  }
  const cases = [];
  for (const spec of modules.flatMap((mod) => [...mod.default, ...(mod.failureCases ?? []).map(spec => ({ ...spec, expectFailure: true }))])) {
    const { provider, operation, credential, options = {} } = spec;
    const name=spec.name ?? `${provider} ${operation}`;
    current = { spec, requests: [] };
    const steps = [], events = [];
    random = [];
    const ac = AbortSignal.timeout(90_000);
    Date.now = () => epoch;
    let callbackReply;
    const interaction = {
      signal: ac,
      async prompt(raw) {
        const { signal, ...prompt } = raw;
        const answer = await spec.answer(prompt, events);
        steps.push({ prompt, answer });
        return answer;
      },
      notify(event) {
        events.push(event);
        steps.push({ event });
        if (!spec.callback || event.type !== 'auth_url') return;
        const callback = new URL(spec.callback(event));
        const authorization = new URL(event.url);
        const requested = new URL(authorization.searchParams.get('redirect_uri') ?? authorization.searchParams.get('callback_url'));
        assert.equal(callback.protocol, 'http:');
        assert.ok(['127.0.0.1','localhost','[::1]'].includes(callback.hostname));
        assert.equal(callback.origin, requested.origin);
        assert.equal(callback.pathname, requested.pathname);
        steps.push({ callback: callback.href });
        callbackReply = realFetch(callback, { redirect:'error', signal:ac }).then(async res=>{assert.equal(res.status,200);await res.text();});
        callbackReply.catch(()=>{});
      },
    };
    const opts = { ...options, getDeviceId: () => options.deviceId };
    Object.assign(process.env, options.env);
    let result, failure;
    try {
      result = operation === 'login' ? await spec.flow.login(interaction, opts) : await spec.flow.refresh(credential, ac);
    } catch (error) {
      if (!spec.expectFailure || serverError) throw new Error(`Recording ${name}: ${(serverError ?? error).message}`, { cause: serverError ?? error });
      failure = error.message;
    } finally { Date.now = realNow; for (const key of Object.keys(options.env ?? {})) delete process.env[key]; }
    await callbackReply;
    assert.equal(Boolean(failure), Boolean(spec.expectFailure), name);
    if (serverError) throw serverError;
    const folder = join(tmp, String(cases.length));
    await mkdir(folder, { mode: 0o700 });
    const file = join(folder, 'auth.json');
    const store = AuthStorage.create(file);
    if (credential) await store.modify(provider, async () => credential);
    if (!failure) await store.modify(provider, async () => result);
    cases.push({ name, provider, operation, credential, options, random, steps, failure, requests: current.requests, authJson: await readFile(file, 'utf8'), auth: failure ? undefined : await spec.flow.toAuth(result) });
  }
  const output = new URL('matrix.json', import.meta.url);
  if (!group) {
    const helpers = new Set(['callback-server.js', 'device-code.js', 'load.js', 'pkce.js', 'trusted-url.js']);
    const files = await readdir(new URL(`${dist}pi-ai/dist/auth/oauth/`, import.meta.url));
    const providers = files.filter(name => name.endsWith('.js') && !helpers.has(name))
      .map(name => name === 'openai-chatgpt.js' ? 'openai' : name.slice(0, -3));
    for (const provider of providers) {
      if (provider === 'google-ai-ultra') {
        assert.ok(!cases.some(c => c.provider === provider), 'Ultra is opt-in and not ported');
        continue;
      }
      for (const operation of ['login', 'refresh']) {
        assert.ok(cases.some(c => c.provider === provider && c.operation === operation && !c.failure), `Missing Pi case: ${provider} ${operation}`);
      }
    }
    const { recordKeys } = await import('./keys.mjs');
    const bytes = JSON.stringify({ piAi, piCodingAgent, epoch, cases, keys: await recordKeys() }, null, 2) + '\n';
    if (stdout) process.stdout.write(bytes);
    else await writeFile(output, bytes);
  }
  console.error(`Recorded ${cases.length} login and refresh cases, ${cases.reduce((n,c)=>n+c.requests.length,0)} provider requests.`);
}
try { await record(); }
finally {
  Date.now = realNow;
  globalThis.fetch = realFetch;
  server.closeAllConnections();
  if (server.listening) await new Promise(resolve => server.close(resolve));
  await rm(tmp, { recursive: true, force: true });
}

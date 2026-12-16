import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { offlineEnvironment } from '../../../migration/tools/offline-environment.mjs';

assert.equal(process.version, 'v22.23.4');
for (const name of Object.keys(process.env)) {
  if (/^(ANTHROPIC_|PI_|FELAN_|NODE_|.*_PROXY$)/i.test(name)) delete process.env[name];
}
const temp = await mkdtemp('/tmp/felan-anthropic-federation-');
const server = createServer();
const write = process.argv.includes('--write');
try {
  for (const [name, dir] of Object.entries({ HOME: 'home', PI_CODING_AGENT_DIR: 'pi', FELAN_AGENT_DIR: 'felan', TMPDIR: 'tmp' })) {
    process.env[name] = join(temp, dir);
    await mkdir(process.env[name]);
  }
  Object.assign(process.env, offlineEnvironment(temp), { PI_OFFLINE: '1' });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const origin = `http://127.0.0.1:${server.address().port}`;
  const fetch = globalThis.fetch;
  globalThis.fetch = (input, init) => {
    assert.equal(new URL(typeof input === 'string' || input instanceof URL ? input : input.url).origin, origin);
    return fetch(input, { ...init, redirect: 'error' });
  };
  const cases = await record(origin);
  const path = new URL('federation.json', import.meta.url);
  const bytes = JSON.stringify(cases, null, 2) + '\n';
  if (write) await writeFile(path, bytes);
  else assert.equal(await readFile(path, 'utf8'), bytes, 'federation recording changed');
  console.log(`Anthropic federation: ${cases.length} cases, ${cases.flatMap(c => c.turns).length} turns, ${cases.reduce((n, c) => n + c.tokenRequests.length + c.messageRequests.length, 0)} requests, ${cases.flatMap(c => c.turns.flatMap(t => t.events)).length} events.`);
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND') throw error;
  console.log('Skipping regeneration: Pi 1.10.0 or a runtime dependency is missing.');
} finally {
  server.closeAllConnections();
  await new Promise(resolve => server.close(resolve));
  await rm(temp, { recursive: true, force: true });
}

async function record(origin) {
  const pi = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/', import.meta.url);
  const load = path => import(new URL(path, pi));
  const [{ streamSimple }, { EventStream }, { PI_AI_VERSION }, { anthropicProvider }] = await Promise.all([
    load('api/anthropic-messages.js'), load('utils/event-stream.js'), load('utils/version.js'), load('providers/anthropic.js'),
  ]);
  assert.equal(PI_AI_VERSION, '1.10.0');
  const model = {
    id: 'claude-fixture', name: 'Claude fixture', api: 'anthropic-messages', provider: 'anthropic',
    baseUrl: '/proxy', reasoning: false, input: ['text'], maxTokens: 4096, contextWindow: 128000,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    compat: { supportsMessageThreads: false },
  };
  const context = { messages: [{ role: 'user', content: 'hello', timestamp: 1 }] };
  const identityPath = join(temp, 'projected-token');
  const env = {
    ANTHROPIC_FEDERATION_RULE_ID: 'fixture-rule', ANTHROPIC_ORGANIZATION_ID: 'fixture-org',
    ANTHROPIC_IDENTITY_TOKEN_FILE: '<identity>',
  };
  const scoped = { ...env, ANTHROPIC_SERVICE_ACCOUNT_ID: 'fixture-service-account', ANTHROPIC_WORKSPACE_ID: 'fixture-workspace' };
  const token = (access_token, expires_in = 3600) => json(200, { access_token, expires_in, token_type: 'Bearer' });
  const ok = {
    status: 200, headers: { 'content-type': 'text/event-stream' }, body: [
      { type: 'message_start', message: { id: 'msg_fixture', model: model.id, usage: { input_tokens: 4, output_tokens: 0 } } },
      { type: 'content_block_start', index: 0, content_block: { type: 'text', text: '' } },
      { type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text: 'Hi!' } },
      { type: 'content_block_stop', index: 0 },
      { type: 'message_delta', delta: { stop_reason: 'end_turn' }, usage: { output_tokens: 1 } },
      { type: 'message_stop' },
    ].map(e => `event: ${e.type}\ndata: ${JSON.stringify(e)}\n\n`).join(''),
  };
  const denied = json(401, { type: 'error', error: { type: 'authentication_error', message: 'denied' } });
  const cases = [
    { name: 'scoped grant stays cached until a Messages 401', env: scoped,
      tokens: [token('first'), token('after-401')], messages: [ok, ok, denied, ok],
      turns: [{}, { identity: 'cached-rotation' }, {}, { identity: 'forced-rotation' }] },
    { name: 'mandatory refresh reads the rotated file', env,
      tokens: [token('short-lived', 20), token('rotated')], messages: [ok, ok],
      turns: [{}, { identity: 'new-assertion', headers: { 'anthropic-beta': 'custom-beta, oauth-2025-04-20' } }] },
    { name: 'advisory refresh serves the old token', env,
      tokens: [token('advisory', 70), token('background')], messages: [ok, ok], turns: [{}, { identity: 'advisory-assertion' }] },
    { name: 'switching workspace drops the old cache', env: scoped,
      tokens: [token('workspace-one'), token('workspace-two')], messages: [ok, ok],
      turns: [{}, { env: { ...scoped, ANTHROPIC_WORKSPACE_ID: 'other-workspace' } }] },
    { name: 'resolved explicit key and request bearer suppress exchange', env,
      tokens: [], messages: [ok, ok], turns: [{ apiKey: 'fixture-key' }, { headers: { Authorization: 'Bearer fixture-header' } }] },
    { name: 'only the native provider with all required settings federates', env,
      tokens: [], messages: [], turns: [{ env: { ...env, ANTHROPIC_ORGANIZATION_ID: '' } }, { provider: 'alias' }] },
    { name: 'token endpoint rejects the assertion without echoing it', env,
      tokens: [json(401, { error: 'invalid_grant', assertion: 'do-not-echo' }, { 'request-id': 'token-fixture-id' })], messages: [], turns: [{}] },
    { name: 'token endpoint must return a bearer', env,
      tokens: [json(200, { access_token: 'do-not-echo', token_type: 'MAC', expires_in: 300 })], messages: [], turns: [{}] },
    { name: 'empty projected identity token is rejected before exchange', env,
      tokens: [], messages: [], turns: [{ identity: '  \n' }] },
  ];
  let active, turn;
  const push = EventStream.prototype.push;
  EventStream.prototype.push = function (event) {
    if (turn) turn.events.push(structuredClone(event));
    return push.call(this, event);
  };
  let captureChanged;
  server.on('request', async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    assert.equal(req.headers.host, new URL(origin).host);
    const isToken = req.url === '/proxy/v1/oauth/token';
    assert.ok(isToken || req.url === '/proxy/v1/messages?beta=true');
    const requests = isToken ? active.tokenRequests : active.messageRequests;
    const responses = isToken ? active.tokens : active.messages;
    const names = isToken
      ? ['anthropic-beta', 'authorization', 'content-type', 'user-agent', 'x-api-key']
      : ['anthropic-beta', 'anthropic-version', 'anthropic-workspace-id', 'authorization', 'content-type', 'x-api-key', 'x-app'];
    const headers = Object.fromEntries(names.filter(name => req.headers[name] !== undefined).map(name => [name, req.headers[name]]));
    const script = responses[requests.length];
    assert.ok(script, `Unexpected request in ${active.name}: ${req.url}`);
    requests.push({ method: req.method, path: req.url, headers, body: Buffer.concat(chunks).toString('utf8') });
    res.writeHead(script.status, script.headers);
    res.end(script.body);
    captureChanged?.();
  });
  const resolver = anthropicProvider().auth.apiKey.resolve;
  try {
    for (const c of cases) {
      active = c;
      Object.assign(c, { model, context, tokenRequests: [], messageRequests: [] });
      await writeFile(identityPath, ' \nprojected-assertion\n');
      // A fresh fetch function resets Pi's single cached federation client between cases.
      const fetch = (...args) => globalThis.fetch(...args);
      for (const t of c.turns) {
        turn = t;
        turn.events = [];
        if (t.identity !== undefined) await writeFile(identityPath, t.identity);
        const vars = { ...(t.env ?? c.env), ANTHROPIC_IDENTITY_TOKEN_FILE: identityPath };
        const resolved = await resolver({ ctx: { env: name => vars[name] }, signal: new AbortController().signal });
        const selected = resolved?.env ?? vars;
        try {
          t.final = await streamSimple({ ...model, baseUrl: origin + model.baseUrl, provider: t.provider ?? model.provider }, context, {
            env: selected, fetch, apiKey: t.apiKey, headers: t.headers, cacheRetention: 'none',
          }).result();
        } catch (error) {
          t.thrown = error.message;
        }
        normalize(t.final);
        for (const e of t.events) normalize(e.partial ?? e.message ?? e.error);
      }
      if (c.name === 'advisory refresh serves the old token' && c.tokenRequests.length < c.tokens.length) {
        await new Promise((resolve, reject) => {
          const limit = setTimeout(() => reject(Error('Advisory exchange did not start')), 5000);
          captureChanged = () => {
            if (c.tokenRequests.length === c.tokens.length) {
              clearTimeout(limit);
              resolve();
            }
          };
        });
        captureChanged = undefined;
      }
      assert.equal(c.tokenRequests.length, c.tokens.length, c.name);
      assert.equal(c.messageRequests.length, c.messages.length, c.name);
    }
  } finally {
    EventStream.prototype.push = push;
  }
  return cases;
}

function json(status, body, headers = {}) {
  return { status, headers: { 'content-type': 'application/json', ...headers }, body: JSON.stringify(body) };
}

function normalize(m) {
  if (!m) return;
  assert.ok(m.timestamp > 0);
  m.timestamp = 0;
  if (m.durationMs !== undefined) m.durationMs = 0;
  if (m.errorMessage) m.errorMessage = m.errorMessage.replace(join(temp, 'projected-token'), '<identity>');
}

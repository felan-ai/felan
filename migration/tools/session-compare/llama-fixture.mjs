import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

const port = 39180;
const origin = `http://127.0.0.1:${port}`;
const key = 'synthetic-llama-fixture-key';
const environmentKey = 'synthetic-llama-environment-key';

export function llamaFixture(i, { stored, credential = true, envKey = false, replies = [] }, requests) {
  const pending = replies.slice();
  const resolvedKey = credential ? key : envKey ? environmentKey : 'local';
  return {
    port,
    seed(credentials) {
      i.env.LLAMA_BASE_URL = origin;
      i.env.FELAN_DAEMON_FIXTURE_LLAMA = origin;
      if (envKey) i.env.LLAMA_API_KEY = environmentKey;
      if (credential) credentials['llama.cpp'] = { type: 'api_key', key, env: { LLAMA_BASE_URL: origin } };
      if (!stored) return;
      const models = stored.map(model => ({ ...model, provider: 'llama.cpp', baseUrl: `${origin}/v1` }));
      writeFileSync(join(i.agent, 'models-store.json'), JSON.stringify({ 'llama.cpp': { models, checkedAt: 1 } }), { mode: 0o600, flag: 'wx' });
    },
    checkInference(req) {
      assert.equal(req.headers.authorization, `Bearer ${resolvedKey}`);
    },
    async serve(req, res) {
      if (!/^\/(?:models|props)(?:[/?]|$)/u.test(req.url)) return false;
      const reply = pending.shift();
      assert(reply, `Unexpected router request ${req.method} ${req.url}`);
      assert.equal(req.method, reply.method ?? 'GET');
      assert.equal(req.url, reply.path);
      assert.equal(req.headers.authorization, `Bearer ${resolvedKey}`);
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const body = Buffer.concat(chunks).toString('utf8');
      assert.equal(body, reply.request === undefined ? '' : JSON.stringify(reply.request));
      const headers = Object.fromEntries(['accept', 'content-type'].filter(name => req.headers[name]).map(name => [name, req.headers[name]]));
      requests.push({ method: req.method, path: req.url, headers, body });
      res.writeHead(reply.status ?? 200, { 'content-type': 'application/json' });
      res.end(JSON.stringify(reply.body));
      return true;
    },
    verify() {
      assert.equal(pending.length, 0, `Unused router replies: ${pending.map(reply => reply.path).join(', ')}`);
    },
  };
}

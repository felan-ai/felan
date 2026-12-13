import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

const port = 39180;
const origin = `http://127.0.0.1:${port}`;
const key = 'synthetic-llama-fixture-key';
const environmentKey = 'synthetic-llama-environment-key';

function isModelProps({ method = 'GET', path }) {
  return method === 'GET' && /^\/props\?model=[^&]+&autoload=false$/u.test(path);
}

function replyGroups(replies) {
  const groups = [];
  for (const reply of replies) {
    const group = groups.at(-1);
    // Pi fetches properties for different models concurrently during one refresh.
    if (isModelProps(reply) && group?.every(slot => isModelProps(slot.reply) && slot.reply.path !== reply.path)) {
      group.push({ reply });
    } else {
      groups.push([{ reply }]);
    }
  }
  return groups;
}

export function llamaFixture(i, { stored, credential = true, envKey = false, replies = [] }, requests) {
  const pending = replyGroups(replies);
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
      const group = pending[0];
      const slot = group?.find(({ reply, started }) => !started && req.method === (reply.method ?? 'GET') && req.url === reply.path);
      assert(slot, `Unexpected router request ${req.method} ${req.url}`);
      const { reply } = slot;
      assert.equal(req.headers.authorization, `Bearer ${resolvedKey}`);
      slot.started = true;
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const body = Buffer.concat(chunks).toString('utf8');
      assert.equal(body, reply.request === undefined ? '' : JSON.stringify(reply.request));
      const headers = Object.fromEntries(['accept', 'content-type'].filter(name => req.headers[name]).map(name => [name, req.headers[name]]));
      slot.request = { method: req.method, path: req.url, headers, body };
      if (group.every(slot => slot.request)) {
        pending.shift();
        requests.push(...group.map(slot => slot.request));
      }
      res.writeHead(reply.status ?? 200, { 'content-type': 'application/json' });
      res.end(JSON.stringify(reply.body));
      return true;
    },
    verify() {
      const remaining = pending.flat().filter(slot => !slot.request).map(slot => slot.reply.path);
      assert.equal(remaining.length, 0, `Unused router replies: ${remaining.join(', ')}`);
    },
  };
}

import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { setTimeout as sleep } from 'node:timers/promises';

export const mcpOrigin = 'http://127.0.0.1:41082';
const redirectUri = 'http://127.0.0.1:41083/callback';
const clientId = 'mcp-fixture';
const token = 'loopback-fixture-token';
export const mcpConfig = kind => ({ mcpServers: { docs: {
  url: `${mcpOrigin}/mcp`, auth: 'oauth', httpTransport: 'streamable-http',
  ...(['oauth', 'oauth-denied', 'no-console'].includes(kind) ? { oauth: { clientId, redirectUri } } : {}),
} } });

export function fixtureSecretStorageSource(source) {
  const real = "    const { AsyncEntry } = await import('@napi-rs/keyring');\n    return new AsyncEntry(service, account);";
  assert.equal(source.split(real).length, 2, 'Unknown credential storage build. Refusing to start.');
  return `import { readFile as readSecretFile, writeFile as writeSecretFile, rm as removeSecretFile } from 'node:fs/promises';
import { join as joinSecretPath } from 'node:path';
const fixtureSecrets = new Map();
` + source.replace(real, `    if (process.env.FELAN_DAEMON_FIXTURE_HOST_IO !== '1') {
${real}
    }
    if (service === 'felan.remote' && account === 'pat' && process.env.FELAN_DAEMON_FIXTURE_REMOTE_SECRET === '1') {
      const file = joinSecretPath(process.env.FELAN_AGENT_DIR, 'fixture-remote-credential');
      return {
        getPassword: signal => readSecretFile(file, { encoding: 'utf8', signal }).catch(error => {
          if (error.code !== 'ENOENT') throw error;
        }),
        setPassword: (value, signal) => writeSecretFile(file, value, { mode: 0o600, signal }),
        deleteCredential: async signal => { signal?.throwIfAborted(); await removeSecretFile(file, { force: true }); },
      };
    }
    const key = JSON.stringify([service, account]);
    return {
      getPassword: async signal => { signal?.throwIfAborted(); return fixtureSecrets.get(key); },
      setPassword: async (value, signal) => { signal?.throwIfAborted(); fixtureSecrets.set(key, value); },
      deleteCredential: async signal => { signal?.throwIfAborted(); fixtureSecrets.delete(key); },
    };`);
}

export async function followMcpAuthorization(markdown, kind) {
  const match = /^\[Open the authorization page\]\(([^()]+)\)$/.exec(markdown);
  assert(match, 'Expected one authorization link');
  const url = new URL(match[1]);
  assert(url.origin === mcpOrigin && url.pathname === '/authorize', 'Refusing a non-fixture authorization link');
  const reply = await fetch(url, { redirect: 'manual', signal: AbortSignal.timeout(2000) });
  assert.equal(reply.status, 302);
  const callback = new URL(reply.headers.get('location'));
  assert(`${callback.origin}${callback.pathname}` === redirectUri, 'Refusing a non-fixture callback');
  const completed = await fetch(callback, { redirect: 'error', signal: AbortSignal.timeout(2000) });
  if (kind === 'oauth-denied') {
    assert.equal(completed.status, 400);
    assert.equal(await completed.text(), 'OAuth authorization failed (access_denied). You can close this window.');
    return;
  }
  assert.equal(completed.status, 200);
  assert.equal(await completed.text(), 'OAuth authentication completed. You can close this window.');
}

export async function mcpFixture(kind, runs = 1, waitForDiscovery) {
  assert(['tools', 'failed', 'oauth', 'oauth-denied', 'no-console'].includes(kind), 'Unknown MCP fixture');
  const requests = [], errors = [];
  let challenge, exchanged = false;
  const json = (res, body) => res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(body));
  const server = createServer(async (req, res) => {
    try {
      const url = new URL(req.url, mcpOrigin);
      assert.notEqual(kind, 'no-console', 'Authorization must not contact the server without an eligible console');
      if (['oauth', 'oauth-denied'].includes(kind) && req.method === 'GET') {
        switch (url.pathname) {
          case '/.well-known/oauth-protected-resource/mcp':
            return json(res, { resource: `${mcpOrigin}/mcp`, authorization_servers: [mcpOrigin] });
          case '/.well-known/oauth-authorization-server':
            if (waitForDiscovery) await waitForDiscovery(res);
            if (res.destroyed) return;
            return json(res, { issuer: mcpOrigin, authorization_endpoint: `${mcpOrigin}/authorize`, token_endpoint: `${mcpOrigin}/token`, response_types_supported: ['code'], code_challenge_methods_supported: ['S256'] });
          case '/authorize': {
            assert.equal(url.searchParams.get('redirect_uri'), redirectUri);
            assert.equal(url.searchParams.get('client_id'), clientId);
            assert.equal(url.searchParams.get('code_challenge_method'), 'S256');
            assert.match(url.searchParams.get('state'), /^[\w-]{32,256}$/);
            challenge = url.searchParams.get('code_challenge');
            const callback = new URL(redirectUri);
            callback.searchParams.set('state', url.searchParams.get('state'));
            if (kind === 'oauth-denied') {
              // The denial arrives after the daemon's 25 ms projection interval, as a token exchange does.
              await sleep(100);
              callback.searchParams.set('error', 'access_denied');
              callback.searchParams.set('error_description', 'The user declined the request.');
            } else callback.searchParams.set('code', 'loopback-code');
            return res.writeHead(302, { location: callback.href }).end();
          }
        }
      }
      if (req.method !== 'POST' || !['/mcp', '/token'].includes(url.pathname)) return res.writeHead(404).end();
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const body = Buffer.concat(chunks).toString();
      if (kind === 'oauth' && url.pathname === '/token') {
        const form = new URLSearchParams(body);
        assert.equal(form.get('grant_type'), 'authorization_code');
        assert.equal(form.get('code'), 'loopback-code');
        assert.equal(form.get('client_id'), clientId);
        assert.equal(form.get('redirect_uri'), redirectUri);
        assert.equal(createHash('sha256').update(form.get('code_verifier')).digest('base64url'), challenge);
        await sleep(100);
        exchanged = true;
        return json(res, { access_token: token, token_type: 'Bearer' });
      }
      if (kind === 'oauth' && req.headers.authorization !== `Bearer ${token}`) return res.writeHead(401).end();
      const request = JSON.parse(body);
      requests.push(request.method);
      if (kind === 'failed') {
        await sleep(100);
        return res.writeHead(500, { 'content-type': 'application/json' }).end(JSON.stringify({ message: 'Fixture refused initialization.' }));
      }
      if (request.method === 'notifications/initialized') return res.writeHead(202).end();
      let result;
      switch (request.method) {
        case 'initialize':
          result = { protocolVersion: request.params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: 'Fixture', version: '1' } };
          break;
        case 'tools/list':
          // Slower than the daemon's 25 ms projection interval, so frame order does not depend on it.
          await sleep(100);
          result = { tools: [{ name: 'find_docs', description: 'Find fixture documentation', inputSchema: { type: 'object', properties: { query: { type: 'string' } }, required: ['query'] } }] };
          break;
        case 'tools/call':
          assert.deepEqual(request.params.name, 'find_docs');
          assert.deepEqual(request.params.arguments, { query: 'bicycle' });
          await sleep(100);
          result = { content: [{ type: 'text', text: 'A violet bicycle.' }] };
          break;
        default:
          assert.fail(`Unexpected MCP method ${request.method}`);
      }
      res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ jsonrpc: '2.0', id: request.id, result }));
    } catch (error) {
      errors.push(error);
      res.writeHead(500).end();
    }
  });
  const origin = new URL(mcpOrigin);
  server.listen(Number(origin.port), origin.hostname);
  await once(server, 'listening');
  return {
    verify() {
      assert.deepEqual(errors, []);
      const handshake = ['initialize', 'notifications/initialized', 'tools/list'];
      const expected = { failed: ['initialize'], tools: [...handshake, 'tools/call'], oauth: handshake, 'oauth-denied': [], 'no-console': [] };
      if (runs === 1) assert.deepEqual(requests, expected[kind]);
      else assert.deepEqual(requests.sort(), Array.from({ length: runs }, () => expected[kind]).flat().sort());
      assert.equal(exchanged, kind === 'oauth');
    },
    close() {
      server.close();
      server.closeAllConnections();
    },
  };
}

import { strict as assert } from 'node:assert';
import { once } from 'node:events';
import { readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';

assert.equal(process.versions.node, '22.23.4');
const sdk = new URL('../../../original/packages/ext-mcp/node_modules/@modelcontextprotocol/client/dist/index.mjs', import.meta.url);
const { StreamableHTTPClientTransport } = await import(sdk);
const selectedHeaders = ['accept', 'authorization', 'content-type', 'x-fixture-secret'];

async function listen(handler) {
  const server = createServer(handler);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return server;
}

async function close(server) {
  server.closeAllConnections();
  await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
}

async function capture(req) {
  let body = '';
  for await (const chunk of req) body += chunk;
  const headers = {};
  for (const header of selectedHeaders) if (req.headers[header] !== undefined) headers[header] = req.headers[header];
  return { method: req.method, path: req.url, headers, body };
}

async function collect(status) {
  const requests = { source: [], target: [] };
  const target = await listen(async (req, res) => {
    requests.target.push(await capture(req));
    res.writeHead(202).end();
  });
  let source;
  let transport;
  try {
    const destination = `http://127.0.0.1:${target.address().port}/redirect-target`;
    source = await listen(async (req, res) => {
      requests.source.push(await capture(req));
      res.writeHead(status, { location: destination }).end();
    });
    const origin = `http://127.0.0.1:${source.address().port}`;
    assert.notEqual(new URL(destination).origin, origin);
    transport = new StreamableHTTPClientTransport(new URL(`${origin}/mcp`), {
      requestInit: { headers: { authorization: 'Bearer fixture-token', 'x-fixture-secret': 'fixture-secret' } },
    });
    await transport.start();
    let rejected = false;
    try {
      await transport.send({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'fixture', arguments: { secret: 'fixture-body' } } });
    } catch {
      rejected = true;
    }
    assert(rejected, `The SDK accepted redirect ${status}`);
    assert.equal(requests.source.length, 1);
    assert.equal(requests.target.length, 0, `The SDK followed redirect ${status}`);
    return { name: `cross-origin-${status}`, status, rejected, requests };
  } finally {
    await transport?.close();
    if (source) await close(source);
    await close(target);
  }
}

const cases = [];
for (const status of [301, 302, 303, 307, 308]) cases.push(await collect(status));
const file = new URL('fixtures/redirects.json', import.meta.url);
const bytes = JSON.stringify(cases, null, 2) + '\n';
if (process.argv.includes('--write')) await writeFile(file, bytes, { flag: 'wx' });
else assert.equal(await readFile(file, 'utf8'), bytes, 'Cross-origin redirect recording changed');
console.log(`${process.argv.includes('--write') ? 'Recorded' : 'Checked'} ${cases.length} cross-origin redirect cases.`);

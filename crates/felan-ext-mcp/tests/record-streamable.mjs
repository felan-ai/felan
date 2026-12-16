import { strict as assert } from 'node:assert';
import { once } from 'node:events';
import { readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';

assert.equal(process.versions.node.split('.')[0], '22');
const module = new URL('../../../original/packages/ext-mcp/dist/manager.js', import.meta.url);
const { McpManager } = await import(module).catch((error) => {
  if (error.code !== 'ERR_MODULE_NOT_FOUND' || !error.message.includes('/dist/')) throw error;
  console.log('SKIP: the built ext-mcp package or an SDK dependency is missing.');
  process.exit(0);
});

const path = '/mcp?fixture=1';
const headers = ['accept', 'authorization', 'content-type', 'mcp-protocol-version', 'mcp-session-id', 'last-event-id'];
const tool = (name) => ({ name, inputSchema: { type: 'object' } });
const result = { content: [{ type: 'text', text: 'fixture result' }] };
const message = (method, params) => ({ jsonrpc: '2.0', method, ...(params ? { params } : {}) });
const reply = (id, result) => ({ jsonrpc: '2.0', id, result });
const event = (value, id) => `${id === undefined ? '' : `id: ${id}\n`}data: ${JSON.stringify(value)}\n\n`;
const notifications = [
  message('notifications/tools/list_changed'),
  message('notifications/resources/list_changed'),
  message('notifications/resources/updated', { uri: 'fixture://updated' }),
  message('notifications/prompts/list_changed'),
  message('notifications/message', { level: 'info', data: 'fixture log' }),
  message('notifications/progress', { progressToken: 'unknown', progress: 1 }),
];

async function collect(name) {
  const realTimeout = globalThis.setTimeout;
  const realClear = globalThis.clearTimeout;
  const delays = [];
  const requests = { POST: [], GET: [] };
  const calls = [];
  const pending = new Map();
  const seen = new Map();
  const signal = (key, value = true) => {
    seen.set(key, value);
    pending.get(key)?.(value);
  };
  const wait = (key) => {
    if (seen.has(key)) return seen.get(key);
    return new Promise((resolve) => pending.set(key, resolve));
  };
  const scheduled = new Set();
  const watchdog = realTimeout(() => { throw Error(`${name} stalled. Saw ${[...seen.keys()]}`); }, 10000);
  globalThis.setTimeout = (run, delay, ...args) => {
    if (!new Error().stack.includes('._scheduleReconnection')) return realTimeout(run, delay, ...args);
    const timer = { run };
    scheduled.add(timer);
    delays.push(delay);
    signal(`delay:${delays.length}`, timer);
    return timer;
  };
  globalThis.clearTimeout = (timer) => {
    if (!scheduled.delete(timer)) realClear(timer);
  };
  const advance = async (count) => {
    const timer = await wait(`delay:${count}`);
    assert(scheduled.delete(timer));
    timer.run();
  };
  let handshake = 0;
  let latestTool = 'original';
  let interrupted;
  let interruptedId;
  const server = createServer(async (req, res) => {
    const { method, url } = req;
    assert.equal(url, path);
    let body = '';
    for await (const chunk of req) body += chunk;
    const request = body ? JSON.parse(body) : undefined;
    const trace = { method, path: url, headers: {}, body: request ?? null };
    for (const header of headers) if (req.headers[header] !== undefined) trace.headers[header] = req.headers[header];
    requests[method].push(trace);
    const send = (status, value) => res.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(value));
    const stream = () => {
      res.writeHead(200, { 'content-type': 'text/event-stream' });
      res.flushHeaders();
    };
    if (method === 'GET') {
      const count = requests.GET.length;
      if (name === 'get-405' || name === 'resume' && count === 1 || name === 'expired' && handshake === 2) {
        res.writeHead(405).end();
      } else if (count === 2) {
        res.writeHead(503).end();
      } else if (name === 'resume') {
        stream();
        res.end(event(reply(interruptedId, result)));
      } else {
        stream();
        res.once('close', () => signal(`closed:${count}`));
      }
      signal(`get:${count}`, res);
    } else if (request.method === 'initialize') {
      res.setHeader('mcp-session-id', `session-${++handshake}`);
      send(200, reply(request.id, { protocolVersion: request.params.protocolVersion, capabilities: { tools: { listChanged: true }, resources: { listChanged: true }, prompts: { listChanged: true }, logging: {} }, serverInfo: { name: 'Fixture', version: '1' } }));
    } else if (request.method === 'notifications/initialized') {
      res.writeHead(202).end();
      signal(request.method);
    } else if (request.method === 'tools/list') {
      send(200, reply(request.id, { tools: [tool(latestTool)] }));
    } else if (request.method === 'tools/call') {
      signal('tool-called');
      if (name === 'resume') {
        interrupted = res;
        interruptedId = request.id;
        stream();
        res.write(`retry: 37\n\nid: post-1\ndata:\n\n${event({ ...message('ping'), id: 'priming-ping' })}`);
      } else if (name === 'expired') {
        res.writeHead(404).end('session expired');
      } else if (name === 'get-result') {
        res.writeHead(202).end();
        const get = await wait('get:1');
        get.write(event(reply(request.id, result), 'tool-result'));
      } else {
        send(200, reply(request.id, result));
      }
    } else {
      signal(`reply:${request.id}`);
      if (request.id === 'ping') await wait('tool-called');
      res.writeHead(202).end();
      if (request.id === 'priming-ping') interrupted.destroy();
    }
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const base = `http://127.0.0.1:${server.address().port}`;
  const controller = new AbortController();
  const manager = new McpManager([{ name: 'docs', url: base + path, transport: 'streamable-http' }], {
    providerFor: async () => ({
      clientInformation: async () => undefined,
      tokens: async () => ({ access_token: 'fixture-token', token_type: 'Bearer' }),
    }),
  }, controller.signal, undefined, (input, init) => {
    assert.equal(new URL(input).origin, base);
    return fetch(input, { ...init, redirect: 'error' });
  });
  const invoke = async (op, promise) => {
    try {
      const value = await promise;
      calls.push({ op, value });
    } catch (error) {
      calls.push({ op, error: error.message });
    }
  };
  const status = () => calls.push({ op: 'status', value: manager.statuses() });
  const list = () => invoke('list', manager.listTools('docs'));
  const call = () => invoke('call', manager.callTool('docs', 'original', {}));
  try {
    await list();
    assert(!calls[0].error, JSON.stringify(calls[0]));
    const background = await wait('get:1');
    status();
    if (name === 'resume') {
      const calling = call();
      await advance(1);
      await advance(2);
      await calling;
      status();
    } else if (name === 'server-stream') {
      latestTool = 'changed';
      background.write(notifications.map((m) => event(m)).join(''));
      for (const method of ['sampling/createMessage', 'elicitation/create', 'ping']) {
        background.write(event({ ...message(method), id: method }));
        await wait(`reply:${method}`);
      }
      await list();
      status();
      await call();
      background.end(event(message('notifications/tools/list_changed'), 'get-1'));
      await advance(1);
      await advance(2);
      await wait('get:3');
    } else if (name === 'expired') {
      await call();
      await wait('closed:1');
      status();
      await list();
      await wait('get:2');
      status();
    } else {
      await call();
    }
    if (name === 'server-stream') {
      await manager.closeServer('docs');
      await wait('closed:3');
      status();
    }
    controller.abort();
    await manager.close();
    status();
    assert.equal(scheduled.size, 0);
    return { name, requests, delays, calls };
  } finally {
    realClear(watchdog);
    globalThis.setTimeout = realTimeout;
    globalThis.clearTimeout = realClear;
    controller.abort();
    await manager.close();
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  }
}

const cases = [];
for (const name of ['resume', 'server-stream', 'get-405', 'expired', 'get-result']) cases.push(await collect(name));
const file = new URL('fixtures/streamable.json', import.meta.url);
const bytes = JSON.stringify(cases, null, 2) + '\n';
if (process.argv.includes('--write')) await writeFile(file, bytes, { flag: 'wx' });
else assert.equal(await readFile(file, 'utf8'), bytes, 'Streamable HTTP recording changed');
console.log(`${process.argv.includes('--write') ? 'Recorded' : 'Checked'} ${cases.length} Streamable HTTP cases.`);

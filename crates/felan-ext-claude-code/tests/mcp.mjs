import assert from 'node:assert/strict';
import { readFile, writeFile, stat } from 'node:fs/promises';
import { once } from 'node:events';
import { createConnection } from 'node:net';
import { createInterface } from 'node:readline';
import { startToolBridge } from '../../../original/packages/ext-claude-code/dist/cli/tool-bridge.js';
import { createToolServer } from '../../../original/packages/ext-claude-code/dist/bridge/mcp-server.js';

const tools = [{ name: 'lookup', description: 'Lookup', parameters: {
  type: 'object', properties: { query: { type: 'string' } },
  $defs: { byAlias: { type: 'object', properties: { alias: { type: 'string' } }, required: ['alias'] } },
  oneOf: [{ required: ['query'] }, { $ref: '#/$defs/byAlias' }],
  allOf: [{ properties: { source: { type: 'string' } }, required: ['source'] }],
} }];
const pending = new Map(), called = [];
const server = createToolServer('custom-tools', tools.map(({ parameters, ...tool }) => ({
  ...tool, inputSchema: parameters,
  handler(id) { return new Promise(resolve => { called.push(id); pending.set(id, resolve); }); },
})));
const bridge = await startToolBridge({ 'custom-tools': server });
const { args, timeout, type } = bridge.config.mcpServers['custom-tools'];
const path = args.at(-1);
const socket = createConnection(path);
const lines = createInterface({ input: socket })[Symbol.asyncIterator]();
const cases = [];
function send(row) {
  const request = { jsonrpc: '2.0', ...row };
  cases.push({ request });
  socket.write(JSON.stringify(request) + '\n');
}
async function read() {
  const next = await lines.next();
  assert(!next.done);
  cases.push({ response: JSON.parse(next.value) });
}
function deliver(toolCallId, text) {
  const result = { toolCallId, content: [{ type: 'text', text }], isError: false };
  cases.push({ deliver: result });
  pending.get(toolCallId)(result);
}
function call(id, toolId, name = 'lookup') {
  send({ id, method: 'tools/call', params: { name, arguments: { ignored: true },
    ...(toolId && { _meta: { 'claudecode/toolUseId': toolId } }) } });
}
try {
  await once(socket, 'connect');
  for (const [id, method, params] of [
    ['mcp', 'initialize', { protocolVersion: '2024-11-05' }],
    [2, 'initialize', { protocolVersion: 'not-supported' }],
    [3, 'tools/list'], [4, 'unknown'],
  ]) { send({ id, method, params }); await read(); }
  call(5, 'unused', 'missing'); await read();
  call(6); await read();
  call(7, 'cancelled');
  send({ method: 'notifications/cancelled', params: { requestId: 7 } });
  call(7, 'replacement');
  send({ id: 8, method: 'ping' }); await read();
  deliver('cancelled', 'must not be seen');
  deliver('replacement', 'paired result'); await read();
  send({ id: 9, method: 'ping' }); await read();
  await bridge.close();
  await assert.rejects(() => stat(path), { code: 'ENOENT' });
  const target = new URL('./cli-mcp.json', import.meta.url);
  const data = JSON.stringify({ type, timeout, tools, called, cases }, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(target, data);
  else assert.equal(data, await readFile(target, 'utf8'));
  console.log(`${cases.filter(row => row.response).length} MCP replies`);
} finally {
  socket.destroy();
  await bridge.close();
}

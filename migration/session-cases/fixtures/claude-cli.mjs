import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';

const args = process.argv.slice(2);
if (args.length === 1 && args[0] === '--version') {
  console.log('2.1.332 (Claude Code)');
  process.exit(0);
}
const config = args.indexOf('--mcp-config');
const mcp = config < 0 ? undefined : JSON.parse(args[config + 1]).mcpServers['custom-tools'];
const session_id = 'fa4e0000-0000-4000-8000-000000000001';
const emit = row => process.stdout.write(JSON.stringify(row) + '\n');
let shim, responses, id = 0;

async function request(method, params) {
  const requestId = ++id;
  shim.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: requestId, method, params }) + '\n');
  const reply = await responses.next();
  assert(!reply.done, `No reply to ${method}`);
  const row = JSON.parse(reply.value);
  assert.equal(row.id, requestId);
  assert(!row.error, JSON.stringify(row));
  return row.result;
}

try {
  for await (const line of createInterface({ input: process.stdin })) {
    const row = JSON.parse(line);
    if (row.type === 'control_request') {
      assert.equal(row.request.subtype, 'initialize');
      emit({ type: 'control_response', response: { subtype: 'success', request_id: row.request_id,
        response: { models: [{ value: 'haiku', resolvedModel: 'claude-haiku-4-5' }] } } });
      continue;
    }
    assert(mcp && row.type === 'user');
    assert.match(JSON.stringify(row), /Read fixture\.txt\./);
    const release = join(process.cwd(), 'claude-cli-release');
    const deadline = performance.now() + 10_000;
    while (!existsSync(release)) {
      assert(performance.now() < deadline, 'The fixture never released the Claude CLI reply');
      await sleep(10);
    }
    shim = spawn(mcp.command, mcp.args, { stdio: ['pipe', 'pipe', 'inherit'] });
    responses = createInterface({ input: shim.stdout })[Symbol.asyncIterator]();
    await request('initialize', { protocolVersion: '2025-11-25' });
    assert((await request('tools/list')).tools.some(tool => tool.name === 'read'));
    emit({ type: 'system', subtype: 'init', session_id });
    const callId = 'toolu_fixture_read';
    emit({ type: 'assistant', message: { id: 'msg_fixture_tool', content: [{
      type: 'tool_use', id: callId, name: 'mcp__custom-tools__read', input: { file_path: 'fixture.txt' },
    }] } });
    const result = await request('tools/call', { name: 'read', _meta: { 'claudecode/toolUseId': callId } });
    assert(!result.isError);
    assert.equal(result.content[0].text.trim(), 'A violet bicycle.');
    const answer = 'Read the violet bicycle note.';
    emit({ type: 'assistant', message: { id: 'msg_fixture_reply', content: [{ type: 'text', text: answer }] } });
    emit({ type: 'result', subtype: 'success', result: answer, session_id });
  }
} finally {
  if (shim) {
    shim.stdin.end();
    await responses.return();
    if (shim.exitCode === null && shim.signalCode === null) await once(shim, 'close');
  }
}

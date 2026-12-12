import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { appendFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';

const args = process.argv.slice(2);
if (args.length === 1 && args[0] === '--version') {
  console.log('2.1.332 (Claude Code)');
  process.exit(0);
}
const summary = '# Memory summary\n\nThe violet bicycle is in the shed.\n';
const names = { parent: '0002', worker: '0001' };
const name = process.cwd().endsWith('/workspace') ? 'worker' : 'parent';
const session_id = `fa4e0000-0000-4000-8000-00000000${names[name]}`;
const fixtureLog = join(process.env.HOME, 'claude-queries.jsonl');
const log = (event, data) => appendFileSync(fixtureLog, JSON.stringify({ name, pid: process.pid, query: 1, event, ...data }) + '\n');
const emit = row => process.stdout.write(JSON.stringify(row) + '\n');
const mcpArg = args.indexOf('--mcp-config');
const toolsArg = args.find(arg => arg.startsWith('--tools='));
const nativeTools = toolsArg?.slice('--tools='.length).split(',').filter(Boolean);
const mcp = mcpArg < 0 ? undefined : JSON.parse(args[mcpArg + 1]).mcpServers['custom-tools'];
let shim, responses, turn = 0, id = 0, initialized = false;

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
      let response;
      if (row.request.subtype === 'initialize') {
        initialized = true;
        response = { models: [{ value: 'haiku', resolvedModel: 'claude-haiku-4-5' }] };
        if (mcp) {
          shim = spawn(mcp.command, mcp.args, { stdio: ['pipe', 'pipe', 'inherit'] });
          responses = createInterface({ input: shim.stdout })[Symbol.asyncIterator]();
          await request('initialize', { protocolVersion: '2025-11-25' });
          const { tools } = await request('tools/list');
          log('open', { cwd: process.cwd(), tools: tools.map(tool => tool.name), nativeTools, timeout: mcp.timeout,
            systemPrompt: name === 'worker' ? row.request.appendSystemPrompt : undefined });
        }
      } else {
        assert(['get_settings', 'apply_flag_settings', 'interrupt'].includes(row.request.subtype));
      }
      emit({ type: 'control_response', response: { subtype: 'success', request_id: row.request_id, response } });
      if (mcp && row.request.subtype === 'initialize') emit({ type: 'system', subtype: 'init', session_id });
      continue;
    }
    assert(initialized && mcp && row.type === 'user');
    ++turn;
    log('prompt', name === 'parent' ? { turn } : undefined);
    if (name === 'worker') {
      assert.match(JSON.stringify(row), /memory/i);
      const callId = 'toolu_fixture_write';
      emit({ type: 'assistant', message: { id: 'msg_fixture_tool', content: [{
        type: 'tool_use', id: callId, name: 'mcp__custom-tools__write', input: { file_path: '.memory/summary.md', content: summary },
      }] } });
      const result = await request('tools/call', { name: 'write', _meta: { 'claudecode/toolUseId': callId } });
      assert(!result.isError, JSON.stringify(result));
      log('tool result', { result: result.content });
    }
    const answer = name === 'worker' ? 'Updated the memory summary.' : `The bicycle is violet. Reply ${turn}.`;
    emit({ type: 'assistant', message: { id: `msg_fixture_reply_${turn}`, content: [{ type: 'text', text: answer }] } });
    emit({ type: 'result', subtype: 'success', result: answer, session_id });
  }
} finally {
  if (shim) {
    shim.stdin.end();
    await responses.return();
    if (shim.exitCode === null && shim.signalCode === null) await once(shim, 'close');
    log('close');
  }
}

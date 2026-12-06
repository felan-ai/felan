import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { appendFileSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';

const args = process.argv.slice(2);
const arg = flag => args.includes(flag) ? args[args.indexOf(flag) + 1] : undefined;
const trace = row => appendFileSync(join(process.env.FELAN_AGENT_DIR, 'agy-trace.jsonl'), JSON.stringify(row) + '\n');
const emit = row => process.stdout.write(JSON.stringify(row) + '\n');

if (args.length === 1 && args[0] === '--version') {
  trace({ probe: 'version' });
  console.log('1.5.0 (fixture)');
} else if (args.length === 1 && args[0] === 'models') {
  trace({ probe: 'models' });
  console.log('gemini-fixture-low\tFixture (Low)\ngemini-fixture-high\tFixture (High)');
} else {
  assert.equal(arg('--input-format'), 'stream-json');
  assert.equal(arg('--output-format'), 'stream-json');
  const model = arg('--model');
  const resume = arg('--conversation');
  trace({ launch: model, resume: resume ?? null });
  emit({ event: 'init', conversation_id: 'fixture-conversation', init: { agent: arg('--agent'), model } });
  let shim, exited, terminate;
  try {
    for await (const line of createInterface({ input: process.stdin })) {
      const prompt = JSON.parse(line).message.content;
      const request = prompt.match(/fixture-(first|second|approve|reject)\b/)?.[1];
      assert(request, 'Expected a fixture prompt');
      trace({ prompt: request });
      await delay(100);
      if (request === 'first' || request === 'second') {
        emit({ event: 'result', status: 'SUCCESS', response: `fixture ${request} reply` });
        continue;
      }
      const config = JSON.parse(readFileSync('.agents/mcp_config.json', 'utf8')).mcpServers.felan;
      shim = spawn(config.command, config.args, { stdio: ['pipe', 'pipe', 'inherit'] });
      exited = once(shim, 'exit');
      terminate = () => shim.kill();
      process.once('SIGTERM', terminate);
      const lines = createInterface({ input: shim.stdout })[Symbol.asyncIterator]();
      const rpc = async (id, method, params) => {
        shim.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
        const { done, value } = await lines.next();
        assert(!done, 'No MCP response');
        const response = JSON.parse(value);
        assert.equal(response.id, id);
        return response.result;
      };
      const tools = await rpc(0, 'tools/list');
      assert(tools.tools.some(tool => tool.name === 'bash'), 'The stub needs the approved fixture bash tool');
      emit({ event: 'step_update', step_update: { state: 'ACTIVE', step_type: 'tool', tool_name: 'mcp_felan_bash' } });
      const result = await rpc(7, 'tools/call', { name: 'bash', arguments: { command: `printf '${request}'` } });
      trace({ tool: request, id: 7, isError: result.isError });
      emit({ event: 'step_update', step_update: { state: result.isError ? 'ERROR' : 'DONE', step_type: 'tool', tool_name: 'mcp_felan_bash' } });
      emit({ event: 'result', status: 'SUCCESS', response: `${request}: ${result.isError ? 'denied' : 'allowed'}` });
      shim.stdin.end();
      await exited;
      process.removeListener('SIGTERM', terminate);
      shim = undefined;
    }
  } finally {
    if (shim) {
      shim.kill();
      await exited;
    }
  }
}

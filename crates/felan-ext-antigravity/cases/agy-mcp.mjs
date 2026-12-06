import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { once } from 'node:events';
import { createInterface } from 'node:readline';

const args = process.argv.slice(2);
const arg = flag => args[args.indexOf(flag) + 1];
const emit = row => process.stdout.write(`${JSON.stringify(row)}\n`);
const config = JSON.parse(readFileSync('.agents/mcp_config.json', 'utf8')).mcpServers.felan;
const shim = spawn(config.command, config.args, {stdio:['pipe','pipe','inherit']});
const exited = once(shim, 'exit');
process.on('SIGTERM', () => void exited.then(() => process.exit(0)));
const lines = createInterface({input: shim.stdout})[Symbol.asyncIterator]();
const rpc = async (id, method, params) => {
  shim.stdin.write(`${JSON.stringify({jsonrpc:'2.0', id, method, params})}\n`);
  const {done, value} = await lines.next();
  if (done) throw new Error('No MCP response');
  const received = JSON.parse(value);
  if (received.id !== id) throw new Error(`Unexpected MCP response ${value}`);
  return received.result;
};
emit({event:'init', conversation_id:'fixture-conversation', init:{agent:arg('--agent'),model:arg('--model')}});
for await (const line of createInterface({input:process.stdin})) {
  const incoming = JSON.parse(line);
  const prompt = incoming.message.content;
  const tools = await rpc(0, 'tools/list');
  const name = tools.tools[0].name;
  emit({event:'step_update', step_update:{state:'ACTIVE',step_type:'tool',tool_name:`mcp_felan_${name}`}});
  const result = await rpc(7, 'tools/call', {name,arguments:{label:prompt}});
  emit({event:'step_update', step_update:{state:result.isError?'ERROR':'DONE',step_type:'tool',tool_name:`mcp_felan_${name}`}});
  emit({event:'result', status:'SUCCESS', response:`${result.isError?'denied':'allowed'}: ${result.content[0].text}`});
}
shim.kill();
await exited;

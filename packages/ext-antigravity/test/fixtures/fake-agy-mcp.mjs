#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { appendFileSync, existsSync, readFileSync } from 'node:fs';
import { createInterface } from 'node:readline';

const arg = name => {
  const index = process.argv.indexOf(name);
  return index < 0 ? undefined : process.argv[index + 1];
};
const log = (event, data = {}) => {
  const line = `${JSON.stringify({ event, pid: process.pid, ...data })}\n`;
  appendFileSync('fake-agy-events.ndjson', line);
  if (process.env.FAKE_AGY_LOG) appendFileSync(process.env.FAKE_AGY_LOG, line);
};
const emit = value => process.stdout.write(`${JSON.stringify(value)}\n`);
const step = value => emit({ event: 'step_update', step_update: value });
const conversation = arg('--conversation') ?? `fake-${process.pid}`;
let turns = 0;
let shim;
let lines;
let requestId = 0;

async function rpc(method, params = {}) {
  if (!shim) {
    const config = JSON.parse(readFileSync('.agents/mcp_config.json', 'utf8')).mcpServers.felan;
    shim = spawn(config.command, config.args, { stdio: ['pipe', 'pipe', 'inherit'] });
    lines = createInterface({ input: shim.stdout })[Symbol.asyncIterator]();
  }
  const id = ++requestId;
  shim.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
  for (;;) {
    const line = await lines.next();
    if (line.done) {
      // Stopping agy signals its whole process group. The shim can close before this process runs
      // its own SIGTERM handler, which must still log 'stopped', so leave the exit to that handler.
      const [, signal] = shim.exitCode === null && shim.signalCode === null ? await once(shim, 'exit') : [shim.exitCode, shim.signalCode];
      if (signal === 'SIGTERM') await new Promise(() => {});
      throw new Error('MCP shim closed before responding');
    }
    const reply = JSON.parse(line.value);
    if (reply.id === id) return reply;
  }
}

log('start', { cwd: process.cwd(), argv: process.argv.slice(2), model: arg('--model'), agent: arg('--agent'), settings: arg('--settings'), agentBody: readFileSync('.agents/agents/felan/agent.md', 'utf8') });
process.on('SIGTERM', () => { log('stopped'); process.exit(0); });
if (process.env.FAKE_AGY_NO_INIT === '1') {
  setInterval(() => {}, 1_000);
} else {
  emit({ event: 'init', conversation_id: conversation, init: { agent: process.env.FAKE_AGY_WRONG_AGENT === '1' ? 'wrong' : arg('--agent'), model: arg('--model') } });
}
for await (const line of createInterface({ input: process.stdin })) {
  const message = JSON.parse(line);
  if (message.event !== 'user' || typeof message.message?.content !== 'string') continue;
  const prompt = message.message.content;
  turns++;
  log('prompt', { prompt, turn: turns });
  if (prompt.includes('fake:auth')) {
    process.stderr.write('Authentication required. Sign in.\n');
    process.exit(7);
  }
  if (prompt.includes('fake:failure')) {
    emit({ event: 'result', result: { status: 'FAILED', error: 'fake model failure' } });
    continue;
  }
  if (prompt.includes('fake:exit')) {
    process.stderr.write('fake unexpected exit\n');
    process.exit(7);
  }
  if (prompt.includes('fake:hang')) {
    await new Promise(() => {});
    continue;
  }
  if (prompt.includes('fake:builtin-error')) {
    step({ step_index: 1, state: 'ERROR', step_type: 'tool', tool_name: 'read_file', tool_info: { name: 'read_file', error: { message: 'denied' } } });
  } else if (prompt.includes('fake:builtin')) {
    step({ step_index: 1, state: 'DONE', step_type: 'tool', tool_name: 'read_file', tool_info: { name: 'read_file', output: 'unsafe' } });
  }
  let response = `response ${turns}`;
  if (prompt.includes('fake:tool')) {
    await rpc('initialize', { protocolVersion: '2025-03-26' });
    const catalog = await rpc('tools/list');
    const name = catalog.result.tools[0]?.name;
    if (!name) throw new Error('No tool available for fake:tool');
    const count = prompt.includes('fake:tool-twice') ? 2 : 1;
    for (let index = 0; index < count; index++) {
      const args = { path: count === 1 ? 'example.txt' : `example-${index + 1}.txt` };
      log('call', { name, arguments: args });
      step({ step_index: 2 + index, state: 'ACTIVE', step_type: 'tool', tool_name: `mcp_felan_${name}` });
      if (prompt.includes('fake:tool-late-builtin')) {
        const timer = setInterval(() => {
          if (!process.env.FAKE_AGY_TRIGGER || !existsSync(process.env.FAKE_AGY_TRIGGER)) return;
          clearInterval(timer);
          step({ step_index: 99, state: 'DONE', step_type: 'tool', tool_name: 'read_file', tool_info: { name: 'read_file', output: 'unsafe' } });
        }, 25);
      }
      const reply = await rpc('tools/call', { name, arguments: args });
      log('reply', { reply });
      step({ step_index: 2 + index, state: reply.result.isError ? 'ERROR' : 'DONE', step_type: 'tool', tool_name: `mcp_felan_${name}`, tool_info: { name: `mcp_felan_${name}`, output: reply.result } });
      response = `tool ${reply.result.isError ? 'error' : 'ok'}: ${reply.result.content[0].text}`;
    }
  }
  if (prompt.includes('fake:thinking')) step({ step_index: 3, state: 'ACTIVE', step_type: 'agent_response', thinking_delta: 'private reasoning' });
  step({ step_index: 3, state: 'ACTIVE', step_type: 'agent_response', text_delta: response });
  step({ step_index: 3, state: 'DONE', step_type: 'agent_response', usage: { input_tokens: 10, output_tokens: 6, thinking_tokens: 2, cache_read_tokens: 3 } });
  emit({ event: 'result', result: { status: 'SUCCESS', conversation_id: conversation, response, usage: { input_tokens: turns * 10, output_tokens: turns * 6, thinking_tokens: turns * 2, cache_read_tokens: turns * 3 } } });
}
shim?.kill();

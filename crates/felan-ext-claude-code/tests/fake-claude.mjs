#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { appendFileSync, existsSync, writeFileSync, writeSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';

const args = process.argv.slice(2);
const record = value => {
  if (process.env.FAKE_CLAUDE_RECORD) appendFileSync(process.env.FAKE_CLAUDE_RECORD, `${JSON.stringify(value)}\n`);
};
record({ args, cwd: process.cwd(), pid: process.pid, entrypoint: process.env.CLAUDE_CODE_ENTRYPOINT });
if (args.length === 1 && args[0] === '--version') {
  console.log(`${process.env.FAKE_CLAUDE_VERSION ?? '2.1.332'} (Claude Code)`);
  process.exit(0);
}

const switches = new Set([
  '--print', '--verbose', '--debug', '--strict-mcp-config', '--include-partial-messages', '--no-session-persistence',
]);
const parameters = new Set([
  '--input-format', '--output-format', '--thinking', '--thinking-display', '--effort', '--max-turns', '--model',
  '--debug-file', '--resume', '--allowedTools', '--tools', '--mcp-config', '--setting-sources',
  '--permission-mode', '--settings',
]);
const flags = new Map();
for (let i = 0; i < args.length; i++) {
  const arg = args[i];
  const equals = arg.indexOf('=');
  const flag = equals < 0 ? arg : arg.slice(0, equals);
  if (flag === process.env.FAKE_CLAUDE_REJECT_FLAG || !(switches.has(flag) || parameters.has(flag))) {
    writeSync(2, `\n\x1b[31merror: unknown option '${flag}'\x07\x1b[0m\nmore diagnostics\n`);
    process.exit(2);
  }
  flags.set(flag, switches.has(flag) ? true : equals < 0 ? args[++i] : arg.slice(equals + 1));
}
if (!flags.get('--print') || !flags.get('--verbose') || flags.get('--input-format') !== 'stream-json'
  || flags.get('--output-format') !== 'stream-json') {
  writeSync(2, 'missing stream-JSON options\n');
  process.exit(2);
}
const mode = process.env.FAKE_CLAUDE_MODE;
if (mode === 'logging') {
  if (flags.has('--debug-file')) writeFileSync(flags.get('--debug-file'), 'Fake CLI trace\n');
  writeSync(2, 'Fixture stderr one\r\n\nFixture stderr two\n');
}
if (mode === 'exit-early') {
  writeSync(2, 'Claude exited before startup\n');
  process.exit(2);
}
if (mode === 'invalid-json') {
  writeSync(1, 'not JSON\n');
  process.exit(2);
}
if (mode === 'ignore-signals') {
  process.on('SIGTERM', () => record({ signal: 'SIGTERM' }));
  setInterval(() => {}, 1_000);
}

const sessionId = flags.get('--resume') ?? 'e185b140-bb58-4076-8d03-f8f22a423e7b';
const input = createInterface({ input: process.stdin });
const emit = message => console.log(JSON.stringify(message));
const publish = message => emit({ ...message, session_id: sessionId, parent_tool_use_id: null });
const models = [{ value: 'claude-haiku-4-5' }, { value: 'default', resolvedModel: 'claude-opus-5-5' }, { value: 'claude-opus-4-6' }];
let initialized = false;
let turns = 0;
let waiting = false;
let steer = '';
let steerAcknowledged = false;

function result(text) {
  publish({ type: 'result', subtype: 'success', is_error: false, result: text });
}

function textReply(text) {
  const id = `msg_answer_${turns}`;
  const model = flags.get('--model') ?? 'claude-opus-5-5';
  const event = data => publish({ type: 'stream_event', event: data });
  event({ type: 'message_start', message: { id, model, content: [] } });
  event({ type: 'content_block_start', index: 0, content_block: { type: 'text', text: '' } });
  if (mode === 'unknown-turn-message') { publish({ type: 'future_progress', detail: 'future CLI event' }); process.stdout.write('\n'); }
  event({ type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text } });
  event({ type: 'content_block_stop', index: 0 });
  event({ type: 'message_stop' });
  publish({ type: 'assistant', message: { id, model, role: 'assistant', content: [{ type: 'text', text }] } });
  result(text);
}

async function callTool() {
  const { mcpServers } = JSON.parse(flags.get('--mcp-config'));
  const name = 'custom-tools';
  const { type, command, args, timeout } = mcpServers[name];
  record({ mcp: 'config', type, timeout });
  if (type !== 'stdio') throw new Error('Expected stdio MCP server');
  const shim = spawn(command, args, { stdio: ['pipe', 'pipe', 'inherit'] });
  const responses = createInterface({ input: shim.stdout })[Symbol.asyncIterator]();
  let nextId = 0;
  function write(message) {
    shim.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', ...message })}\n`);
  }
  async function request(method, params) {
    const id = ++nextId;
    write({ id, method, params });
    const response = await responses.next();
    if (response.done) throw new Error(`MCP disconnected during ${method}`);
    const message = JSON.parse(response.value);
    if (message.id !== id || message.error) throw new Error(`Invalid MCP response to ${method}: ${response.value}`);
    record({ mcp: method, result: message.result });
    return message.result;
  }
  try {
    const init = await request('initialize', { protocolVersion: '2025-11-25', capabilities: {}, clientInfo: { name: 'fake-claude', version: '1' } });
    if (init.serverInfo?.name !== name || !init.capabilities?.tools) throw new Error('Incorrect MCP initialization');
    write({ method: 'notifications/initialized' });
    const { tools } = await request('tools/list');
    if (!tools.some(tool => tool.name === 'lookup' && tool.inputSchema?.type === 'object')) throw new Error('Felan tool is not listed');
    const id = 'toolu_fixture';
    const arguments_ = { query: 'example' };
    const params = { name: 'lookup', arguments: arguments_, _meta: { 'claudecode/toolUseId': id } };
    if (mode === 'parked-self-answer') {
      write({ id: ++nextId, method: 'tools/call', params });
      await request('ping');
    }
    publish({ type: 'assistant', message: { id: 'msg_tool', model: 'claude-opus-5-5', role: 'assistant', content: [
      { type: 'tool_use', id, name: `mcp__${name}__lookup`, input: arguments_ },
    ] } });
    if (mode === 'parked-self-answer') {
      await waitForFile(process.env.FAKE_CLAUDE_RELEASE);
      publish({ type: 'user', message: { role: 'user', content: [{ type: 'tool_result', tool_use_id: id, is_error: true, content: 'Claude stopped waiting.' }] } });
      return null;
    }
    const reply = await request('tools/call', params);
    if (reply.isError) throw new Error('Felan tool failed');
    if (mode === 'steer' && !steerAcknowledged) throw new Error('The MCP result arrived before the steer acknowledgment');
    return steer && mode !== 'steer-rejected' ? `${reply.content[0].text}; steer: ${steer}` : reply.content[0].text;
  } finally {
    shim.stdin.end();
    await responses.return();
  }
}

async function waitForFile(path) {
  const deadline = performance.now() + 10_000;
  while (!existsSync(path)) {
    if (performance.now() > deadline) throw new Error('The fixture release did not arrive');
    await sleep(10);
  }
}

function writeAll(text) {
  const bytes = Buffer.from(text);
  for (let offset = 0; offset < bytes.length;) offset += writeSync(1, bytes, offset);
}

async function receive(line) {
  const message = JSON.parse(line);
  record({ input: message });
  if (message.type === 'control_request') {
    const { request_id, request } = message;
    let response;
    switch (request.subtype) {
      case 'initialize':
        if (mode === 'missing-control') return;
        if (mode === 'redacted-control-error') {
          emit({ type: 'control_response', response: { subtype: 'error', request_id,
            error: "Claude Code did not accept Felan's options: sk-ant-fixture-not-a-key and Bearer synthetic-value" } });
          return;
        }
        if (mode === 'too-many-rows') {
          writeAll('{"type":"system","subtype":"fixture"}\n'.repeat(4097));
          return;
        }
        if (mode === 'too-many-bytes' || mode === 'long-line') {
          const bytes = mode === 'long-line' ? 32 * 1024 * 1024 : 24 * 1024 * 1024;
          const row = `{"type":"system","subtype":"${'x'.repeat(bytes)}"}\n`;
          for (let i = 0; i < (mode === 'long-line' ? 1 : 3); i++) writeAll(row);
          return;
        }
        initialized = true;
        response = { models: mode === 'signed-out' ? [] : mode === 'invalid-models' ? {} : models };
        break;
      case 'interrupt':
        if (waiting) {
          waiting = false;
          result('interrupted');
        }
        break;
      case 'apply_flag_settings':
        if (!Object.hasOwn(request.settings, 'effortLevel')) throw new Error('Missing effortLevel');
        break;
      case 'get_settings':
        if (!steer) throw new Error('The settings request arrived before the steer');
        if (process.env.FAKE_CLAUDE_RELEASE) await waitForFile(process.env.FAKE_CLAUDE_RELEASE);
        if (mode === 'steer-rejected') {
          emit({ type: 'control_response', response: { subtype: 'error', request_id, error: 'The CLI rejected the steer' } });
          return;
        }
        steerAcknowledged = true;
        response = {};
        break;
      default:
        emit({ type: 'control_response', response: { subtype: 'error', request_id, error: 'unknown control request' } });
        return;
    }
    emit({ type: 'control_response', response: { subtype: 'success', request_id, response } });
    return;
  }
  if (!initialized || message.type !== 'user' || message.message.role !== 'user') throw new Error('Expected initialized user turn');
  const content = message.message.content;
  const text = typeof content === 'string' ? content : content.filter(block => block.type === 'text').map(block => block.text).join('');
  if (message.priority === 'next') {
    steer = text;
    return;
  }
  if (mode === 'malformed-assistant') { publish({ type: 'assistant', message: { content: 'not an array' } }); return; }
  if (mode === 'malformed-control-request') { emit({ type: 'control_request', request_id: 'fixture', request: {} }); return; }
  if (mode === 'non-string-type') { publish({ type: 42 }); return; }
  if (++turns === 1) publish({ type: 'system', subtype: 'init', per_turn_effort_active: true });
  if (mode === 'rate-limit') {
    publish({ type: 'rate_limit_event', rate_limit_info: { status: 'rejected', rateLimitType: 'five_hour', resetsAt: 1767314096 } });
    publish({ type: 'result', subtype: 'error_during_execution', is_error: true, errors: ['Fixture quota failure'] });
    return;
  }
  if (mode === 'partial-exit') {
    writeSync(2, 'CLI stopped after partial output\n');
    writeSync(1, JSON.stringify({ type: 'system', subtype: 'final-line' }));
    process.exit(3);
  }
  if (text === 'wait for interrupt') waiting = true;
  else {
    const reply = text === 'use a Felan tool' ? await callTool() : flags.has('--resume') && mode === 'parked-self-answer' ? 'Read it.' : `Echo: ${text}`;
    if (reply !== null) textReply(reply);
  }
}

input.on('line', line => void receive(line).catch(error => {
  writeSync(2, `${error.message}\n`);
  process.exitCode = 1;
  input.close();
  process.stdin.destroy();
}));

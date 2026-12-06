#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { setTimeout } from 'node:timers/promises';

const args = process.argv.slice(2);
function arg(flag) {
  const index = args.indexOf(flag);
  return index < 0 ? undefined : args[index + 1];
}

const conversationId = arg('--conversation') ?? randomUUID();
const stepUsage = { input_tokens: 10, output_tokens: 6, thinking_tokens: 2, cache_read_tokens: 3, total_tokens: 16 };
let turns = 0;
let stepIndex = 0;

function write(stream, data) {
  return new Promise((resolve, reject) => {
    stream.write(data, error => { if (error) reject(error); else resolve(); });
  });
}

function emit(event) {
  process.stdout.write(`${JSON.stringify(event)}\n`);
}

function step(state, stepType, extra = {}) {
  if (state === 'ACTIVE') stepIndex++;
  emit({
    event: 'step_update',
    step_update: { conversation_id: conversationId, step_index: stepIndex, state, step_type: stepType, ...extra },
  });
}

function result(response) {
  turns++;
  return {
    conversation_id: conversationId,
    status: 'SUCCESS',
    response,
    usage: Object.fromEntries(Object.entries(stepUsage).map(([key, value]) => [key, value * turns])),
  };
}

async function startGrandchild() {
  const grandchild = spawn(process.execPath, ['-e', `
    require('node:fs').writeFileSync('grandchild.pid', String(process.pid));
    process.stdout.write('ready\\n');
    setInterval(() => {}, 1_000);
  `], { stdio: ['ignore', 'pipe', 'ignore'] });
  const reaped = once(grandchild, 'exit');
  // Keep the leader alive to reap the grandchild on systems whose init does not reap orphans.
  process.on('SIGTERM', () => { void reaped.then(() => process.exit(0)); });
  await once(grandchild.stdout, 'data');
}

emit({
  event: 'init',
  conversation_id: conversationId,
  init: { cwd: process.cwd(), model: arg('--model'), agent: arg('--agent'), tools: ['read_file'] },
});

const input = createInterface({ input: process.stdin });
for await (const line of input) {
  const incoming = JSON.parse(line);
  if (incoming.event !== 'user' || typeof incoming.message?.content !== 'string') continue;
  const prompt = incoming.message.content;
  let response = prompt;
  switch (prompt.trim()) {
    case 'fake-agy:tool': {
      const name = 'mcp_felan_ls';
      step('ACTIVE', 'tool', { tool_name: name, tool_info: { name } });
      step('DONE', 'tool', { tool_name: name, tool_info: { name, output: 'alpha.txt' } });
      response = 'alpha.txt';
      break;
    }
    case 'fake-agy:denied-tool': {
      const name = 'read_file';
      step('ACTIVE', 'tool', { tool_name: name, tool_info: { name } });
      step('ERROR', 'tool', {
        tool_name: name,
        tool_info: {
          name,
          parameters: { Path: '/x' },
          error: { type: 'TOOL_ERROR', message: 'tool call denied by pre-tool hook: not a Felan tool' },
        },
      });
      response = 'Tool denied';
      break;
    }
    case 'fake-agy:top-level':
      emit({ event: 'result', ...result('Top-level result') });
      continue;
    case 'fake-agy:split': {
      response = '\u{1f642} split across chunks';
      await write(process.stdout, 'not JSON\n{"event":"unrecognized"}\n');
      const record = Buffer.from(`${JSON.stringify({ event: 'result', result: result(response) })}\n`);
      const split = record.indexOf(Buffer.from('\u{1f642}')) + 2;
      await write(process.stdout, record.subarray(0, split));
      await setTimeout(50);
      await write(process.stdout, record.subarray(split));
      continue;
    }
    case 'fake-agy:oversized':
      await write(process.stdout, Buffer.alloc(16 * 1024 * 1024 + 1, 'x'));
      continue;
    case 'fake-agy:stderr':
      await write(process.stderr, 'discard'.repeat(2_000));
      await write(process.stderr, 'x'.repeat(8 * 1024 - 4));
      await write(process.stderr, 'tail');
      process.exit(0);
      break;
    case 'fake-agy:exit-zero':
      await write(process.stdout, JSON.stringify({ event: 'result', result: result('Last record') }));
      process.exit(0);
      break;
    case 'fake-agy:exit-nonzero':
      await write(process.stderr, 'fake failure\n');
      process.exit(7);
      break;
    case 'fake-agy:ignore-term':
      process.on('SIGTERM', () => {});
      response = 'Ignoring SIGTERM';
      break;
    case 'fake-agy:grandchild':
      await startGrandchild();
      response = 'Grandchild ready';
      break;
    case 'fake-agy:close-stdin':
      process.stdin.destroy();
      setInterval(() => {}, 1_000);
      response = 'Stdin closed';
      break;
  }
  step('ACTIVE', 'agent_response', { text_delta: response });
  step('DONE', 'agent_response', { duration_seconds: 0.1, usage: stepUsage });
  emit({ event: 'result', result: result(response) });
}

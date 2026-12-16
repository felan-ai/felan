import assert from 'node:assert/strict';
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { activateClaudeCodeBridge, __test } from '../../../original/packages/ext-claude-code/dist/bridge/index.js';

const dir = await mkdtemp('/tmp/cc-provider-');
const binary = join(dir, 'claude');
const staged = await readFile(new URL('./fake-claude.mjs', import.meta.url), 'utf8');
const settings = { pathToClaudeCodeExecutable: binary };
const cases = [];
async function until(get) {
  const deadline = performance.now() + 10_000;
  while (performance.now() < deadline) {
    const value = await get();
    if (value) return value;
    await sleep(10);
  }
  throw Error('Timed out waiting for the CLI fixture');
}
try {
  for (const [key, name] of [['HOME', 'home'], ['TMPDIR', 'tmp'], ['FELAN_AGENT_DIR', 'agent'], ['CLAUDE_CONFIG_DIR', 'history']]) {
    process.env[key] = join(dir, name);
    await mkdir(process.env[key]);
  }
  process.env.PATH = dir;
  process.env.FELAN_DEPENDENCY_INSTALLS = 'deny';
  await writeFile(binary, staged.replace('#!/usr/bin/env node', `#!${process.execPath}`));
  await chmod(binary, 0o700);
  await writeFile(join(dir, 'agy'), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
  process.env.TZ = 'UTC';
  assert.equal(new Intl.DateTimeFormat().resolvedOptions().locale, 'en-US');
  for (const name of ['steer', 'parked-self-answer', 'steer-rejected', 'rate-limit']) {
    const log = process.env.FAKE_CLAUDE_RECORD = join(dir, `${name}.jsonl`);
    const release = process.env.FAKE_CLAUDE_RELEASE = join(dir, `${name}.release`);
    process.env.FAKE_CLAUDE_MODE = name;
    const hooks = new Map(), notices = [];
    let provider;
    activateClaudeCodeBridge({ on: (event, handler) => hooks.set(event, handler), registerProvider: (_, value) => { provider = value; } }, {
      settings, agentDir: process.env.FELAN_AGENT_DIR, supportedModels: [{ value: 'claude-haiku-4-5' }],
      cli: { available: true, path: binary, version: '2.1.332' },
    });
    const sessionId = name;
    const ctx = { cwd: dir, sessionManager: { getSessionId: () => sessionId }, ui: { notify: (text, level) => notices.push({ text, level }) } };
    await hooks.get('session_start')({ reason: 'new' }, ctx);
    const user = content => ({ role: 'user', content, timestamp: 0 });
    const systemPrompt = 'Captured system prompt.';
    __test.promptCaptures.record(systemPrompt, { custom: 'Captured instructions.', contextFiles: [], skills: [] });
    const context = { systemPrompt, messages: [user('use a Felan tool')], tools: [{ name: 'lookup', description: 'Lookup', parameters: { type: 'object' } }] };
    const run = ctx => provider.streamSimple(provider.models[0], ctx, { sessionId }).result();
    const trace = async () => (await readFile(log, 'utf8')).trim().split('\n').map(line => JSON.parse(line));
    const snapshot = message => ({ reason: message.stopReason, content: message.content, error: message.errorMessage });
    let asked;
    let result;
    if (name === 'rate-limit') {
      result = await run(context);
    } else {
      asked = await run(context);
      assert.equal(asked.stopReason, 'toolUse', JSON.stringify(asked));
      const next = { ...context, messages: [...context.messages, asked, { role: 'toolResult', toolCallId: 'toolu_fixture', toolName: 'lookup', content: [{ type: 'text', text: 'local result' }], isError: false, timestamp: 0 }] };
      if (name.startsWith('steer')) {
        next.messages.push(user('Keep it short.'));
        const steered = run(next);
        const stalled = await until(async () => { const rows = await trace(); return rows.some(row => row.input?.request?.subtype === 'get_settings') && rows; });
        assert(!stalled.some(row => row.mcp === 'tools/call'));
        await writeFile(release, '');
        result = await steered;
      } else {
        await writeFile(release, '');
        await until(() => notices.length > 0);
        result = await run(next);
      }
    }
    const rows = await trace();
    const processes = rows.filter(row => row.args).map(row => ({ resumed: row.args.some(arg => arg.startsWith('--resume=')) }));
    const toolReply = name === 'steer-rejected' ? rows.find(row => row.mcp === 'tools/call')?.result ?? null : undefined;
    cases.push({ name, notices, processes, asked: asked && snapshot(asked), result: snapshot(result), toolReply });
    await hooks.get('session_shutdown')({}, ctx);
    await __test.retireLiveQuery(sessionId, 'fixture complete');
  }
  const data = JSON.stringify(cases, null, 2) + '\n';
  const path = new URL('./cli-provider.json', import.meta.url);
  if (process.argv.includes('--write')) await writeFile(path, data);
  else assert.equal(data, await readFile(path, 'utf8'));
  console.log(`${cases.length} provider cases`);
} finally {
  await rm(dir, { recursive: true, force: true });
}

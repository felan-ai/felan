import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { queryClaudeCode } from '../../../original/packages/ext-claude-code/dist/cli/query.js';

const tmp = await mkdtemp('/tmp/cc-query-');
const binary = join(tmp, 'claude');
const fixture = await readFile(new URL('./fake-claude.mjs', import.meta.url), 'utf8');
const cli = { available: true, path: binary, version: '2.1.332' };
const cases = [
  { name: 'models', prompt: null, options: { tools: [], strictMcpConfig: true, persistSession: false } },
  { name: 'summary', prompt: 'résumé \n "quotes" and $shell', options: {
    tools: [], strictMcpConfig: true, settingSources: [], skills: [], persistSession: false, maxTurns: 1,
    settings: { autoMemoryEnabled: false }, systemPrompt: 'Use only the supplied data.', model: 'claude-opus-4-6', debug: true,
  } },
  { name: 'summary-with-image', prompt: [{ type: 'text', text: 'caption' }, { type: 'image', source: { type: 'base64', media_type: 'image/png', data: 'AQID' } }], options: { maxTurns: 1, tools: [], persistSession: false } },
  { name: 'skills', prompt: 'Review', options: { skills: ['review'], settingSources: ['user', 'local'] } },
  { name: 'interrupt', prompt: 'wait for interrupt', options: { thinking: { type: 'disabled' } } },
  { name: 'options-error', prompt: 'Do not send', options: { extraArgs: { 'unknown-option': null } } },
  ...['exit-early', 'invalid-json', 'invalid-models', 'redacted-control-error', 'missing-control', 'long-line', 'too-many-rows', 'too-many-bytes']
    .map(mode => ({ name: mode, mode, prompt: null })),
  ...['unknown-turn-message', 'malformed-assistant', 'malformed-control-request', 'non-string-type', 'partial-exit']
    .map(mode => ({ name: mode, mode, prompt: 'Summarize' })),
  { name: 'abort', mode: 'ignore-signals', prompt: 'wait for interrupt' },
];

async function record(spec) {
  const { name, mode, prompt, options } = spec;
  const controller = new AbortController();
  const log = join(tmp, `${name}.jsonl`);
  const env = {
    HOME: tmp, TMPDIR: tmp, PATH: tmp, FELAN_DEPENDENCY_INSTALLS: 'deny', FAKE_CLAUDE_RECORD: log, FAKE_CLAUDE_MODE: mode,
    NODE_OPTIONS: '--this-option-must-not-be-inherited',
  };
  const source = typeof prompt === 'string' ? prompt : (async function* () {
    if (prompt) yield { type: 'user', message: { role: 'user', content: prompt }, parent_tool_use_id: null };
  })();
  const query = queryClaudeCode({ prompt: source, options: { ...options, cwd: tmp, cli, env, signal: controller.signal } });
  const rows = [];
  let models, error;
  try {
    models = await query.supportedModels();
    if (prompt !== null) {
      for await (const event of query) {
        rows.push(event);
        if (event.type === 'system' && name === 'interrupt') {
          await query.applyFlagSettings({ effortLevel: 'high' });
          await query.interrupt();
        }
        if (event.type === 'system' && name === 'abort') controller.abort();
      }
    }
  } catch (e) {
    error = e.message;
  } finally {
    query.close();
  }
  const calls = (await readFile(log, 'utf8')).trim().split('\n').map(line => JSON.parse(line)).map(row => {
    if (row.cwd) { delete row.pid; row.cwd = '$cwd'; }
    if (row.input?.request_id) row.input.request_id = '$request';
    return row;
  });
  return { ...spec, calls, models, rows, error };
}

try {
  for (const name of ['claude', 'agy']) await writeFile(join(tmp, name), fixture.replace('#!/usr/bin/env node', `#!${process.execPath}`), { mode: 0o700 });
  const results = await Promise.all(cases.map(record));
  const data = JSON.stringify(results, null, 2) + '\n';
  const path = new URL('./cli-query.json', import.meta.url);
  if (process.argv.includes('--write')) await writeFile(path, data);
  else assert.equal(data, await readFile(path, 'utf8'));
  console.log(`${results.length} Claude CLI query cases`);
} finally {
  await rm(tmp, { recursive: true, force: true });
}

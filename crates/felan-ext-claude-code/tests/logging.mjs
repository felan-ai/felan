import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as sleep } from 'node:timers/promises';

const target = new URL('./cli-logging.json', import.meta.url);
const modes = ['default', 'override', 'disabled'];
const childMode = process.argv[2];
if (!modes.includes(childMode)) {
  assert.equal(process.version, 'v22.23.4');
  const cases = [];
  for (const mode of modes) {
    const child = spawnSync(process.execPath, [fileURLToPath(import.meta.url), mode], {
      encoding: 'utf8', timeout: 15_000,
      env: {
        HOME: process.env.HOME, TMPDIR: process.env.TMPDIR, PATH: process.env.PATH,
        FELAN_AGENT_DIR: process.env.FELAN_AGENT_DIR, FELAN_DEPENDENCY_INSTALLS: 'deny',
        CLAUDE_BRIDGE_DEBUG: mode === 'disabled' ? '0' : '1',
      },
    });
    assert.ifError(child.error);
    assert.equal(child.status, 0, child.stderr);
    cases.push(JSON.parse(child.stdout));
  }
  const data = JSON.stringify(cases, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(target, data);
  else assert.equal(data, await readFile(target, 'utf8'));
  console.log(`${cases.length} CLI logging cases`);
} else {
  const root = await mkdtemp('/tmp/cc-cli-log-');
  try {
    const agent = join(root, 'agent');
    const override = join(root, 'custom', 'test.log');
    const debugPath = childMode === 'override' ? override : join(agent, 'claude-bridge.log');
    const streamPath = join(root, 'stream.jsonl');
    const tracePath = join(root, 'calls.jsonl');
    const binary = join(root, 'claude');
    const fixture = await readFile(new URL('./fake-claude.mjs', import.meta.url), 'utf8');
    await writeFile(binary, fixture.replace('#!/usr/bin/env node', `#!${process.execPath}`), { mode: 0o700 });
    await writeFile(join(root, 'agy'), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
    await mkdir(agent);
    Object.assign(process.env, {
      HOME: root, TMPDIR: root, PATH: root, FELAN_AGENT_DIR: agent, CLAUDE_CONFIG_DIR: join(root, 'history'),
      FELAN_DEPENDENCY_INSTALLS: 'deny', FAKE_CLAUDE_MODE: 'logging', FAKE_CLAUDE_RECORD: tracePath,
      CLAUDE_BRIDGE_RECORD_STREAM: streamPath,
    });
    if (childMode === 'override') process.env.CLAUDE_BRIDGE_DEBUG_PATH = override;
    const { activateClaudeCodeBridge, claudeCodeSupportedModels, __test } = await import('../../../original/packages/ext-claude-code/dist/bridge/index.js');
    const settings = { pathToClaudeCodeExecutable: binary };
    const cli = { available: true, path: binary, version: '2.1.332' };
    let provider;
    const hooks = new Map();
    activateClaudeCodeBridge({ on: (name, handler) => hooks.set(name, handler), registerProvider: (_, value) => { provider = value; } }, {
      agentDir: agent, settings, cli, supportedModels: [{ value: 'claude-haiku-4-5' }],
    });
    const id = 'logging-fixture';
    const ctx = { cwd: root, sessionManager: { getSessionId: () => id }, ui: { notify() {} } };
    await hooks.get('session_start')({ reason: 'new' }, ctx);
    await claudeCodeSupportedModels(settings, cli);
    const input = { messages: [{ role: 'user', content: 'hello', timestamp: 0 }] };
    const normal = await provider.streamSimple(provider.models[0], input, { sessionId: id }).result();
    assert.equal(normal.stopReason, 'stop');
    const summary = await provider.streamSimple(provider.models[0], input, { sessionId: id, cacheRetention: 'none' }).result();
    assert.equal(summary.stopReason, 'stop');
    const invalid = await provider.streamSimple(provider.models[0], { ...input, systemPrompt: 'Not captured.' }, { sessionId: id }).result();
    assert.equal(invalid.stopReason, 'error');
    await hooks.get('session_shutdown')({}, ctx);
    await __test.retireLiveQuery(id, 'fixture complete');
    const readOptional = async path => readFile(path, 'utf8').catch(error => { if (error.code !== 'ENOENT') throw error; });
    const records = text => text.trimEnd().split('\n').map(line => JSON.parse(line));
    const calls = records(await readFile(tracePath, 'utf8')).filter(row => row.args);
    const directory = join(dirname(debugPath), 'cc-cli-logs');
    const debugFiles = [];
    for (const call of calls) {
      const flag = call.args.find(arg => arg.startsWith('--debug-file='));
      if (!flag) continue;
      const file = flag.slice('--debug-file='.length);
      assert.equal(dirname(file), directory);
      assert.match(file, /\/\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-\d{3}Z-[\w-]+-\d+\.log$/);
      debugFiles.push({ role: file.match(/Z-(.+)-\d+\.log$/)[1], text: await readFile(file, 'utf8') });
    }
    let log;
    for (let i = 0; i < 100; ++i) {
      log = await readOptional(debugPath);
      if (childMode === 'disabled' || log?.includes('[cli-stderr compact-summary#3] Fixture stderr two')) break;
      await sleep(20);
    }
    assert.equal((await readdir(directory).catch(error => { if (error.code === 'ENOENT') return []; throw error; })).length, debugFiles.length);
    const debug = log?.trimEnd().split('\n').map(line => line.replace(/^\[[^\]]+\] \[[^\]]+\] /, '')) ?? [];
    const stderr = debug.filter(line => line.startsWith('[cli-stderr')).sort();
    const diagPath = join(agent, 'claude-bridge-diag.log');
    const diag = records(await readFile(diagPath, 'utf8'));
    for (const row of diag) {
      assert.match(row.ts, /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$/);
      assert(row.moduleInstanceId.length > 0);
      delete row.ts;
      delete row.moduleInstanceId;
    }
    console.log(JSON.stringify({ mode: childMode, debugPath: log ? relative(root, debugPath) : null, debugFiles, stderr, diag, stream: records(await readFile(streamPath, 'utf8')) }));
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

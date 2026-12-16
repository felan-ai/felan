import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

export const pkg = new URL('../../../original/packages/ext-claude-code/', import.meta.url);
export const cliVersion = '2.1.332';
export const user = content => ({ role: 'user', timestamp: 0, content });
export const clean = ({ timestamp, durationMs, ...result }) => result;

export async function until(find, what, ms = 10_000) {
  const deadline = performance.now() + ms;
  while (performance.now() < deadline) {
    const value = await find();
    if (value) return value;
    await sleep(10);
  }
  throw Error(`Timed out waiting for ${what}`);
}

export async function recording(name, data, count = data.length) {
  const output = JSON.stringify(data, null, 2) + '\n';
  const path = new URL(`cli-${name}.json`, import.meta.url);
  if (process.argv.includes('--write')) await writeFile(path, output);
  else {
    const expected = (await readFile(path, 'utf8')).split('\n');
    const actual = output.split('\n');
    for (let i = 0; i < Math.max(expected.length, actual.length); i++) {
      if (actual[i] !== expected[i]) assert.equal(actual[i], expected[i], `${name} recording, line ${i + 1}`);
    }
  }
  console.log(`${count} ${name} cases`);
}

export async function withCliFixture(run) {
  assert.equal(process.version, 'v22.23.4');
  const originalCwd = process.cwd();
  const dir = await mkdtemp('/tmp/cc-rec-');
  const binary = join(dir, 'claude');
  const cli = { available: true, path: binary, version: cliVersion };
  let bridge;
  const directQueries = new Map();
  try {
    for (const key of Object.keys(process.env)) delete process.env[key];
    for (const key of ['HOME', 'TMPDIR', 'FELAN_AGENT_DIR', 'CLAUDE_CONFIG_DIR', 'PI_CODING_AGENT_DIR']) {
      process.env[key] = join(dir, key);
      await mkdir(process.env[key]);
    }
    Object.assign(process.env, { PATH: dir, FELAN_DEPENDENCY_INSTALLS: 'deny', LANG: 'en_US.UTF-8', TZ: 'UTC' });
    process.chdir(dir);
    await writeFile(binary, `#!${process.execPath}\nimport ${JSON.stringify(new URL('./legacy-cli-program.mjs', import.meta.url).href)};\n`, { mode: 0o700 });
    await writeFile(join(dir, 'agy'), '#!/bin/sh\nexit 127\n', { mode: 0o700 });
    bridge = await import(new URL('dist/bridge/index.js', pkg));
    function activate(settings = {}, supportedModels = ['claude-haiku-4-5']) {
      const hooks = {};
      let provider;
      bridge.activateClaudeCodeBridge({
        on(name, fn) { hooks[name] = fn; },
        registerProvider(_, config) { provider = config; },
      }, { settings, agentDir: process.env.FELAN_AGENT_DIR, supportedModels: supportedModels.map(value => ({ value })), cli });
      return { hooks, provider, model: id => {
        const model = id ? provider.models.find(model => model.id === id) : provider.models[0];
        assert(model, id);
        return { ...model, provider: 'claude-code', api: 'claude-code', baseUrl: 'claude-code' };
      } };
    }
    async function configure(name, script) {
      const caseDir = join(dir, name);
      await mkdir(caseDir);
      process.env.CC_RECORDER_CASE = caseDir;
      await writeFile(join(caseDir, 'script.json'), JSON.stringify(script));
      const bridgeWire = join(caseDir, 'bridge.jsonl');
      if (script.recordBridge) process.env.CLAUDE_BRIDGE_RECORD_STREAM = bridgeWire;
      else delete process.env.CLAUDE_BRIDGE_RECORD_STREAM;
      async function rows(path) {
        const raw = await readFile(path, 'utf8').catch(error => {
          if (error.code === 'ENOENT') return '';
          throw error;
        });
        return raw.split('\n').slice(0, -1).filter(Boolean).map(line => JSON.parse(line));
      }
      return {
        trace: () => rows(join(caseDir, 'trace.jsonl')),
        received: () => rows(bridgeWire),
        release: key => writeFile(join(caseDir, `release-${key}`), ''),
      };
    }
    const { queryClaudeCode } = await import(new URL('dist/cli/query.js', pkg));
    function toolQuery(servers) {
      const query = queryClaudeCode({ prompt: 'Check the MCP tools.', options: {
        cli, cwd: dir, mcpServers: servers, persistSession: false,
      } });
      const finished = (async () => {
        const rows = [];
        for await (const row of query) rows.push(row);
        assert(rows.some(row => row.type === 'result' && row.result === 'MCP fixture complete'), JSON.stringify(rows));
      })().finally(() => directQueries.delete(query));
      directQueries.set(query, finished);
      return finished;
    }
    return await run({ dir, cli, bridge, activate, configure, toolQuery });
  } finally {
    try {
      for (const query of directQueries.keys()) query.close();
      await Promise.allSettled(directQueries.values());
      if (bridge) {
        const { __test } = bridge;
        for (const context of __test.activeQueryContexts) context.activeQuery?.close();
        await Promise.all([...__test.liveQueries.keys()].map(id => __test.retireLiveQuery(id, 'recorder cleanup')));
        await until(() => __test.activeQueryContexts.size === 0, 'provider cleanup');
      }
    } finally {
      process.chdir(originalCwd);
      await rm(dir, { recursive: true, force: true });
    }
  }
}

import { mkdtemp, readFile, rm, stat, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { AgentRuntime, FelanExtensionAPI } from '@felan-ai/agent-core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createToolServer } from '../src/bridge/mcp-server.js';
import { activateClaudeCodeBridge, __test } from '../src/bridge/index.js';
import { resetCtx } from '../src/bridge/query-state.js';
import { queryClaudeCode } from '../src/cli/query.js';
import { inspectClaudeCodeCli, MINIMUM_CLAUDE_CODE_VERSION } from '../src/index.js';
import type { Query, QueryOptions, SDKMessage } from '../src/sdk/types.js';
import { catalogModelRows } from './upstream/lib/catalog-models.mjs';

const fake = fileURLToPath(new URL('./fixtures/fake-claude.mjs', import.meta.url));
const runtime = { kind: 'host' } as AgentRuntime;
const baseArgs = ['--print', '--input-format', 'stream-json', '--output-format', 'stream-json', '--verbose'];
const supported = [{ value: 'default', resolvedModel: 'claude-opus-5-5' }, { value: 'claude-opus-4-6' }];

describe.skipIf(process.platform === 'win32')('Claude Code CLI', () => {
  let dir: string;
  let log: string;
  const queries: ReturnType<Query>[] = [];

  beforeEach(async () => {
    dir = await mkdtemp(join(tmpdir(), 'felan-cc-query-'));
    log = join(dir, 'fake-cli.jsonl');
    vi.stubEnv('FAKE_CLAUDE_RECORD', log);
  });

  afterEach(async () => {
    for (const query of queries.splice(0)) query.close();
    vi.unstubAllEnvs();
    await rm(dir, { force: true, recursive: true });
  });

  function launch(prompt: Parameters<Query>[0]['prompt'], options: QueryOptions = {}) {
    const query = queryClaudeCode({ prompt, options: { cwd: dir, pathToClaudeCodeExecutable: fake, ...options } });
    queries.push(query);
    return query;
  }

  async function logRows() {
    return (await readFile(log, 'utf8')).trim().split('\n').map(line => JSON.parse(line));
  }

  async function collect(query: ReturnType<Query>): Promise<SDKMessage[]> {
    const messages: SDKMessage[] = [];
    for await (const message of query) messages.push(message);
    return messages;
  }

  it('finds an executable on PATH and accepts the floor and newer major versions', async () => {
    const path = join(process.env.PATH!, 'claude');
    await symlink(fake, path);
    try {
      vi.stubEnv('FAKE_CLAUDE_VERSION', MINIMUM_CLAUDE_CODE_VERSION);
      await expect(inspectClaudeCodeCli(runtime)).resolves.toEqual({ available: true, path, version: '2.1.322' });
      vi.stubEnv('FAKE_CLAUDE_VERSION', '3.0.0');
      await expect(inspectClaudeCodeCli(runtime, { pathToClaudeCodeExecutable: fake }))
        .resolves.toEqual({ available: true, path: fake, version: '3.0.0' });
      await expect(inspectClaudeCodeCli(runtime, { pathToClaudeCodeExecutable: dir }))
        .resolves.toEqual({ available: false, reason: 'pathToClaudeCodeExecutable does not point to an executable file.' });
    } finally {
      await rm(path);
    }
  });

  it('does not start a session if the CLI is too old', async () => {
    vi.stubEnv('FAKE_CLAUDE_VERSION', '2.1.321');
    const reason = 'Claude Code 2.1.321 is older than 2.1.322, the oldest version Felan supports. Update Claude Code.';
    await expect(inspectClaudeCodeCli(runtime, { pathToClaudeCodeExecutable: fake })).resolves.toEqual({ available: false, reason });
    await expect(launch('Do not send').supportedModels()).rejects.toThrow(reason);
    expect((await logRows()).map(row => row.args)).toEqual([['--version'], ['--version']]);
  });

  it('lists models without sending a user message and passes the probe flags', async () => {
    const query = launch((async function* () {})(), { tools: [], strictMcpConfig: true, persistSession: false });
    await expect(query.supportedModels()).resolves.toEqual(supported);
    const rows = await logRows();
    expect(rows.filter(row => row.args).map(row => row.args)).toEqual([
      ['--version'], [...baseArgs, '--tools=', '--strict-mcp-config', '--no-session-persistence'],
    ]);
    expect(rows[1]).toMatchObject({ cwd: expect.any(String) });
    expect(rows.filter(row => row.input).map(row => row.input)).toEqual([
      { type: 'control_request', request_id: expect.any(String), request: { subtype: 'initialize' } },
    ]);
  });

  it('round-trips an isolated prompt with the SDK-equivalent summary options', async () => {
    const settings = { autoMemoryEnabled: false };
    const prompt = 'résumé \n "quotes" and $shell';
    const query = launch(prompt, {
      tools: [], strictMcpConfig: true, settingSources: [], skills: [], persistSession: false, maxTurns: 1,
      settings, systemPrompt: 'Use only the supplied data.', model: 'claude-opus-4-6', debug: true,
    });
    const events = await collect(query);
    expect(events).toContainEqual(expect.objectContaining({ type: 'assistant', message: expect.objectContaining({
      content: [{ type: 'text', text: `Echo: ${prompt}` }],
    }) }));
    expect(events.at(-1)).toMatchObject({ type: 'result', subtype: 'success', result: `Echo: ${prompt}` });
    const [, child, init, user] = await logRows();
    expect(child.args).toEqual([
      ...baseArgs, '--max-turns=1', '--model=claude-opus-4-6', '--debug', '--tools=', '--setting-sources=',
      '--strict-mcp-config', '--no-session-persistence', '--settings', JSON.stringify(settings),
    ]);
    expect(init.input.request).toEqual({ subtype: 'initialize', systemPrompt: ['Use only the supplied data.'], skills: [] });
    expect(user.input).toEqual({
      type: 'user', session_id: '', parent_tool_use_id: null, message: { role: 'user', content: [{ type: 'text', text: prompt }] },
    });
  });

  it('passes named skill and settings-source options through both startup channels', async () => {
    await collect(launch('Summarize', { skills: ['review'], settingSources: ['user', 'local'] }));
    const [, child, init] = await logRows();
    expect(child.args).toEqual([...baseArgs, '--allowedTools=Skill(review)', '--setting-sources=user,local']);
    expect(init.input.request).toEqual({ subtype: 'initialize', skills: ['review'] });
  });

  it('uses the resumed provider options and routes a tool over the configured MCP socket and stdio shim', async () => {
    const handler = vi.fn(async () => ({ toolCallId: 'private', content: [{ type: 'text' as const, text: 'result from Felan' }] }));
    const server = createToolServer('custom-tools', [{
      name: 'lookup', description: 'Lookup', inputSchema: { type: 'object', properties: { query: { type: 'string' } } }, handler,
    }]);
    const settings = { autoMemoryEnabled: true, claudeMdExcludes: ['CLAUDE.md'], includeGitInstructions: false };
    const debugFile = join(dir, 'debug log');
    const query = launch('use a Felan tool', {
      tools: [], permissionMode: 'bypassPermissions', includePartialMessages: true, persistSession: true,
      settings, systemPrompt: { type: 'preset', preset: 'claude_code', append: 'Felan context' }, effort: 'high',
      extraArgs: { model: 'claude-opus-5-5', 'strict-mcp-config': null, 'thinking-display': 'summarized' },
      resume: 'resumed', debug: true, debugFile, mcpServers: { 'custom-tools': server },
    });
    const events = await collect(query);
    expect(handler).toHaveBeenCalledExactlyOnceWith('toolu_fixture');
    expect(events).toContainEqual(expect.objectContaining({ type: 'assistant', message: expect.objectContaining({
      content: [{ type: 'tool_use', id: 'toolu_fixture', name: 'mcp__custom-tools__lookup', input: { query: 'example' } }],
    }) }));
    expect(events.at(-1)).toMatchObject({ type: 'result', session_id: 'resumed', result: 'result from Felan' });
    const rows = await logRows();
    const { args } = rows[1];
    expect(args).toEqual([
      ...baseArgs, '--effort=high', `--debug-file=${debugFile}`, '--resume=resumed', '--tools=', '--mcp-config', expect.any(String),
      '--permission-mode=bypassPermissions', '--include-partial-messages', '--settings', JSON.stringify(settings),
      '--model=claude-opus-5-5', '--strict-mcp-config', '--thinking-display=summarized',
    ]);
    const mcpConfig = JSON.parse(args[args.indexOf('--mcp-config') + 1]);
    expect(mcpConfig).toEqual({ mcpServers: { 'custom-tools': {
      type: 'stdio', command: process.execPath, args: ['--input-type=module', '--eval', expect.any(String), expect.stringMatching(/0\.sock$/)],
      // Above Claude Code's 30-minute idle limit for stdio servers, and a valid timer delay.
      timeout: 604_800_000,
    } } });
    expect(rows[2].input.request).toEqual({ subtype: 'initialize', appendSystemPrompt: 'Felan context' });
    expect(rows.filter(row => row.mcp).map(row => row.mcp)).toEqual(['initialize', 'tools/list', 'tools/call']);
    expect(rows.find(row => row.mcp === 'tools/call').result).not.toHaveProperty('toolCallId');
    await expect(stat(mcpConfig.mcpServers['custom-tools'].args.at(-1)))
      .rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('applies an effort update and interrupts the waiting turn', async () => {
    const query = launch('wait for interrupt', { thinking: { type: 'disabled' } });
    const output = query[Symbol.asyncIterator]();
    await expect(output.next()).resolves.toMatchObject({ value: { type: 'system', subtype: 'init' } });
    await expect(query.applyFlagSettings!({ effortLevel: 'high' })).resolves.toBeUndefined();
    await expect(query.interrupt()).resolves.toBeUndefined();
    await expect(output.next()).resolves.toMatchObject({ value: { type: 'result', result: 'interrupted' } });
    await expect(output.next()).resolves.toEqual({ done: true, value: undefined });
    const rows = await logRows();
    expect(rows[1].args).toEqual([...baseArgs, '--thinking=disabled']);
    expect(rows.flatMap(row => row.input?.request ?? [])).toEqual([
      { subtype: 'initialize' }, { subtype: 'apply_flag_settings', settings: { effortLevel: 'high' } }, { subtype: 'interrupt' },
    ]);
  });

  it('drops a buffered CLI result delivered after the replacement stream starts', async () => {
    resetCtx();
    __test.resetSharedSession();
    function deferred() {
      let resolve: () => void;
      const promise = new Promise<void>(done => { resolve = done; });
      return { promise, resolve };
    }
    const buffered = deferred();
    const release = deferred();
    const drained = deferred();
    const replacementStarted = deferred();
    let count = 0;
    __test.setQuery(request => {
      const original = count++ === 0;
      const cli = launch(request.prompt, { ...request.options, env: { ...request.options.env, FAKE_CLAUDE_MODE: 'rewrite-buffered-result' } });
      return {
        ...cli,
        async *[Symbol.asyncIterator]() {
          try {
            for await (const message of cli) {
              if (original && message.type === 'result') {
                buffered.resolve();
                await release.promise;
              } else if (!original && message.type === 'system') {
                replacementStarted.resolve();
                await drained.promise;
              }
              yield message;
            }
          } finally {
            if (original) drained.resolve();
          }
        },
      };
    });
    try {
      let provider;
      activateClaudeCodeBridge({
        on() {}, registerProvider(_name, config) { provider = config; },
      } as unknown as FelanExtensionAPI, {
        settings: {}, agentDir: dir, supportedModels: catalogModelRows,
      });
      const systemPrompt = 'CLI rewrite test instructions.';
      __test.promptCaptures.record(systemPrompt, { custom: systemPrompt, contextFiles: [], skills: [] });
      const input = {
        systemPrompt,
        messages: [{ role: 'user' as const, content: 'Look it up.', timestamp: 0 }],
        tools: [{ name: 'lookup', description: 'Look up', parameters: { type: 'object' as const, properties: {} } }],
      };
      const model = provider.models[0];
      const asked = await provider.streamSimple(model, input, { sessionId: 'cli-rewritten' }).result();
      expect(asked.stopReason).toBe('toolUse');
      await buffered.promise;
      __test.markRebuildForSession('cli-rewritten', 'session_compact');
      const replacement = provider.streamSimple(model, { ...input, messages: [
        ...input.messages, asked,
        { role: 'toolResult', toolCallId: 'toolu_rewrite', toolName: 'lookup', content: [{ type: 'text', text: 'found' }], isError: false, timestamp: 0 },
      ] }, { sessionId: 'cli-rewritten' });
      await replacementStarted.promise;
      expect(count).toBe(2);
      release.resolve();
      const events = [];
      for await (const event of replacement) events.push(event);
      expect((await replacement.result()).content).toEqual([{ type: 'text', text: 'Current answer.' }]);
      expect(events.filter(event => event.type === 'text_delta').map(event => event.delta)).toEqual(['Current answer.']);
    } finally {
      release.resolve();
      __test.setQuery(null);
      __test.resetSharedSession();
    }
  });

  function issue(detail: string) {
    return `Claude Code 2.1.332 did not accept Felan's options: ${detail}.\n`
      + 'Claude models are unavailable in Felan until this is fixed. Other providers still work.\n'
      + 'Please report it: https://github.com/felan-ai/felan/issues/new';
  }

  it('reports the exact options rejection with the CLI version and sanitized stderr', async () => {
    const stderr = vi.fn();
    const query = launch('Do not send', { extraArgs: { 'unknown-option': null }, stderr });
    const message = issue('error: unknown option \'--unknown-option\'');
    await expect(query.supportedModels()).rejects.toMatchObject({ message });
    await expect(collect(query)).rejects.toMatchObject({ message });
    expect(stderr.mock.calls.flat().join('')).toContain('more diagnostics');
    expect((await logRows()).filter(row => row.input)).toEqual([]);
  });

  it.each([
    ['exit-early', 'Claude exited before startup'],
    ['invalid-json', 'expected a stream-JSON message'],
    ['invalid-models', 'initialize returned an invalid model list'],
  ])('reports an incompatible startup (%s)', async (mode, detail) => {
    vi.stubEnv('FAKE_CLAUDE_MODE', mode);
    await expect(launch('Do not send').supportedModels()).rejects.toMatchObject({ message: issue(detail) });
  });

  it('drops unknown message types and blank lines mid-turn and still forwards the result', async () => {
    vi.stubEnv('FAKE_CLAUDE_MODE', 'unknown-turn-message');
    const events = await collect(launch('Summarize'));
    expect(events.map(event => event.type)).toEqual([
      'system', 'stream_event', 'stream_event', 'stream_event', 'stream_event', 'stream_event', 'assistant', 'result',
    ]);
    expect(events.at(-1)).toMatchObject({ type: 'result', result: 'Echo: Summarize' });
  });

  it.each([
    ['malformed-assistant', 'unrecognized stream-JSON message'],
    ['malformed-control-request', 'invalid control request'],
    ['non-string-type', 'unrecognized stream-JSON message'],
  ])('rejects invalid messages mid-turn (%s)', async (mode, detail) => {
    vi.stubEnv('FAKE_CLAUDE_MODE', mode);
    await expect(collect(launch('Summarize'))).rejects.toMatchObject({ message: issue(detail) });
  });

  it('honors abort, closes stdin, and kills a CLI that does not respond to SIGTERM', async () => {
    vi.stubEnv('FAKE_CLAUDE_MODE', 'ignore-signals');
    const controller = new AbortController();
    const query = launch('wait for interrupt', { signal: controller.signal });
    const output = query[Symbol.asyncIterator]();
    await output.next();
    const rows = await logRows();
    const { pid } = rows[1];
    controller.abort();
    await expect(output.next()).rejects.toMatchObject({ name: 'AbortError' });
    await vi.waitFor(() => expect(() => process.kill(pid, 0)).toThrow('ESRCH'), { timeout: 8_000 });
    expect(await logRows()).toContainEqual({ signal: 'SIGTERM' });
  });
});

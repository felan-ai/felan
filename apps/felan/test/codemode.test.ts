import { mkdtemp, mkdir, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  HostAgentRuntime,
  ModelRuntime,
  SessionManager,
  SettingsManager,
  createAgentCoreSession,
  createAssistantMessageEventStream,
  getCurrentSystemMessage,
  getCurrentTools,
  type AgentSession,
  type AssistantMessage,
  type InlineExtension,
  type StreamFunction,
} from '@felan-ai/agent-core';
import { Type } from 'typebox';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createLocalCodemodeExtension } from '../src/providers/codemode.js';
import { builtinExtensionPackages } from '../src/providers/extensions.js';
import { composeLocalSession } from './fixtures/local-composition.js';
import type { LocalCodemodeMode } from '../src/providers/settings.js';

const temporaryPaths: string[] = [];
const cleanup: (() => void | Promise<void>)[] = [];
const codingTools = ['read', 'bash', 'edit', 'write', 'grep', 'find', 'ls'];
type OfflineContext = Parameters<ModelRuntime['streamSimple']>[1];

afterEach(async () => {
  try {
    for (const dispose of cleanup.splice(0).reverse()) await dispose();
  } finally {
    vi.restoreAllMocks();
    await Promise.all(temporaryPaths.splice(0).map((path) => rm(path, { force: true, recursive: true })));
  }
});

describe('local codemode composition', () => {
  it('does not construct an extension when disabled', () => {
    expect(createLocalCodemodeExtension('off')).toBeUndefined();
  });

  it.each([undefined, 'off', 'on', 'only'] as const)(
    'uses settings mode %s in the actual root runtime and model-facing loadout',
    async (mode) => {
      const fixture = await harness(mode);
      const contexts = fixture.respond();
      const runtime = await fixture.rootRuntime();
      await runtime.session.bindExtensions({ mode: 'print' });
      await runtime.session.prompt('Inspect without contacting a provider');

      const enabled = mode === 'on' || mode === 'only';
      const expected = [...codingTools, ...(enabled ? ['codemode'] : [])];
      expect(runtime.session.getActiveToolNames().sort()).toEqual(expected.sort());
      expect(runtime.session.agent.state.tools.map((tool) => tool.name).sort()).toEqual(expected.sort());
      expect(contexts).toHaveLength(1);
      expect(declaredNames(contexts[0]!)).toEqual(mode === 'only' ? ['codemode'] : expected.sort());
      const extensions = runtime.session.resourceLoader.getExtensions().extensions;
      const codemodePath = '<inline:@felan-ai/felan/codemode>';
      expect(extensions.filter((extension) => extension.path === codemodePath)).toHaveLength(enabled ? 1 : 0);
      expect(extensions.some((extension) => extension.path.startsWith('<inline:@felan-ai/ext-'))).toBe(false);
      expect(runtime.composition.toolPolicy?.trustedInlinePaths.includes(codemodePath)).toBe(enabled);
      const section = codemodeSection(contexts[0]!);
      if (mode === 'only') expect(section).toContain('### `read`');
      else expect(section).toBeUndefined();
      if (enabled) {
        const declaration = getCurrentTools(contexts[0]!.messages).find((tool) => tool.name === 'codemode')!;
        expect(declaration.description).toContain('`codemode` section');
        expect(declaration.description).not.toContain('`models`');
        expect(declaration.description).not.toContain('### `read`');
        if (mode === 'on') {
          const read = getCurrentTools(contexts[0]!.messages).find((tool) => tool.name === 'read')!;
          expect(read.description).toContain('tools.read(args)');
          expect(read.description).toContain('resolves to `string | { data: string;');
          expect(read.description).toContain('type: "image"');
        }
      }
    },
  );

  it.each(['off', 'on', 'only'] as const)('recomposes a resumed root using current mode %s', async (mode) => {
    const fixture = await harness('off');
    const contexts = fixture.respond();
    const initial = await fixture.rootRuntime();
    await initial.session.bindExtensions({ mode: 'print' });
    await initial.session.prompt('Persist this offline session');
    const sessionFile = initial.session.sessionFile!;
    const sessionId = initial.session.sessionId;
    await fixture.settings(mode);
    await initial.dispose();

    const resumed = await fixture.rootRuntime(SessionManager.open(sessionFile));
    await resumed.session.bindExtensions({ mode: 'print' });
    await resumed.session.prompt('Resume this offline session');

    expect(resumed.session.sessionId).toBe(sessionId);
    expect(resumed.session.messages.some((message) => message.role === 'user'
      && textContent(message.content).includes('Persist this offline session'))).toBe(true);
    expect(declaredNames(contexts.at(-1)!)).toEqual(mode === 'only'
      ? ['codemode'] : [...codingTools, ...(mode === 'on' ? ['codemode'] : [])].sort());
    expect(resumed.session.getActiveToolNames().filter((name) => name === 'codemode'))
      .toHaveLength(mode === 'off' ? 0 : 1);
  });

  it('snapshots the mode until the next provider composition', async () => {
    const fixture = await harness('on');
    const contexts = fixture.respond();
    const runtime = await fixture.rootRuntime();
    await runtime.session.bindExtensions({ mode: 'print' });
    await fixture.settings('only');
    await runtime.session.settingsManager.reload();
    await runtime.session.prompt('Keep the original mode');
    expect(declaredNames(contexts.at(-1)!)).toEqual([...codingTools, 'codemode'].sort());

    const replacement = await fixture.rootRuntime();
    await replacement.session.bindExtensions({ mode: 'print' });
    await replacement.session.prompt('Use the newly configured mode');
    expect(declaredNames(contexts.at(-1)!)).toEqual(['codemode']);
  });
});

describe('native codemode offline execution', () => {
  it('waits for a pending namespace during the script and applies nested tool hooks', async () => {
    const fixture = await harness('only');
    const namespace = { name: 'late_fixture' };
    let connect!: () => void;
    const connecting = new Promise<void>((resolve) => { connect = resolve; });
    const execute = vi.fn(async () => ({ content: [{ type: 'text' as const, text: 'Ready' }], details: {} }));
    const blockedCall = vi.fn();
    const contexts = fixture.respond(`// @options: {"timeout_ms": 15000}
      text(await tools.late_fixture__echo({}));
      try { await tools.late_fixture__blocked({}); } catch (error) { text(error.message); }
    `);
    const session = await fixture.nativeSession('only', [{
      name: 'offline-pending', factory: (pi) => {
        pi.registerPendingNamespace(namespace, connecting.then(() => {
          for (const name of ['echo', 'blocked']) {
            pi.registerTool({
              name: `${namespace.name}__${name}`, label: name, description: `${name} fixture`,
              namespace, exposure: 'codemode', parameters: Type.Object({}), execute,
            });
          }
        }));
        pi.on('tool_call', (event) => {
          if (event.toolName !== 'late_fixture__blocked') return;
          blockedCall(event.parentToolCallId);
          return { block: true, reason: 'Offline policy denied late tool' };
        });
      },
    }]);
    expect(session.getCallableToolNames()).not.toContain('late_fixture__echo');
    const unsubscribe = session.subscribe((event) => {
      if (event.type === 'tool_execution_update' && event.toolName === 'codemode'
        && event.partialResult?.details?.calls?.[0]?.status === 'running') connect();
    });
    try {
      await session.prompt('Call a tool while its namespace is connecting');
    } finally {
      unsubscribe();
    }

    expect(codemodeSection(contexts[0]!)).toContain('late_fixture (connecting:');
    expect(declaredNames(contexts[0]!)).toEqual(['codemode']);
    const result = scriptResult(session);
    expect(result.isError).toBe(false);
    expect(textContent(result.content)).toContain('Ready');
    expect(textContent(result.content)).toContain('Offline policy denied late tool');
    expect(execute).toHaveBeenCalledOnce();
    expect(blockedCall).toHaveBeenCalledExactlyOnceWith('script-1');
    expect(result.nestedCalls).toMatchObject({ complete: true, calls: [
      { id: 'script-1/1', name: 'late_fixture__echo', status: 'ok' },
      { id: 'script-1/2', name: 'late_fixture__blocked', status: 'error' },
    ] });
    await session.prompt('Inspect the connected namespace');
    expect(codemodeSection(contexts.at(-1)!)).toContain('late_fixture');
    expect(codemodeSection(contexts.at(-1)!)).not.toContain('late_fixture (connecting:');
  });

  it('keeps model-only tools directly declared but unavailable to scripts in only mode', async () => {
    const fixture = await harness('only');
    const contexts = fixture.respond();
    const session = await fixture.nativeSession('only', [{
      name: 'offline-model-only', factory: (pi) => pi.registerTool({
        name: 'model_only_fixture', label: 'Model only', description: 'Direct-only fixture',
        exposure: 'model-only', parameters: Type.Object({}),
        execute: async () => ({ content: [{ type: 'text', text: 'Done' }], details: {} }),
      }),
    }]);
    await session.prompt('Inspect declarations');
    expect(declaredNames(contexts[0]!)).toEqual(['codemode', 'model_only_fixture']);
    expect(session.getCallableToolNames()).not.toContain('model_only_fixture');
  });

  it('runs nested calls through blocking/result hooks and retains an audit without leaking nested output', async () => {
    const fixture = await harness('only');
    const structured = vi.fn(async () => ({
      content: [{ type: 'text' as const, text: 'PRIVATE nested text' }],
      structuredContent: { count: 7 }, details: {},
    }));
    const blocked = vi.fn(async () => ({ content: [{ type: 'text' as const, text: 'must not run' }], details: {} }));
    const calls: { toolName: string; toolCallId: string; parentToolCallId?: string }[] = [];
    const results: { toolName: string; toolCallId: string; parentToolCallId?: string; isError: boolean }[] = [];
    const extension: InlineExtension = {
      name: 'offline-audit', factory: (pi) => {
        pi.registerTool({
          name: 'structured', label: 'structured', description: 'Count fixture', parameters: Type.Object({}),
          outputSchema: Type.Object({ count: Type.Number() }), execute: structured,
        });
        pi.registerTool({
          name: 'blocked', label: 'blocked', description: 'Blocked fixture', parameters: Type.Object({}), execute: blocked,
        });
        pi.on('tool_call', (event) => {
          calls.push(event);
          if (event.toolName === 'blocked') return { block: true, reason: 'Offline policy denied' };
        });
        pi.on('tool_result', (event) => {
          results.push(event);
          if (event.toolName === 'structured') return { structuredContent: { count: 9 } };
        });
      },
    };
    const contexts = fixture.respond(`
      const value = await tools.structured({});
      text({ count: value.count, type: typeof value });
      try { await tools.blocked({}); } catch (error) { text(error.message); }
    `);
    const session = await fixture.nativeSession('only', [extension]);
    await session.prompt('Run the audited script');

    expect(structured).toHaveBeenCalledOnce();
    expect(blocked).not.toHaveBeenCalled();
    expect(calls).toMatchObject([
      { toolName: 'codemode', toolCallId: 'script-1' },
      { toolName: 'structured', toolCallId: 'script-1/1', parentToolCallId: 'script-1' },
      { toolName: 'blocked', toolCallId: 'script-1/2', parentToolCallId: 'script-1' },
    ]);
    expect(results).toContainEqual(expect.objectContaining({
      toolName: 'structured', parentToolCallId: 'script-1', isError: false,
    }));
    const result = scriptResult(session);
    expect(result.isError).toBe(false);
    expect(textContent(result.content)).toContain('{"count":9,"type":"object"}');
    expect(textContent(result.content)).toContain('Offline policy denied');
    expect(result.nestedCalls).toMatchObject({ complete: true, calls: [
      { id: 'script-1/1', name: 'structured', status: 'ok', arguments: {} },
      { id: 'script-1/2', name: 'blocked', status: 'error', error: 'Offline policy denied' },
    ] });
    expect(session.sessionManager.getEntries()).toContainEqual(expect.objectContaining({ type: 'message', message: result }));
    expect(session.messages.filter((message) => message.role === 'toolResult')).toHaveLength(1);
    expect(contexts).toHaveLength(2);
    expect(JSON.stringify(contexts[1]!.messages)).not.toContain('PRIVATE nested text');
  });

  it('returns plain nested text when a tool has no output schema', async () => {
    const fixture = await harness('on');
    const execute = vi.fn(async () => ({
      content: [{ type: 'text' as const, text: 'plain output' }], structuredContent: { count: 7 }, details: {},
    }));
    fixture.respond('const value = await tools.plain({}); return { value, type: typeof value };');
    const session = await fixture.nativeSession('on', [{
      name: 'offline-plain', factory: (pi) => pi.registerTool({
        name: 'plain', label: 'plain', description: 'Plain fixture', parameters: Type.Object({}), execute,
      }),
    }]);
    await session.prompt('Run the plain script');
    expect(textContent(scriptResult(session).content)).toContain('{"value":"plain output","type":"string"}');
    expect(execute).toHaveBeenCalledOnce();
  });

  it('separates multiple text items from captured console output', async () => {
    const fixture = await harness('only');
    fixture.respond('text("first"); console.log("debug one"); text("second"); console.warn("debug two");');
    const session = await fixture.nativeSession('only');
    await session.prompt('Format output items');

    const output = textContent(scriptResult(session).content);
    expect(output).toContain('==> text 1/2 <==\nfirst');
    expect(output).toContain('==> text 2/2 <==\nsecond');
    expect(output).toContain('<console_output>\ndebug one\ndebug two\n</console_output>');
  });

  it('omits the models namespace from script globals as well as declarations', async () => {
    const fixture = await harness('only');
    fixture.respond('return { models: typeof models, tools: typeof tools };');
    const session = await fixture.nativeSession('only');
    await session.prompt('Inspect globals');
    expect(textContent(scriptResult(session).content)).toContain('{"models":"undefined","tools":"object"}');
  });

  it.each(['on', 'only'] as const)('discovers tools, resolves aliases, and reports unknown members in mode %s', async (mode) => {
    const fixture = await harness(mode);
    fixture.respond(`
      text({ read: "read" in tools, missing: "missing_fixture" in tools, alias: tools.Read === tools.read });
      text(await api("read"));
      try { tools.missing_fixture; } catch (error) { text(error.message); }
    `);
    const session = await fixture.nativeSession(mode);
    await session.prompt('Discover callable tools');

    const result = scriptResult(session);
    expect(result.isError).toBe(false);
    const output = textContent(result.content);
    expect(output).toContain('{"read":true,"missing":false,"alias":true}');
    expect(output).toContain('tools.read(args:');
    expect(output).toContain('tools.missing_fixture does not exist');
    expect(output).toContain('api("missing_fixture")');
    expect(result.nestedCalls).toBeUndefined();
  });

  it('returns valid images with their signature-derived MIME type', async () => {
    const fixture = await harness('only');
    const data = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/gT0AAAAASUVORK5CYII=';
    fixture.respond(`image({ type: "image", data: ${JSON.stringify(data)}, mimeType: "image/jpeg" });`);
    const session = await fixture.nativeSession('only');
    await session.prompt('Return an image');

    const result = scriptResult(session);
    expect(result.isError).toBe(false);
    expect(result.content).toContainEqual({ type: 'image', data, mimeType: 'image/png' });
    const savedImage = result.content.find((part) => part.type === 'text' && part.text.startsWith('[Image saved to '));
    expect(savedImage?.type).toBe('text');
    if (savedImage?.type !== 'text') throw new Error('Expected Pi to save the codemode image');
    const path = savedImage.text.match(/^\[Image saved to (.+) \(image\/png,/u)?.[1];
    expect(path).toBeDefined();
    if (!path) throw new Error('Expected a path for the codemode image output');
    try {
      expect((await stat(path)).isFile()).toBe(true);
      if (process.platform !== 'win32') expect((await stat(path)).mode & 0o777).toBe(0o600);
    } finally {
      await rm(path, { force: true });
    }
  });

  it.each(['not-base64!', 'aGVsbG8='])('rejects invalid image data %s', async (data) => {
    const fixture = await harness('only');
    fixture.respond(`image({ type: "image", data: ${JSON.stringify(data)}, mimeType: "image/png" });`);
    const session = await fixture.nativeSession('only');
    await session.prompt('Reject an invalid image');

    const result = scriptResult(session);
    expect(result.isError).toBe(true);
    expect(result.content.some((part) => part.type === 'image')).toBe(false);
    expect(textContent(result.content)).toContain('TypeError');
  });

  it.each(['on', 'only'] as const)('cannot bypass inspection filtering in mode %s', async (mode) => {
    const fixture = await harness(mode);
    const write = vi.spyOn(fixture.runtime, 'writeFile');
    const exec = vi.spyOn(fixture.runtime, 'exec');
    const shell = vi.spyOn(fixture.runtime, 'shell');
    fixture.respond(`
      for (const name of ['write', 'edit', 'bash']) {
        try { await tools[name]({ path: 'forbidden.txt', content: 'bad', command: 'echo bad' }); text(name + ':ran'); }
        catch { text(name + ':unavailable'); }
      }
      return ALL_TOOLS.map(tool => tool.name);
    `);
    const session = await fixture.nativeSession(mode);
    session.setActiveToolsByName(['read', 'grep', 'find', 'ls', 'codemode']);
    await session.prompt('Try forbidden nested calls');

    const result = scriptResult(session);
    expect(result.isError).toBe(false);
    for (const name of ['write', 'edit', 'bash']) {
      expect(session.getCallableToolNames()).not.toContain(name);
      expect(textContent(result.content)).toContain(`${name}:unavailable`);
    }
    expect(textContent(result.content)).toContain('"read"');
    expect(result.nestedCalls).toBeUndefined();
    expect(write).not.toHaveBeenCalled();
    expect(exec).not.toHaveBeenCalled();
    expect(shell).not.toHaveBeenCalled();
  });

  it.each(['on', 'only'] as const)('does not resurrect an empty active loadout on prompt in mode %s', async (mode) => {
    const fixture = await harness(mode);
    const contexts = fixture.respond();
    const session = await fixture.nativeSession(mode);
    await session.prompt('Inspect the default tools');
    if (mode === 'only') expect(codemodeSection(contexts[0]!)).toBeDefined();
    session.setActiveToolsByName([]);
    await session.prompt('Synthesize without tools');
    expect(contexts).toHaveLength(2);
    expect(declaredNames(contexts[1]!)).toEqual([]);
    expect(codemodeSection(contexts[1]!)).toBeUndefined();
    expect(session.getActiveToolNames()).toEqual([]);
    expect(session.agent.state.tools).toEqual([]);
    expect(session.getCallableToolNames()).toEqual([]);
  });

  it('propagates session cancellation to a running nested tool', async () => {
    const fixture = await harness('only');
    let nestedSignal: AbortSignal | undefined;
    const cancelled = vi.fn();
    fixture.respond('await tools.wait({}); return "must not complete";');
    const session = await fixture.nativeSession('only', [{
      name: 'offline-cancellation', factory: (pi) => pi.registerTool({
        name: 'wait', label: 'wait', description: 'Wait for cancellation', parameters: Type.Object({}),
        execute: async (_id, _input, signal) => {
          if (!signal) throw new Error('Expected a nested cancellation signal');
          nestedSignal = signal;
          return new Promise<{ content: { type: 'text'; text: string }[]; details: Record<string, never> }>((resolve) => {
            signal.addEventListener('abort', () => {
              cancelled();
              resolve({ content: [{ type: 'text', text: 'cancelled' }], details: {} });
            }, { once: true });
          });
        },
      }),
    }]);
    const prompt = session.prompt('Run until aborted');
    try {
      await vi.waitFor(() => expect(nestedSignal).toBeDefined());
    } finally {
      await session.abort();
      await prompt;
    }
    expect(nestedSignal!.aborted).toBe(true);
    expect(cancelled).toHaveBeenCalledOnce();
    expect(session.agent.state.isStreaming).toBe(false);
    expect(session.messages.some((message) => message.role === 'toolResult'
      && textContent(message.content).includes('must not complete'))).toBe(false);
  });
});

async function harness(mode?: LocalCodemodeMode) {
  const root = await mkdtemp(join(tmpdir(), 'felan-codemode-'));
  temporaryPaths.push(root);
  const cwd = join(root, 'workspace');
  const agentDir = join(root, 'agent');
  await Promise.all([mkdir(cwd), mkdir(agentDir)]);
  const settings = async (selected?: LocalCodemodeMode) => writeFile(join(agentDir, 'settings.json'), JSON.stringify({
    builtinExtensions: Object.fromEntries(Object.keys(builtinExtensionPackages).map((name) => [name, false])),
    ...(selected === undefined ? {} : { codemode: { mode: selected } }),
  }));
  await settings(mode);
  const modelRuntime = await ModelRuntime.create({ authPath: join(agentDir, 'auth.json'), modelsPath: null });
  const model = modelRuntime.getModel('openai-codex', 'gpt-5.6-luna');
  if (!model) throw new Error('Expected built-in offline test model');
  vi.spyOn(modelRuntime, 'hasConfiguredAuth').mockReturnValue(true);
  vi.spyOn(modelRuntime, 'checkAuth').mockResolvedValue({ type: 'api_key' });
  const streaming = vi.spyOn(modelRuntime, 'streamSimple').mockImplementation(() => {
    throw new Error('No provider stream is allowed in offline codemode tests');
  });
  const runtime = new HostAgentRuntime(cwd, {
    agentDir, sessionStorageRoot: join(root, 'session-storage'), agentStorageRoot: join(root, 'agent-storage'),
  });
  return {
    model, modelRuntime, runtime, settings,
    respond(code?: string) {
      const contexts: OfflineContext[] = [];
      let request = 0;
      streaming.mockImplementation((activeModel, context) => {
        contexts.push(context);
        request += 1;
        const message = assistantMessage(activeModel);
        if (code !== undefined && request === 1) {
          message.content = [{ type: 'toolCall', id: 'script-1', name: 'codemode', arguments: { code } }];
          message.stopReason = 'toolUse';
        }
        return assistantStream(message);
      });
      return contexts;
    },
    async rootRuntime(sessionManager?: SessionManager) {
      const local = await composeLocalSession({
        cwd, agentDir, homeDir: root, modelRuntime, model,
        runtimeFactory: (request) => new HostAgentRuntime(request.cwd, request),
        ...(sessionManager === undefined ? {} : { sessionManager }),
      });
      cleanup.push(() => local.dispose());
      return local;
    },
    async nativeSession(selected: Exclude<LocalCodemodeMode, 'off'>, extensions: InlineExtension[] = []) {
      const extension = createLocalCodemodeExtension(selected)!;
      const { session } = await createAgentCoreSession({
        runtime, modelRuntime, model, agentDir, sessionManager: SessionManager.inMemory(cwd),
        settingsManager: SettingsManager.inMemory(), extensionPackages: [],
        importExtension: async () => { throw new Error('No extension packages expected'); },
        inlineExtensions: [extension, ...extensions],
      });
      cleanup.push(() => session.dispose());
      await session.bindExtensions({ mode: 'print' });
      return session;
    },
  };
}

function declaredNames(context: OfflineContext): string[] {
  return getCurrentTools(context.messages).map((tool) => tool.name).sort();
}

function codemodeSection(context: OfflineContext): string | undefined {
  return getCurrentSystemMessage(context.messages)?.sections?.codemode ?? undefined;
}

function scriptResult(session: AgentSession) {
  const result = session.messages.find((message) => message.role === 'toolResult' && message.toolName === 'codemode');
  if (!result || result.role !== 'toolResult') throw new Error('Expected codemode tool result');
  return result;
}

function textContent(content: string | readonly { type: string; text?: string }[]): string {
  return typeof content === 'string' ? content
    : content.filter((part) => part.type === 'text').map((part) => part.text ?? '').join('\n');
}

function assistantMessage(model: Parameters<StreamFunction>[0]): AssistantMessage {
  return {
    role: 'assistant', content: [{ type: 'text', text: 'Done' }],
    api: model.api, provider: model.provider, model: model.id,
    usage: {
      input: 1, output: 1, cacheRead: 0, cacheWrite: 0, totalTokens: 2,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
    },
    stopReason: 'stop', timestamp: Date.now(),
  };
}

function assistantStream(message: AssistantMessage) {
  const stream = createAssistantMessageEventStream();
  queueMicrotask(() => {
    stream.push({ type: 'start', partial: { ...message, content: [], stopReason: 'pending' } });
    stream.push({ type: 'done', reason: message.stopReason === 'toolUse' ? 'toolUse' : 'stop', message });
  });
  return stream;
}

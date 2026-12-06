import { chmod, copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgyEvent, AgyProcess, ParkedCall, ToolBridge } from '../src/contracts.js';
import { startAgy } from '../src/process.js';
import { bridgeTools, writeSessionFiles } from '../src/session-files.js';
import { createToolBridge } from '../src/tool-bridge.js';

describe.skipIf(process.platform === 'win32')('fake agy MCP process', () => {
  let dir: string;
  let logPath: string;
  let executable: string;
  let bridge: ToolBridge;
  let child: AgyProcess | undefined;
  let events: AgyEvent[];
  let calls: ParkedCall[];

  beforeEach(async () => {
    dir = await mkdtemp(join(tmpdir(), 'felan-agy-provider-'));
    logPath = join(dir, 'events.ndjson');
    executable = join(dir, 'fake-agy');
    await copyFile(new URL('./fixtures/fake-agy-mcp.mjs', import.meta.url), executable);
    await chmod(executable, 0o755);
    vi.stubEnv('FAKE_AGY_LOG', logPath);
    bridge = await createToolBridge();
    events = [];
    calls = [];
  });

  afterEach(async () => {
    await child?.stop();
    child = undefined;
    await bridge?.close();
    vi.unstubAllEnvs();
    await rm(dir, { recursive: true, force: true });
  });

  async function launch() {
    const tools = bridgeTools([{ name: 'read-file', description: 'Read a file', parameters: { type: 'object', properties: { path: { type: 'string' } } } }]);
    bridge.setTools(tools);
    bridge.onCall(call => calls.push(call));
    const files = await writeSessionFiles({ dir: join(dir, 'session'), nodePath: process.execPath, socketPath: bridge.socketPath, systemPrompt: 'Test instructions', tools });
    child = startAgy({ executable, cwd: files.dir, model: 'fake-model', agent: 'felan', settingsJson: files.settingsJson, onEvent: event => events.push(event) });
    await vi.waitFor(() => expect(events.some(event => event.kind === 'init')).toBe(true), { timeout: 15_000, interval: 25 });
    return child;
  }

  async function log() {
    return (await readFile(logPath, 'utf8')).trim().split('\n').map(line => JSON.parse(line) as Record<string, unknown>);
  }

  it.each([false, true])('holds the real MCP call until a result with isError=%s is returned', async (isError) => {
    const process = await launch();
    process.send('fake:tool');
    await vi.waitFor(() => expect(calls).toHaveLength(1), { timeout: 15_000, interval: 25 });
    expect(calls[0]).toMatchObject({ tool: { name: 'read-file' }, arguments: { path: 'example.txt' } });
    expect(bridge.pending()).toEqual([calls[0]!.id]);
    expect(events.some(event => event.kind === 'result')).toBe(false);
    expect((await log()).filter(entry => entry.event === 'reply')).toHaveLength(0);
    expect(bridge.reply(calls[0]!.id, { text: 'tool output', isError })).toBe(true);
    await vi.waitFor(() => expect(events.some(event => event.kind === 'result')).toBe(true), { timeout: 15_000, interval: 25 });
    const entries = await log();
    expect(entries.filter(entry => entry.event === 'call')).toHaveLength(1);
    expect(entries.filter(entry => entry.event === 'reply')).toEqual([
      expect.objectContaining({ reply: expect.objectContaining({ result: { content: [{ type: 'text', text: 'tool output' }], isError } }) }),
    ]);
    expect(events.find(event => event.kind === 'result')).toMatchObject({ result: { response: `tool ${isError ? 'error' : 'ok'}: tool output` } });
    expect(bridge.pending()).toEqual([]);
  });
});

describe.skipIf(process.platform === 'win32')('Antigravity provider', () => {
  let dir: string;
  let executable: string;
  let logPath: string;
  let provider: import('../src/provider.js').AntigravityProvider;
  const entry = { id: 'fake-model', name: 'Fake model', tiers: {} };
  const model = { id: 'fake-model', name: 'Fake model', api: 'antigravity', provider: 'antigravity', baseUrl: '', reasoning: false, input: ['text'], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 100_000, maxTokens: 4096 } as import('@felan-ai/agent-core').Model<import('@felan-ai/agent-core').Api>;
  const tools = [{ name: 'read-file', description: 'Read a file', parameters: { type: 'object', properties: { path: { type: 'string' } } } }] as unknown as NonNullable<import('@felan-ai/agent-core').Context['tools']>;
  const user = (content: string): import('@felan-ai/agent-core').UserMessage => ({ role: 'user', content, timestamp: 0 });
  const context = (messages: import('@felan-ai/agent-core').Context['messages'], systemPrompt = 'Instructions') => ({ messages, systemPrompt, tools });
  const run = (input: import('@felan-ai/agent-core').Context, options: import('@felan-ai/agent-core').SimpleStreamOptions = { sessionId: 'session' }) => provider.streamSimple(model, input, options).result();
  const records = async () => (await readFile(logPath, 'utf8')).trim().split('\n').map(line => JSON.parse(line) as Record<string, unknown>);

  beforeEach(async () => {
    dir = await mkdtemp(join(tmpdir(), 'felan-agy-provider-'));
    logPath = join(dir, 'events.ndjson');
    executable = join(dir, 'fake-agy');
    await copyFile(new URL('./fixtures/fake-agy-mcp.mjs', import.meta.url), executable);
    await chmod(executable, 0o755);
    vi.stubEnv('FAKE_AGY_LOG', logPath);
    const { createAntigravityProvider } = await import('../src/provider.js');
    provider = createAntigravityProvider({ executable, agentDir: dir, models: [entry, { id: 'other-model', name: 'Other model', tiers: {} }], timings: { initMs: 15_000, silenceMs: 30_000, toolStepGraceMs: 100 } });
  });
  afterEach(async () => {
    await provider?.dispose();
    vi.unstubAllEnvs();
    await rm(dir, { recursive: true, force: true });
  });

  it('streams text and uses per-step usage for continued turns', async () => {
    const first = await run(context([user('hello')]));
    expect(first).toMatchObject({ stopReason: 'stop', content: [{ type: 'text', text: 'response 1' }], usage: { input: 10, output: 6, reasoning: 2, cacheRead: 3 } });
    const second = await run(context([user('hello'), first, user('follow up')]));
    expect(second).toMatchObject({ stopReason: 'stop', content: [{ type: 'text', text: 'response 2' }], usage: { input: 10, output: 6 } });
    const log = await records();
    expect(log.filter(item => item.event === 'start')).toHaveLength(1);
    expect(log.filter(item => item.event === 'prompt').map(item => item.prompt)).toEqual(['hello', 'follow up']);
  });

  it.each([false, true])('returns the exact parked tool result with isError=%s', async isError => {
    const ask = user('fake:tool');
    const first = await run(context([ask]));
    expect(first.stopReason).toBe('toolUse');
    const call = first.content.find(block => block.type === 'toolCall');
    if (!call || call.type !== 'toolCall') throw new Error('Expected a tool call');
    expect(call).toMatchObject({ name: 'read-file', arguments: { path: 'example.txt' } });
    const execute = vi.fn(() => 'execution output');
    const text = isError ? 'denied by Felan' : execute();
    const result: Extract<import('@felan-ai/agent-core').Message, { role: 'toolResult' }> = {
      role: 'toolResult', toolCallId: call.id, toolName: call.name, content: [{ type: 'text', text }], isError, timestamp: 1,
    };
    const resumed = await run(context([ask, first, result]));
    expect(resumed).toMatchObject({ stopReason: 'stop', content: [{ type: 'text', text: `tool ${isError ? 'error' : 'ok'}: ${text}` }] });
    expect(execute).toHaveBeenCalledTimes(isError ? 0 : 1);
    const log = await records();
    expect(log.filter(item => item.event === 'call')).toHaveLength(1);
    expect(log.filter(item => item.event === 'reply')).toEqual([expect.objectContaining({ reply: expect.objectContaining({ result: { content: [{ type: 'text', text }], isError } }) })]);
  });

  it('parks and returns two sequential MCP calls on the same prompt', async () => {
    const ask = user('fake:tool-twice');
    const first = await run(context([ask]));
    const firstCall = first.content.find(block => block.type === 'toolCall');
    if (!firstCall || firstCall.type !== 'toolCall') throw new Error('Expected the first tool call');
    expect(firstCall.arguments).toEqual({ path: 'example-1.txt' });
    const result = (id: string, text: string): Extract<import('@felan-ai/agent-core').Message, { role: 'toolResult' }> => ({
      role: 'toolResult', toolCallId: id, toolName: 'read-file', content: [{ type: 'text', text }], isError: false, timestamp: 1,
    });
    const firstResult = result(firstCall.id, 'first output');
    const second = await run(context([ask, first, firstResult]));
    expect(second.stopReason).toBe('toolUse');
    const secondCall = second.content.find(block => block.type === 'toolCall');
    if (!secondCall || secondCall.type !== 'toolCall') throw new Error('Expected the second tool call');
    expect(secondCall.id).not.toBe(firstCall.id);
    expect(secondCall.arguments).toEqual({ path: 'example-2.txt' });
    const logBeforeSecondReply = await records();
    expect(logBeforeSecondReply.filter(item => item.event === 'call')).toHaveLength(2);
    expect(logBeforeSecondReply.filter(item => item.event === 'reply')).toHaveLength(1);
    const answer = await run(context([ask, first, firstResult, second, result(secondCall.id, 'second output')]));
    expect(answer).toMatchObject({ stopReason: 'stop', content: [{ type: 'text', text: 'tool ok: second output' }] });
    const log = await records();
    expect(log.filter(item => item.event === 'start')).toHaveLength(1);
    expect(log.filter(item => item.event === 'prompt')).toHaveLength(1);
    expect(log.filter(item => item.event === 'reply').map(item => (item.reply as { result: { content: { text: string }[] } }).result.content[0]?.text)).toEqual(['first output', 'second output']);
  }, 30_000);

  it('does not deliver a non-matching result to the parked call and rebuilds', async () => {
    const ask = user('fake:tool');
    const first = await run(context([ask]));
    const call = first.content.find(block => block.type === 'toolCall');
    if (!call || call.type !== 'toolCall') throw new Error('Expected a parked call');
    const wrong: Extract<import('@felan-ai/agent-core').Message, { role: 'toolResult' }> = {
      role: 'toolResult', toolCallId: `${call.id}-wrong`, toolName: call.name,
      content: [{ type: 'text', text: 'wrong result' }], isError: false, timestamp: 1,
    };
    const next = await run(context([ask, first, wrong]));
    const nextCall = next.content.find(block => block.type === 'toolCall');
    expect(next.stopReason).toBe('toolUse');
    expect(nextCall).toMatchObject({ type: 'toolCall' });
    expect(nextCall?.type === 'toolCall' && nextCall.id).not.toBe(call.id);
    const log = await records();
    expect(log.filter(item => item.event === 'start')).toHaveLength(2);
    expect(log.filter(item => item.event === 'reply')).toHaveLength(0);
  }, 30_000);

  it('replays a changed transcript in a new process', async () => {
    const first = await run(context([user('before')]));
    expect(first.stopReason).toBe('stop');
    const next = await run(context([user('edited before'), first, user('after')]));
    expect(next.stopReason).toBe('stop');
    const log = await records();
    expect(log.filter(item => item.event === 'start')).toHaveLength(2);
    expect(log.filter(item => item.event === 'prompt')[1]?.prompt).toEqual(expect.stringContaining('edited before'));
  });

  it('updates small system prompt changes and rebuilds on large changes', async () => {
    const first = await run(context([user('first')], 'Rule old'));
    const second = await run(context([user('first'), first, user('second')], 'Rule new'));
    let log = await records();
    expect(log.filter(item => item.event === 'start')).toHaveLength(1);
    expect(log.filter(item => item.event === 'prompt')[1]?.prompt).toEqual(expect.stringContaining('Rule new'));
    const third = await run(context([user('first'), first, user('second'), second, user('third')], 'x'.repeat(4_001)));
    expect(third.stopReason).toBe('stop');
    log = await records();
    expect(log.filter(item => item.event === 'start')).toHaveLength(2);
  });

  it('recycles the process when the tool catalog changes', async () => {
    const first = await run(context([user('first')]));
    const next = await run({ ...context([user('first'), first, user('next')]), tools: [{ ...tools[0]!, description: 'Changed description' }] });
    expect(next.stopReason).toBe('stop');
    expect((await records()).filter(item => item.event === 'start')).toHaveLength(2);
  });

  it('recycles when the model changes', async () => {
    const first = await run(context([user('first')]));
    const other = { ...model, id: 'other-model' };
    const answer = await provider.streamSimple(other, context([user('first'), first, user('next')]), { sessionId: 'session' }).result();
    expect(answer.stopReason).toBe('stop');
    expect((await records()).filter(item => item.event === 'start').map(item => item.model)).toEqual(['fake-model', 'other-model']);
  });

  it('routes parked replies to the correct session', async () => {
    const ask = user('fake:tool');
    const [a, b] = await Promise.all([
      run(context([ask]), { sessionId: 'a' }), run(context([ask]), { sessionId: 'b' }),
    ]);
    const ca = a.content.find(block => block.type === 'toolCall');
    const cb = b.content.find(block => block.type === 'toolCall');
    if (!ca || ca.type !== 'toolCall' || !cb || cb.type !== 'toolCall') throw new Error('Expected two tool calls');
    expect(ca.id).not.toBe(cb.id);
    const result = (id: string, text: string): Extract<import('@felan-ai/agent-core').Message, { role: 'toolResult' }> => ({
      role: 'toolResult', toolCallId: id, toolName: 'read-file', content: [{ type: 'text', text }], isError: false, timestamp: 1,
    });
    const [ra, rb] = await Promise.all([
      run(context([ask, a, result(ca.id, 'first')]), { sessionId: 'a' }),
      run(context([ask, b, result(cb.id, 'second')]), { sessionId: 'b' }),
    ]);
    expect(ra.content).toContainEqual({ type: 'text', text: 'tool ok: first' });
    expect(rb.content).toContainEqual({ type: 'text', text: 'tool ok: second' });
    expect((await records()).filter(item => item.event === 'reply')).toHaveLength(2);
  });

  it('fails closed if a built-in tool completes', async () => {
    const answer = await run(context([user('fake:builtin')]));
    expect(answer.stopReason).toBe('error');
    expect(answer.errorMessage).toContain('read_file');
  });

  it('fails reattachment after a built-in tool completes while a call is parked', async () => {
    const trigger = join(dir, 'late-tool-trigger');
    vi.stubEnv('FAKE_AGY_TRIGGER', trigger);
    const ask = user('fake:tool-late-builtin');
    const first = await run(context([ask]));
    expect(first.stopReason).toBe('toolUse');
    const call = first.content.find(block => block.type === 'toolCall');
    if (!call || call.type !== 'toolCall') throw new Error('Expected a parked call');
    await writeFile(trigger, 'go');
    await vi.waitFor(async () => expect((await records()).some(item => item.event === 'stopped')).toBe(true), { timeout: 15_000, interval: 25 });
    const result: Extract<import('@felan-ai/agent-core').Message, { role: 'toolResult' }> = {
      role: 'toolResult', toolCallId: call.id, toolName: call.name,
      content: [{ type: 'text', text: 'approved' }], isError: false, timestamp: 1,
    };
    const answer = await run(context([ask, first, result]));
    expect(answer.stopReason).toBe('error');
    expect(answer.errorMessage).toContain('read_file');
    const log = await records();
    expect(log.filter(item => item.event === 'start')).toHaveLength(1);
    expect(log.filter(item => item.event === 'reply')).toHaveLength(0);
  }, 30_000);

  it('accepts a denied built-in tool ERROR without failing the turn', async () => {
    const answer = await run(context([user('fake:builtin-error')]));
    expect(answer).toMatchObject({ stopReason: 'stop', content: [{ type: 'text', text: 'response 1' }] });
  }, 30_000);

  it('fails a non-SUCCESS result', async () => {
    const answer = await run(context([user('fake:failure')]));
    expect(answer.stopReason).toBe('error');
    expect(answer.errorMessage).toContain('FAILED');
    expect(answer.errorMessage).toContain('fake model failure');
  }, 30_000);

  it('reports authentication failure with sign-in guidance', async () => {
    const answer = await run(context([user('fake:auth')]));
    expect(answer.stopReason).toBe('error');
    expect(answer.errorMessage).toContain('not signed in');
    expect(answer.errorMessage).toContain('agy');
  }, 30_000);

  it('rejects a wrong init agent without sending a prompt', async () => {
    vi.stubEnv('FAKE_AGY_WRONG_AGENT', '1');
    const answer = await run(context([user('must not be sent')]));
    expect(answer.stopReason).toBe('error');
    expect(answer.errorMessage).toContain('agent');
    expect((await records()).filter(item => item.event === 'prompt')).toHaveLength(0);
  }, 30_000);

  it('preserves a thinking delta', async () => {
    const answer = await run(context([user('fake:thinking')]));
    expect(answer.stopReason).toBe('stop');
    expect(answer.content).toContainEqual({ type: 'thinking', thinking: 'private reasoning' });
  }, 30_000);

  it('reports an unexpected process exit', async () => {
    const answer = await run(context([user('fake:exit')]));
    expect(answer.stopReason).toBe('error');
    expect(answer.errorMessage).toContain('fake unexpected exit');
  });

  it('aborts an in-flight turn and starts a fresh process on retry', async () => {
    const controller = new AbortController();
    const pending = run(context([user('fake:hang')]), { sessionId: 'session', signal: controller.signal });
    await vi.waitFor(async () => expect((await records()).some(item => item.event === 'prompt')).toBe(true), { timeout: 15_000, interval: 25 });
    controller.abort();
    expect((await pending).stopReason).toBe('aborted');
    expect((await run(context([user('retry')]))).stopReason).toBe('stop');
    expect((await records()).filter(item => item.event === 'start')).toHaveLength(2);
  });

  it('resumes the conversation after idle recycling', async () => {
    await provider.dispose();
    const { createAntigravityProvider } = await import('../src/provider.js');
    provider = createAntigravityProvider({ executable, agentDir: dir, models: [entry], timings: { initMs: 15_000, silenceMs: 30_000, idleMs: 1_000 } });
    const first = await run(context([user('first')]));
    expect(first.stopReason).toBe('stop');
    const initial = await records();
    const pid = initial.find(item => item.event === 'start')?.pid;
    expect(typeof pid).toBe('number');
    await vi.waitFor(async () => expect((await records()).some(item => item.event === 'stopped' && item.pid === pid)).toBe(true), { timeout: 15_000, interval: 50 });
    const second = await run(context([user('first'), first, user('next')]));
    expect(second.stopReason).toBe('stop');
    const log = await records();
    const starts = log.filter(item => item.event === 'start');
    expect(starts).toHaveLength(2);
    expect(starts[1]?.argv).toEqual(expect.arrayContaining(['--conversation', `fake-${pid}`]));
    expect(log.filter(item => item.event === 'prompt').map(item => item.prompt)).toEqual(['first', 'next']);
  }, 30_000);

  it('times out when the process never initializes without sending a prompt', async () => {
    vi.stubEnv('FAKE_AGY_NO_INIT', '1');
    await provider.dispose();
    const { createAntigravityProvider } = await import('../src/provider.js');
    provider = createAntigravityProvider({ executable, agentDir: dir, models: [entry], timings: { initMs: 1_000, silenceMs: 30_000 } });
    const answer = await run(context([user('must not be sent')]));
    expect(answer.stopReason).toBe('error');
    expect(answer.errorMessage).toContain('initialize');
    expect((await records()).filter(item => item.event === 'prompt')).toHaveLength(0);
  }, 30_000);

  it('times out a silent turn', async () => {
    await provider.dispose();
    const { createAntigravityProvider } = await import('../src/provider.js');
    provider = createAntigravityProvider({ executable, agentDir: dir, models: [entry], timings: { initMs: 15_000, silenceMs: 1_000 } });
    const answer = await run(context([user('fake:hang')]));
    expect(answer.stopReason).toBe('error');
    expect(answer.errorMessage).toContain('stopped sending events');
  }, 30_000);

  it('interrupts a running phase when a second call replaces it', async () => {
    const pending = run(context([user('fake:hang')]));
    await vi.waitFor(async () => expect((await records()).some(item => item.event === 'prompt')).toBe(true), { timeout: 15_000, interval: 25 });
    const next = run(context([user('replacement')]));
    expect((await pending).stopReason).toBe('error');
    expect((await next).stopReason).toBe('stop');
    expect((await records()).filter(item => item.event === 'start')).toHaveLength(2);
  }, 30_000);

  it.each(['session_compact', 'session_tree'])('replays after %s', async event => {
    const handlers = new Map<string, (event: unknown, ctx: unknown) => unknown>();
    provider.registerSessionHooks({ on: (name: string, handler: (event: unknown, ctx: unknown) => unknown) => { handlers.set(name, handler); } } as unknown as Pick<import('@felan-ai/agent-core').ExtensionAPI, 'on'>);
    const ctx = { sessionManager: { getSessionId: () => 'session' } };
    await handlers.get('session_start')?.({ reason: 'new' }, ctx);
    const first = await run(context([user('first')]));
    await handlers.get(event)?.({}, ctx);
    expect((await run(context([user('first'), first, user('next')]))).stopReason).toBe('stop');
    const log = await records();
    expect(log.filter(item => item.event === 'start')).toHaveLength(2);
    expect(log.filter(item => item.event === 'prompt')[1]?.prompt).toEqual(expect.stringContaining('first'));
  });

  it('removes its session files on shutdown', async () => {
    const handlers = new Map<string, (event: unknown, ctx: unknown) => unknown>();
    provider.registerSessionHooks({ on: (name: string, handler: (event: unknown, ctx: unknown) => unknown) => { handlers.set(name, handler); } } as unknown as Pick<import('@felan-ai/agent-core').ExtensionAPI, 'on'>);
    const ctx = { sessionManager: { getSessionId: () => 'session' } };
    await handlers.get('session_start')?.({ reason: 'new' }, ctx);
    expect((await run(context([user('hello')]))).stopReason).toBe('stop');
    const sessionDir = join(dir, 'antigravity', 'sessions', 'session');
    await expect(readFile(join(sessionDir, '.agents', 'mcp_config.json'), 'utf8')).resolves.toContain('felan');
    const localLog = (await readFile(join(sessionDir, 'fake-agy-events.ndjson'), 'utf8')).trim().split('\n').map(line => JSON.parse(line) as Record<string, unknown>);
    expect(localLog[0]).toMatchObject({ event: 'start', argv: expect.arrayContaining(['--agent', 'felan']), agentBody: expect.stringContaining('Instructions') });
    expect(localLog.filter(item => item.event === 'prompt').map(item => item.prompt)).toEqual(['hello']);
    const pid = localLog[0]?.pid;
    if (typeof pid !== 'number') throw new Error('Missing fake process pid');
    await handlers.get('session_shutdown')?.({}, ctx);
    await vi.waitFor(() => {
      try {
        process.kill(pid, 0);
        throw new Error(`Process ${pid} is still running`);
      } catch (error) {
        expect((error as NodeJS.ErrnoException).code).toBe('ESRCH');
      }
    }, { timeout: 15_000, interval: 50 });
    expect((await records()).some(item => item.event === 'stopped' && item.pid === pid)).toBe(true);
    await expect(readFile(join(sessionDir, '.agents', 'mcp_config.json'), 'utf8')).rejects.toMatchObject({ code: 'ENOENT' });
  }, 30_000);

  it('uses separate isolated processes for single-message tool-free requests', async () => {
    const input = { messages: [user('hello')], systemPrompt: 'Instructions', tools: [] };
    expect((await run(input)).stopReason).toBe('stop');
    expect((await run(input)).stopReason).toBe('stop');
    const starts = (await records()).filter(item => item.event === 'start');
    expect(starts).toHaveLength(2);
    for (const start of starts) {
      expect(start.agentBody).toMatch(/You have no tools for it[^]*\n\nInstructions$/);
      expect(start.agentBody).not.toContain('mcp_felan_');
    }
  });
});

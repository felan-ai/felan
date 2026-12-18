import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { setImmediate } from 'node:timers/promises';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import { SessionManager, SettingsManager } from '@felan-ai/agent-core';
import { activateClaudeCodeBridge, claudeCodeSupportedModels, registerClaudeCodeWorkerHooks, supportsPerTurnEffort, __test } from '../src/bridge/index.js';
import { PI_PREAMBLE } from '../src/bridge/prompt-capture.js';
import { QueryContext, resetCtx } from '../src/bridge/query-state.js';
import { rememberSessionCwd, sessionCwdFor } from '../src/bridge/session-cwd.js';
import { catalogModelRows } from './upstream/lib/catalog-models.mjs';
import { createTestSession } from './upstream/lib/session.mjs';

const user = { role: 'user', content: 'Give one recommendation.', timestamp: 0 };
const context = { systemPrompt: 'You are an advisor.', messages: [user] };
const anthropicKeys = ['ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_BASE_URL'];
const activations = [];

function capturedContext() {
  const systemPrompt = 'Felan provider test: captured system prompt.';
  __test.promptCaptures.record(systemPrompt, { custom: 'Captured instructions.', contextFiles: [], skills: [] });
  return { systemPrompt, messages: [user] };
}

function activate(settings = {}, supportedModels = catalogModelRows) {
  const handlers = new Map();
  const registrations = [];
  const sessions = new Map();
  activateClaudeCodeBridge({
    on: (event, handler) => handlers.set(event, handler),
    registerProvider: (id, provider) => registrations.push({ id, provider }),
  }, { settings, agentDir: process.env.PI_CODING_AGENT_DIR, supportedModels });
  const provider = registrations[0].provider;
  const emit = (event, data, ctx) => handlers.get(event)?.(data, ctx);
  const result = {
    registrations,
    provider,
    model: provider.models[0],
    emit,
    start(id, reason = 'new', cwd = process.env.PI_CODING_AGENT_DIR) {
      const ctx = { cwd, ui: { notify: vi.fn() }, sessionManager: { getSessionId: () => id } };
      sessions.set(id, ctx);
      emit('session_start', { reason }, ctx);
      return ctx;
    },
    shutdown(id) {
      emit('session_shutdown', {}, sessions.get(id));
      sessions.delete(id);
    },
    cleanup() {
      for (const id of sessions.keys()) result.shutdown(id);
    },
  };
  activations.push(result);
  return result;
}

function injectQuery(messages = [{ type: 'result', subtype: 'success', result: 'Recommendation.' }], error) {
  const calls = [];
  __test.setQuery((request) => {
    const query = (async function* () {
      for (const message of messages) yield message;
      if (error) throw error;
    })();
    query.interrupt = vi.fn(async () => {});
    query.close = vi.fn();
    calls.push({ ...request, query });
    return query;
  });
  return calls;
}

function injectModelsQuery(answer) {
  const calls = [];
  __test.setQuery((request) => {
    const query = (async function* () {})();
    query.interrupt = vi.fn(async () => {});
    query.close = vi.fn();
    query.supportedModels = vi.fn(async () => (typeof answer === 'function' ? answer() : answer));
    calls.push({ ...request, query });
    return query;
  });
  return calls;
}

async function run(bridge, input = context, options) {
  const result = await bridge.provider.streamSimple(bridge.model, input, options).result();
  await setImmediate();
  return result;
}

// Answers each prompt read from stdin, like the CLI in streaming-input mode, until stdin closes.
function injectLiveQuery(turns = [], applyFlagSettings = async () => {}, afterInputClosed = []) {
  const calls = [];
  __test.setQuery((request) => {
    const call = { ...request, prompts: [], exited: false };
    let close;
    const closed = new Promise((resolve) => { close = resolve; });
    const query = (async function* () {
      try {
        for await (const message of request.prompt) {
          call.prompts.push(message);
          const turn = turns[call.prompts.length - 1] ?? {};
          turn.entered?.resolve();
          yield { type: 'system', subtype: 'init', session_id: request.options.resume ?? 'cc-live' };
          if (turn.wait && await Promise.race([turn.wait.then(() => false), closed.then(() => true)])) return;
          yield turn.result ?? { type: 'result', subtype: 'success', result: `Answer ${call.prompts.length}.` };
          for (const message of turn.after ?? []) yield message;
          if (turn.crash) throw new Error('Claude Code process exited with code 1');
          if (turn.hold && await Promise.race([turn.hold.then(() => false), closed.then(() => true)])) return;
        }
        for (const message of afterInputClosed) yield message;
      } finally {
        call.exited = true;
      }
    })();
    query.interrupt = vi.fn(async () => {});
    query.close = vi.fn(() => close());
    query.applyFlagSettings = vi.fn(async (settings) => {
      call.flagSettings = [...call.flagSettings ?? [], { settings, promptsBefore: call.prompts.length }];
      return applyFlagSettings(settings);
    });
    calls.push(Object.assign(call, { query }));
    return query;
  });
  return calls;
}

function followUp(input, answer, text) {
  return { ...input, messages: [...input.messages, answer, { role: 'user', content: text, timestamp: 0 }] };
}

async function consumeRateLimitEvent(model, piSessionId, status = 'rejected') {
  const c = new QueryContext();
  c.piSessionId = piSessionId;
  c.currentPiStream = { push() {}, end() {} };
  c.resetTurnState(model);
  await __test.consumeQuery((async function* () {
    yield { type: 'rate_limit_event', rate_limit_info: { status, utilization: 0.85, rateLimitType: 'five_hour' } };
  })(), new Map(), model, () => false, c);
}

beforeEach(() => {
  resetCtx();
  __test.resetSharedSession();
  __test.setQuery(() => { throw new Error('Unexpected Claude Code query: inject a test query first'); });
});

afterEach(async () => {
  await setImmediate();
  for (const bridge of activations.splice(0)) bridge.cleanup();
  __test.resetSharedSession();
  __test.resetSupportedModels();
  __test.setQuery(null);
  vi.unstubAllEnvs();
  expect(__test.activeQueryContexts.size).toBe(0);
});

describe('Claude Code supported models', () => {
  it('asks Claude Code without a prompt in the child environment and closes it', async () => {
    vi.stubEnv('ANTHROPIC_API_KEY', 'sk-ant-test');
    vi.stubEnv('CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC', undefined);
    vi.stubEnv('DISABLE_TELEMETRY', undefined);
    const calls = injectModelsQuery([
      { value: 'opus', resolvedModel: 'claude-opus-5-5', displayName: 'Opus' },
      { value: 'claude-fable-5-1[1m]', resolvedModel: 'claude-fable-5-1' },
    ]);

    await expect(claudeCodeSupportedModels({ pathToClaudeCodeExecutable: '/opt/claude' })).resolves.toEqual([
      { value: 'opus', resolvedModel: 'claude-opus-5-5' },
      { value: 'claude-fable-5-1[1m]', resolvedModel: 'claude-fable-5-1' },
    ]);

    expect(calls).toHaveLength(1);
    const [{ prompt, options, query }] = calls;
    expect(options).toMatchObject({ tools: [], strictMcpConfig: true, persistSession: false, pathToClaudeCodeExecutable: '/opt/claude' });
    expect(options.env.ANTHROPIC_API_KEY).toBeUndefined();
    expect(options.env).not.toHaveProperty('CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC');
    expect(options.env).not.toHaveProperty('DISABLE_TELEMETRY');
    expect(options.env).toMatchObject({ DISABLE_ERROR_REPORTING: '1', DISABLE_AUTOUPDATER: '1', DISABLE_BUG_COMMAND: '1' });
    expect(query.close).toHaveBeenCalledOnce();
    const sent = [];
    for await (const message of prompt) sent.push(message);
    expect(sent).toEqual([]);
  });

  it('keeps telemetry off for the probe when the daemon environment opts out', async () => {
    vi.stubEnv('CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC', 'true');
    vi.stubEnv('DISABLE_TELEMETRY', '1');
    const calls = injectModelsQuery([{ value: 'claude-opus-4-6' }]);

    await claudeCodeSupportedModels({});

    expect(calls[0].options.env).toMatchObject({ CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: 'true', DISABLE_TELEMETRY: '1' });
  });

  it('reuses one answer across activations and asks again when the child settings change', async () => {
    const calls = injectModelsQuery([{ value: 'sonnet', resolvedModel: 'claude-sonnet-5-5' }]);

    await Promise.all([claudeCodeSupportedModels({}), claudeCodeSupportedModels({ plan: 'max' })]);
    await claudeCodeSupportedModels({});
    expect(calls).toHaveLength(1);

    await claudeCodeSupportedModels({ inheritAnthropicEnvironment: true });
    expect(calls).toHaveLength(2);
    expect(calls[1].options.env).toBeDefined();
  });

  it('asks again after a failed answer', async () => {
    let fail = true;
    const calls = injectModelsQuery(() => {
      if (fail) throw new Error('Not logged in');
      return [{ value: 'haiku', resolvedModel: 'claude-haiku-5-5' }];
    });

    await expect(claudeCodeSupportedModels({})).rejects.toThrow('Not logged in');
    expect(calls[0].query.close).toHaveBeenCalledOnce();
    fail = false;
    await expect(claudeCodeSupportedModels({})).resolves.toEqual([{ value: 'haiku', resolvedModel: 'claude-haiku-5-5' }]);
    expect(calls).toHaveLength(2);
  });

  it('gives up on a Claude Code process that never answers', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    try {
      const calls = injectModelsQuery(() => new Promise(() => {}));

      const answer = expect(claudeCodeSupportedModels({})).rejects.toThrow('Claude Code did not list its models within 20s');
      await vi.advanceTimersByTimeAsync(20_000);
      await answer;
      expect(calls[0].query.close).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps well-formed rows and rejects an answer that is not a list', async () => {
    injectModelsQuery([{ value: 'opus', resolvedModel: 'claude-opus-5-5' }, null, { value: 42 }, { value: 'haiku', resolvedModel: 7 }]);
    await expect(claudeCodeSupportedModels({})).resolves.toEqual([
      { value: 'opus', resolvedModel: 'claude-opus-5-5' },
      { value: 'haiku' },
    ]);

    __test.resetSupportedModels();
    injectModelsQuery({ models: [] });
    await expect(claudeCodeSupportedModels({})).rejects.toThrow('Claude Code returned an invalid model list');
  });

  it('registers only the catalog models Claude Code offers', () => {
    const bridge = activate({}, [
      { value: 'default', resolvedModel: 'claude-opus-5-5' },
      { value: 'opus', resolvedModel: 'claude-opus-5-5' },
      { value: 'claude-fable-5-1[1m]' },
      { value: 'sonnet', resolvedModel: 'claude-sonnet-5-5' },
      { value: 'claude-haiku-4-5-20251001', resolvedModel: 'claude-haiku-4-5-20251001' },
      { value: 'claude-opus-9', resolvedModel: 'claude-opus-9' },
    ]);

    expect(bridge.provider.models.map(({ id }) => id))
      .toEqual(['claude-fable-5-1', 'claude-opus-5-5', 'claude-sonnet-5-5', 'claude-haiku-4-5']);
  });
});

describe('Felan provider registration and lifecycle', () => {
  it('registers for every activation with the same stream function before session_start', () => {
    const a = activate();
    const b = activate();
    expect(a.registrations).toHaveLength(1);
    expect(b.registrations).toHaveLength(1);
    expect(a.registrations[0].id).toBe('claude-code');
    expect(b.provider.streamSimple).toBe(a.provider.streamSimple);
    a.start('A');
    b.start('B');
    expect(a.registrations).toHaveLength(1);
    expect(b.registrations).toHaveLength(1);
  });

  it.each(['new', 'resume', 'fork'])('clears only the starting session on %s', async (reason) => {
    const a = activate();
    const b = activate();
    const oldA = a.start('A');
    const liveB = b.start('B');
    const mirrorB = { sessionId: 'cc-B', cursor: 7, cwd: liveB.cwd };
    __test.setSharedSession('A', { sessionId: 'cc-A', cursor: 4, cwd: oldA.cwd });
    __test.setSharedSession('B', mirrorB);
    __test.historyRewrittenBySession.add('A');
    __test.historyRewrittenBySession.add('B');
    rememberSessionCwd('A', '/obsolete-cwd');
    const nextA = a.start('A', reason, '/new-cwd');

    expect(__test.getSharedSession('A')).toBeNull();
    expect(__test.getSharedSession('B')).toBe(mirrorB);
    expect([...__test.historyRewrittenBySession]).toEqual(['B']);
    expect(sessionCwdFor('A')).toBe('/new-cwd');
    expect(sessionCwdFor('B')).toBe(liveB.cwd);
    await consumeRateLimitEvent(a.model, 'A');
    await consumeRateLimitEvent(a.model, 'B');
    expect(oldA.ui.notify).not.toHaveBeenCalled();
    expect(nextA.ui.notify).toHaveBeenCalledTimes(1);
    expect(liveB.ui.notify).toHaveBeenCalledTimes(1);
  });

  it('shutting down A preserves B mirror, rewrite mark, cwd and warning UI', async () => {
    const a = activate();
    const b = activate();
    const ctxA = a.start('A');
    const ctxB = b.start('B');
    const mirrorB = { sessionId: 'cc-B', cursor: 7, cwd: ctxB.cwd };
    __test.setSharedSession('A', { sessionId: 'cc-A', cursor: 4, cwd: ctxA.cwd });
    __test.setSharedSession('B', mirrorB);
    __test.historyRewrittenBySession.add('A');
    __test.historyRewrittenBySession.add('B');
    a.shutdown('A');

    expect(__test.getSharedSession('A')).toBeNull();
    expect(__test.getSharedSession('B')).toBe(mirrorB);
    expect([...__test.historyRewrittenBySession]).toEqual(['B']);
    expect(sessionCwdFor('A')).toBe(process.cwd());
    expect(sessionCwdFor('B')).toBe(ctxB.cwd);
    for (const id of ['A', 'unknown', null, 'B']) {
      await consumeRateLimitEvent(a.model, id);
      __test.verifyWrittenSession(join(ctxB.cwd, 'missing.jsonl'), 'cc', 1, ctxB.cwd, id);
    }
    expect(ctxA.ui.notify).not.toHaveBeenCalled();
    expect(ctxB.ui.notify.mock.calls.map(([message]) => message)).toEqual([
      expect.stringContaining('subscription rate limit reached'),
      expect.stringContaining('Session file issue'),
    ]);
  });

  it('leaves plan-utilization warnings to the status bar', async () => {
    const bridge = activate();
    const ctx = bridge.start('warned');
    await consumeRateLimitEvent(bridge.model, 'warned', 'allowed_warning');
    expect(ctx.ui.notify).not.toHaveBeenCalled();
  });

  it.each(['shutdown', 'new', 'resume', 'fork'])('does not replant a mirror after %s while a query finishes', async (event) => {
    const bridge = activate();
    bridge.start('closing-session');
    const { promise, resolve } = Promise.withResolvers();
    const entered = Promise.withResolvers();
    __test.setQuery(() => {
      const query = (async function* () {
        yield { type: 'system', subtype: 'init', session_id: 'cc-late' };
        entered.resolve();
        await promise;
        yield { type: 'result', subtype: 'success', result: 'Late answer.' };
      })();
      query.interrupt = vi.fn(async () => {});
      query.close = vi.fn();
      return query;
    });
    const pending = run(bridge, capturedContext(), { sessionId: 'closing-session' });
    await entered.promise;
    expect(__test.activeQueryContexts.size).toBe(1);
    if (event === 'shutdown') bridge.shutdown('closing-session');
    else bridge.start('closing-session', event);
    resolve();
    expect((await pending).stopReason).toBe('stop');
    expect(__test.getSharedSession('closing-session')).toBeNull();
  });

  it.each(['success', 'error', 'abort'])('does not change a replacement mirror after a cleared query ends with %s', async (outcome) => {
    const bridge = activate();
    bridge.start('restarted-session');
    const { promise, resolve } = Promise.withResolvers();
    const entered = Promise.withResolvers();
    __test.setQuery(() => {
      const query = (async function* () {
        yield { type: 'system', subtype: 'init', session_id: 'cc-obsolete' };
        entered.resolve();
        await promise;
        if (outcome === 'error') throw new Error('Late failure');
        yield { type: 'result', subtype: 'success', result: 'Late answer.' };
      })();
      query.interrupt = vi.fn(async () => {});
      query.close = vi.fn();
      return query;
    });
    const controller = new AbortController();
    const pending = run(bridge, capturedContext(), { sessionId: 'restarted-session', signal: controller.signal });
    await entered.promise;
    bridge.start('restarted-session', 'resume');
    const replacement = { sessionId: 'cc-replacement', cursor: 3, cwd: process.env.PI_CODING_AGENT_DIR };
    __test.setSharedSession('restarted-session', replacement);
    if (outcome === 'abort') controller.abort();
    resolve();
    expect((await pending).stopReason).toBe(outcome === 'success' ? 'stop' : outcome === 'abort' ? 'aborted' : 'error');
    expect(__test.getSharedSession('restarted-session')).toBe(replacement);
    expect(replacement).not.toHaveProperty('needsRebuild');
  });
});

describe('Felan live Claude Code process', () => {
  const readTool = { name: 'read', description: 'Read', parameters: { type: 'object', properties: {} } };

  it('answers the next prompt on the same process and stops it when the session shuts down', async () => {
    const bridge = activate();
    const ctx = bridge.start('live');
    const calls = injectLiveQuery();
    const first = capturedContext();
    const answer = await run(bridge, first, { sessionId: 'live' });
    expect(answer.content).toEqual([{ type: 'text', text: 'Answer 1.' }]);
    expect(calls[0].exited).toBe(false);
    expect(__test.liveQueries.get('live')?.idle).toBe(true);
    expect(__test.activeQueryContexts.size).toBe(0);

    const second = await run(bridge, followUp(first, answer, 'And another?'), { sessionId: 'live' });
    expect(second.content).toEqual([{ type: 'text', text: 'Answer 2.' }]);
    expect(calls).toHaveLength(1);
    expect(calls[0].prompts.map(({ message }) => message.content)).toEqual([
      [{ type: 'text', text: user.content }], [{ type: 'text', text: 'And another?' }],
    ]);
    expect(__test.getSharedSession('live')).toMatchObject({ sessionId: 'cc-live', cursor: 3 });

    await bridge.emit('session_shutdown', {}, ctx);
    expect(calls[0].exited).toBe(true);
    expect(__test.liveQueries.has('live')).toBe(false);
  });

  it.each([
    ['tools', (input) => ({ ...input, tools: [readTool] })],
    ['history', (input) => ({ ...input, messages: [user, { role: 'assistant', content: [], timestamp: 0 }, ...input.messages.slice(1)] })],
  ])('resumes on a fresh process once the live one exits when %s changed', async (_label, change) => {
    const bridge = activate();
    bridge.start('changed');
    const calls = injectLiveQuery();
    const first = capturedContext();
    const answer = await run(bridge, first, { sessionId: 'changed' });
    const output = await run(bridge, change(followUp(first, answer, 'Next.')), { sessionId: 'changed' });
    expect(output.content).toEqual([{ type: 'text', text: 'Answer 1.' }]);
    expect(calls).toHaveLength(2);
    expect(calls[0].exited).toBe(true);
    expect(calls[1].options.resume).toBe('cc-live');
  });

  it('applies another thinking level to the running process before writing the prompt', async () => {
    const bridge = activate();
    bridge.start('effort');
    const calls = injectLiveQuery();
    const model = bridge.provider.models.find(({ id }) => id === 'claude-opus-5-5');
    const first = capturedContext();
    const answer = (await bridge.provider.streamSimple(model, first, { sessionId: 'effort', reasoning: 'high' }).result());
    await setImmediate();
    const second = await bridge.provider.streamSimple(model, followUp(first, answer, 'Quick one.'), { sessionId: 'effort', reasoning: 'low' }).result();
    expect(second.content).toEqual([{ type: 'text', text: 'Answer 2.' }]);
    expect(calls).toHaveLength(1);
    expect(calls[0].options.effort).toBe('high');
    expect(calls[0].flagSettings).toEqual([{ settings: { effortLevel: 'low' }, promptsBefore: 1 }]);
    expect(calls[0].prompts).toHaveLength(2);
    expect(__test.liveQueries.get('effort')?.config.effort).toBe('low');
  });

  it.each([
    ['nothing', []],
    ['a stray frame', [{ type: 'system', subtype: 'status', status: null }]],
  ])('reruns the turn on a fresh process when the running one refuses the thinking level and sends %s', async (_label, afterInputClosed) => {
    const bridge = activate();
    bridge.start('refused');
    const calls = injectLiveQuery([], async () => { throw new Error('unsupported control request'); }, afterInputClosed);
    const model = bridge.provider.models.find(({ id }) => id === 'claude-opus-5-5');
    const first = capturedContext();
    const answer = await bridge.provider.streamSimple(model, first, { sessionId: 'refused', reasoning: 'high' }).result();
    await setImmediate();
    const output = await bridge.provider.streamSimple(model, followUp(first, answer, 'Quick one.'), { sessionId: 'refused', reasoning: 'low' }).result();
    expect(output.content).toEqual([{ type: 'text', text: 'Answer 1.' }]);
    expect(calls).toHaveLength(2);
    expect(calls[0].prompts).toHaveLength(1);
    expect(calls[0].exited).toBe(true);
    expect(calls[1].options).toMatchObject({ effort: 'low', resume: 'cc-live' });
  });

  it('reruns the turn on a fresh process when the query cannot change the thinking level', async () => {
    const bridge = activate();
    bridge.start('no-flags');
    const calls = injectLiveQuery();
    const model = bridge.provider.models.find(({ id }) => id === 'claude-opus-5-5');
    const first = capturedContext();
    const answer = await bridge.provider.streamSimple(model, first, { sessionId: 'no-flags', reasoning: 'high' }).result();
    await setImmediate();
    delete calls[0].query.applyFlagSettings;
    const output = await bridge.provider.streamSimple(model, followUp(first, answer, 'Quick one.'), { sessionId: 'no-flags', reasoning: 'low' }).result();
    expect(output.content).toEqual([{ type: 'text', text: 'Answer 1.' }]);
    expect(calls).toHaveLength(2);
    expect(calls[0].prompts).toHaveLength(1);
    expect(calls[1].options).toMatchObject({ effort: 'low', resume: 'cc-live' });
  });

  it('ends an aborted turn without writing its prompt while the thinking level is pending', async () => {
    const bridge = activate();
    bridge.start('pending-effort');
    const entered = Promise.withResolvers();
    const calls = injectLiveQuery([], () => { entered.resolve(); return new Promise(() => {}); });
    const model = bridge.provider.models.find(({ id }) => id === 'claude-opus-5-5');
    const first = capturedContext();
    const answer = await bridge.provider.streamSimple(model, first, { sessionId: 'pending-effort', reasoning: 'high' }).result();
    const live = __test.liveQueries.get('pending-effort');
    const controller = new AbortController();
    const pending = bridge.provider.streamSimple(model, followUp(first, answer, 'Never sent.'), {
      sessionId: 'pending-effort', reasoning: 'max', signal: controller.signal,
    }).result();
    await entered.promise;
    expect(calls[0].flagSettings).toEqual([{ settings: { effortLevel: 'max' }, promptsBefore: 1 }]);
    controller.abort();
    expect((await pending).stopReason).toBe('aborted');
    await live.exited;
    expect(calls).toHaveLength(1);
    expect(calls[0].prompts).toHaveLength(1);
    expect(calls[0].exited).toBe(true);
  });

  it('reruns the turn on a fresh process when the thinking level gets no answer', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    try {
      const bridge = activate();
      bridge.start('silent');
      const entered = Promise.withResolvers();
      const calls = injectLiveQuery([], () => { entered.resolve(); return new Promise(() => {}); });
      const model = bridge.provider.models.find(({ id }) => id === 'claude-opus-5-5');
      const first = capturedContext();
      const answer = await bridge.provider.streamSimple(model, first, { sessionId: 'silent', reasoning: 'high' }).result();
      const pending = bridge.provider.streamSimple(model, followUp(first, answer, 'Quick one.'), { sessionId: 'silent', reasoning: 'xhigh' }).result();
      await entered.promise;
      await vi.advanceTimersByTimeAsync(10_000);
      expect((await pending).content).toEqual([{ type: 'text', text: 'Answer 1.' }]);
      expect(calls).toHaveLength(2);
      expect(calls[0].prompts).toHaveLength(1);
      expect(calls[1].options).toMatchObject({ effort: 'xhigh', resume: 'cc-live' });
    } finally {
      vi.useRealTimers();
    }
  });

  it('stops declaring cache-safe thinking changes for a model Claude Code reports without per-turn effort', async () => {
    const bridge = activate();
    bridge.start('reported');
    const model = bridge.provider.models.find(({ id }) => id === 'claude-opus-5-5');
    const declared = () => supportsPerTurnEffort({ provider: 'claude-code', id: model.id, reasoning: true });
    const init = (active) => [
      { type: 'system', subtype: 'init', session_id: 'cc-reported', per_turn_effort_active: active },
      { type: 'result', subtype: 'success', result: 'Done.' },
    ];
    injectQuery(init(false));
    await bridge.provider.streamSimple(model, capturedContext(), { sessionId: 'reported', reasoning: 'high' }).result();
    expect(declared()).toBe(false);
    __test.resetSharedSession('reported');
    bridge.start('reported-again');
    injectQuery(init(true));
    await bridge.provider.streamSimple(model, capturedContext(), { sessionId: 'reported-again', reasoning: 'high' }).result();
    expect(declared()).toBe(true);
  });

  it('disables thinking for the off level on a fresh process where the model allows it', async () => {
    const bridge = activate();
    bridge.start('off');
    const calls = injectLiveQuery();
    const model = bridge.provider.models.find(({ id }) => id === 'claude-haiku-5-5');
    const first = capturedContext();
    const answer = await bridge.provider.streamSimple(model, first, { sessionId: 'off', reasoning: 'high' }).result();
    await setImmediate();
    await bridge.provider.streamSimple(model, followUp(first, answer, 'No thinking.'), { sessionId: 'off' }).result();
    expect(calls).toHaveLength(2);
    expect(calls[0].options).not.toHaveProperty('thinking');
    expect(calls[0].options.extraArgs['thinking-display']).toBe('summarized');
    expect(calls[1].options).toMatchObject({ thinking: { type: 'disabled' }, resume: 'cc-live' });
    expect(calls[1].options).not.toHaveProperty('effort');
    expect(calls[1].options.extraArgs).not.toHaveProperty('thinking-display');
    expect(calls[0].query.applyFlagSettings).not.toHaveBeenCalled();

    bridge.start('forced-adaptive');
    const forced = bridge.provider.models.find(({ id }) => id === 'claude-opus-5-5');
    await bridge.provider.streamSimple(forced, capturedContext(), { sessionId: 'forced-adaptive' }).result();
    expect(calls[2].options).not.toHaveProperty('thinking');
  });

  it('declares cache-safe thinking changes only for per-turn effort Claude Code models', () => {
    const reasoning = true;
    expect(supportsPerTurnEffort({ provider: 'claude-code', id: 'claude-opus-5-5', reasoning })).toBe(true);
    expect(supportsPerTurnEffort({ provider: 'claude-code', id: 'claude-sonnet-5-5', reasoning })).toBe(true);
    expect(supportsPerTurnEffort({ provider: 'claude-code', id: 'claude-opus-4-8', reasoning })).toBe(false);
    expect(supportsPerTurnEffort({ provider: 'anthropic', id: 'claude-opus-5-5', reasoning })).toBe(false);
    expect(supportsPerTurnEffort({ provider: 'claude-code', id: 'claude-opus-5-5', reasoning: false })).toBe(false);
  });

  it('retires an idle process when the session switches to another model', async () => {
    const bridge = activate();
    const ctx = bridge.start('switching');
    const calls = injectLiveQuery();
    await run(bridge, capturedContext(), { sessionId: 'switching' });
    bridge.emit('model_select', { model: { provider: 'claude-code', id: bridge.model.id } }, ctx);
    expect(__test.liveQueries.has('switching')).toBe(true);
    bridge.emit('model_select', { model: { provider: 'anthropic', id: bridge.model.id } }, ctx);
    await __test.retireLiveQuery('switching', 'test');
    expect(calls[0].exited).toBe(true);
    expect(__test.liveQueries.has('switching')).toBe(false);
  });

  it('ends the process with a failed turn', async () => {
    const bridge = activate();
    bridge.start('failing');
    const calls = injectLiveQuery([{ result: { type: 'result', subtype: 'error_during_execution', errors: ['overloaded'] } }]);
    const output = await run(bridge, capturedContext(), { sessionId: 'failing' });
    expect(output.stopReason).toBe('error');
    expect(output.errorMessage).toContain('overloaded');
    expect(calls[0].exited).toBe(true);
    expect(__test.liveQueries.has('failing')).toBe(false);
  });

  it('kills the process when a live turn is aborted', async () => {
    const bridge = activate();
    bridge.start('aborting');
    const entered = Promise.withResolvers();
    const calls = injectLiveQuery([{}, { entered, wait: new Promise(() => {}) }]);
    const first = capturedContext();
    const answer = await run(bridge, first, { sessionId: 'aborting' });
    const controller = new AbortController();
    const pending = run(bridge, followUp(first, answer, 'Never answered.'), { sessionId: 'aborting', signal: controller.signal });
    await entered.promise;
    controller.abort();
    expect((await pending).stopReason).toBe('aborted');
    expect(calls[0].query.close).toHaveBeenCalled();
    expect(calls[0].exited).toBe(true);
    expect(__test.liveQueries.has('aborting')).toBe(false);
    expect(__test.getSharedSession('aborting')).toMatchObject({ needsRebuild: true, forceRotate: true });
  });

  it('reruns a prompt on a fresh process when the live one exited before answering it', async () => {
    const bridge = activate();
    bridge.start('exited');
    const { promise: exit, resolve: exitProcess } = Promise.withResolvers();
    const calls = [];
    __test.setQuery((request) => {
      const exitsAfterFirstTurn = calls.length === 0;
      const query = (async function* () {
        yield { type: 'system', subtype: 'init', session_id: request.options.resume ?? 'cc-exited' };
        yield { type: 'result', subtype: 'success', result: `Answer from process ${calls.length}.` };
        if (exitsAfterFirstTurn) await exit;
      })();
      query.interrupt = async () => {};
      query.close = () => {};
      calls.push(request);
      return query;
    });
    const first = capturedContext();
    const answer = await run(bridge, first, { sessionId: 'exited' });
    expect(__test.liveQueries.get('exited')?.idle).toBe(true);
    const pending = run(bridge, followUp(first, answer, 'Again.'), { sessionId: 'exited' });
    await setImmediate();
    exitProcess();
    const output = await pending;
    expect(output.content).toEqual([{ type: 'text', text: 'Answer from process 2.' }]);
    expect(calls).toHaveLength(2);
    expect(calls[1].options.resume).toBe('cc-exited');
  });

  it('keeps a delivered answer intact when the idle process later fails', async () => {
    const bridge = activate();
    bridge.start('crashing');
    const calls = injectLiveQuery([{ crash: true }]);
    const answer = await run(bridge, capturedContext(), { sessionId: 'crashing' });
    await setImmediate();
    expect(calls[0].exited).toBe(true);
    expect(answer).toMatchObject({ stopReason: 'stop', content: [{ type: 'text', text: 'Answer 1.' }] });
    expect(answer).not.toHaveProperty('errorMessage');
  });

  it('ends a steered turn with its process, keeping an answer to an undrained steer in that turn', async () => {
    const bridge = activate();
    bridge.start('steered');
    const { promise: gate, resolve: open } = Promise.withResolvers();
    const entered = Promise.withResolvers();
    const calls = injectLiveQuery([{ entered, wait: gate }]);
    const pending = run(bridge, capturedContext(), { sessionId: 'steered' });
    await entered.promise;
    const turn = [...__test.activeQueryContexts].find((c) => c.piSessionId === 'steered');
    void __test.deliverToolResults(turn, [], [{ type: 'text', text: 'Also mention testing.' }], 1);
    open();
    const output = await pending;
    expect(output.content.map((block) => block.text)).toEqual(['Answer 1.', 'Answer 2.']);
    expect(calls[0].prompts).toHaveLength(2);
    expect(calls[0].exited).toBe(true);
    expect(__test.liveQueries.has('steered')).toBe(false);
  });

  it('retires an idle process that answers a prompt pi never sent, and rebuilds the next turn', async () => {
    const bridge = activate();
    bridge.start('stray');
    const stray = { type: 'assistant', message: { id: 'msg_stray', content: [{ type: 'text', text: 'Unprompted.' }] } };
    const turns = [{ after: [stray] }];
    const calls = injectLiveQuery(turns);
    const first = capturedContext();
    const answer = await run(bridge, first, { sessionId: 'stray' });
    expect(answer.content).toEqual([{ type: 'text', text: 'Answer 1.' }]);
    expect(__test.liveQueries.has('stray')).toBe(false);
    expect(__test.getSharedSession('stray')?.needsRebuild).toBe(true);
    turns[0] = {};
    await run(bridge, followUp(first, answer, 'Next.'), { sessionId: 'stray' });
    expect(calls[0].exited).toBe(true);
    expect(calls).toHaveLength(2);
    expect(__test.getSharedSession('stray')?.needsRebuild).toBeFalsy();
  });

  it('aborts a call waiting on a retiring process without starting a query', async () => {
    const bridge = activate();
    const ctx = bridge.start('waiting');
    const { promise: hold, resolve: release } = Promise.withResolvers();
    const calls = injectLiveQuery([{ hold }]);
    const first = capturedContext();
    const answer = await run(bridge, first, { sessionId: 'waiting' });
    bridge.emit('model_select', { model: { provider: 'anthropic', id: bridge.model.id } }, ctx);
    const controller = new AbortController();
    const pending = run(bridge, followUp(first, answer, 'Too late.'), { sessionId: 'waiting', signal: controller.signal });
    await setImmediate();
    controller.abort();
    expect((await pending).stopReason).toBe('aborted');
    expect(calls).toHaveLength(1);
    release();
    await __test.retireLiveQuery('waiting', 'test');
    expect(calls[0].exited).toBe(true);
  });

  it('keeps one process per turn for sessions that never started', async () => {
    const bridge = activate();
    const calls = injectLiveQuery();
    expect((await run(bridge, { ...capturedContext(), tools: [readTool] }, { sessionId: 'not-started' })).stopReason).toBe('stop');
    expect(calls[0].exited).toBe(true);
    expect(__test.liveQueries.size).toBe(0);
  });
});

describe('Felan tool calls Claude Code answers itself', () => {
  const readTool = { name: 'read', description: 'Read', parameters: { type: 'object', properties: {} } };
  const event = (data) => ({ type: 'stream_event', event: data });
  const toolUse = (id) => [
    event({ type: 'message_start', message: { id: `msg_${id}`, usage: {} } }),
    event({ type: 'content_block_start', index: 0, content_block: { type: 'tool_use', id, name: 'mcp__custom-tools__read', input: {} } }),
    event({ type: 'content_block_stop', index: 0 }),
    event({ type: 'message_delta', delta: { stop_reason: 'tool_use' }, usage: {} }),
    event({ type: 'message_stop' }),
  ];
  // What Claude Code 2.1.332 writes once its idle timeout for an MCP tool call fires.
  const gaveUp = (id) => ({ type: 'user', message: { role: 'user', content: [{
    type: 'tool_result', tool_use_id: id, is_error: true,
    content: 'MCP server "custom-tools" tool "read" sent no response or progress for 1800s; aborting.',
  }] } });
  const init = (id) => ({ type: 'system', subtype: 'init', session_id: id });
  const toolResult = (id) => ({ role: 'toolResult', toolCallId: id, toolName: 'read', content: [{ type: 'text', text: 'file' }], isError: false, timestamp: 0 });

  // One script per process: it yields what the CLI writes, reads prompts, and parks tools/call on Felan's server.
  function injectScripts(...scripts) {
    const calls = [];
    __test.setQuery((request) => {
      const prompts = request.prompt[Symbol.asyncIterator]();
      const call = { ...request, prompts: [], lostCalls: 0 };
      const cli = {
        nextPrompt: async () => { call.prompts.push((await prompts.next()).value.message.content[0].text); },
        park: (id) => void request.options.mcpServers['custom-tools'].callTool({ name: 'read', arguments: {}, _meta: { 'claudecode/toolUseId': id } }),
        call,
      };
      const script = scripts[calls.length];
      const query = (async function* () { yield* script(cli); })();
      query.interrupt = vi.fn(async () => {});
      query.close = vi.fn();
      calls.push(Object.assign(call, { query }));
      return query;
    });
    return calls;
  }

  it('drops the process and continues the turn from the result of the tool pi kept running', async () => {
    const bridge = activate();
    const ui = bridge.start('gave-up').ui;
    const giveUp = Promise.withResolvers();
    const calls = injectScripts(async function* ({ nextPrompt, park, call }) {
      await nextPrompt();
      yield init('cc-first');
      yield { type: 'result', subtype: 'success', result: 'Answer 1.' };
      await nextPrompt();
      yield* toolUse('toolu_wait');
      park('toolu_wait');
      await giveUp.promise;
      yield gaveUp('toolu_wait');
      // Claude Code carries on from its own answer; pi is never asked for this call.
      call.lostCalls++;
      yield* toolUse('toolu_lost');
      park('toolu_lost');
      await new Promise(() => {});
    }, async function* ({ nextPrompt }) {
      await nextPrompt();
      yield init('cc-second');
      yield { type: 'result', subtype: 'success', result: 'Read it.' };
    });
    const first = { ...capturedContext(), tools: [readTool] };
    const answer = await run(bridge, first, { sessionId: 'gave-up' });
    const second = followUp(first, answer, 'Read the file.');
    const asked = await run(bridge, second, { sessionId: 'gave-up' });
    expect(asked.stopReason).toBe('toolUse');
    expect(asked.content).toMatchObject([{ type: 'toolCall', id: 'toolu_wait', name: 'read' }]);
    expect(calls).toHaveLength(1);

    giveUp.resolve();
    await vi.waitFor(() => expect(calls[0].query.close).toHaveBeenCalled());
    expect(calls[0].lostCalls).toBe(0);
    expect(__test.liveQueries.has('gave-up')).toBe(false);
    expect(__test.activeQueryContexts.size).toBe(0);
    expect(__test.getSharedSession('gave-up')).toMatchObject({ sessionId: 'cc-first', needsRebuild: true, forceRotate: true });
    expect(ui.notify).toHaveBeenCalledWith(expect.stringContaining('Claude Code stopped waiting for read'), 'warning');

    const told = await run(bridge, { ...second, messages: [...second.messages, asked, toolResult('toolu_wait')] }, { sessionId: 'gave-up' });
    expect(told.content).toEqual([{ type: 'text', text: 'Read it.' }]);
    expect(calls).toHaveLength(2);
    expect(calls[1].prompts).toEqual([expect.stringContaining('interrupted and resumed')]);
    expect(calls[1].options.resume).toEqual(expect.any(String));
    expect(calls[1].options.resume).not.toBe('cc-first');
    expect(__test.getSharedSession('gave-up')?.needsRebuild).toBeFalsy();
  });

  it('keeps the process when pi is waiting on it rather than running the tool', async () => {
    const bridge = activate();
    const events = [];
    const c = new QueryContext();
    c.currentPiStream = { push: (pushed) => events.push(pushed.type), end() {} };
    c.resetTurnState(bridge.model);
    const resolve = vi.fn();
    c.pendingToolCalls.set('toolu_stuck', { toolName: 'read', resolve });
    const query = (async function* () {
      yield gaveUp('toolu_stuck');
      yield { type: 'result', subtype: 'success', result: 'Carried on.' };
    })();
    query.close = vi.fn();
    c.activeQuery = query;
    await __test.consumeQuery(query, new Map(), bridge.model, () => false, c);
    expect(c.pendingToolCalls.size).toBe(0);
    expect(resolve).not.toHaveBeenCalled();
    expect(query.close).not.toHaveBeenCalled();
    expect(c.activeQuery).toBe(query);
    expect(c.turnOutput.content).toEqual([{ type: 'text', text: 'Carried on.' }]);
    expect(events).toContain('text_delta');
  });
});

describe('Felan discarded queries', () => {
  it.each(['result', 'rate_limit_event'])('drops an in-flight %s if the query is discarded during onResponse', async (type) => {
    const bridge = activate();
    const reporting = Promise.withResolvers();
    const release = Promise.withResolvers();
    const c = new QueryContext();
    const events = [];
    c.resetTurnState(bridge.model);
    c.currentPiStream = { push() {}, end() {} };
    c.currentOnResponse = async () => { reporting.resolve(); await release.promise; };
    const info = { status: 'rejected', utilization: 1, rateLimitType: 'five_hour' };
    if (type === 'result') c.heldRateLimit = info;
    const query = (async function* () {
      yield type === 'result'
        ? { type: 'result', subtype: 'success', result: 'Discarded answer.' }
        : { type: 'rate_limit_event', rate_limit_info: info };
    })();
    query.interrupt = async () => {};
    query.close = () => {};
    c.activeQuery = query;
    const consuming = __test.consumeQuery(query, new Map(), bridge.model, () => false, c);
    await reporting.promise;
    __test.discardRewrittenQuery(c);
    c.resetTurnState(bridge.model);
    c.currentPiStream = { push: event => events.push(event), end() {} };
    c.activeQuery = {};
    release.resolve();
    await consuming;

    expect(c.turnOutput.content).toEqual([]);
    expect(c.rateLimitRejection).toBeNull();
    expect(events).toEqual([]);
  });

  it('drops a discarded query result delivered after the replacement stream starts', async () => {
    const bridge = activate();
    const lateResult = Promise.withResolvers();
    const discardedDrained = Promise.withResolvers();
    const replacementStarted = Promise.withResolvers();
    const calls = [];
    __test.setQuery((request) => {
      const original = calls.length === 0;
      const query = (async function* () {
        await request.prompt[Symbol.asyncIterator]().next();
        if (original) {
          try {
            yield { type: 'assistant', message: { content: [{
              type: 'tool_use', id: 'toolu_rewrite', name: 'mcp__custom-tools__read', input: {},
            }] } };
            await lateResult.promise;
            yield { type: 'result', subtype: 'success', result: 'Discarded answer.' };
          } finally {
            discardedDrained.resolve();
          }
        } else {
          replacementStarted.resolve();
          await discardedDrained.promise;
          yield { type: 'result', subtype: 'success', result: 'Current answer.' };
        }
      })();
      query.interrupt = vi.fn(async () => {});
      // A message already in flight can arrive after the transport is closed.
      query.close = vi.fn();
      calls.push(query);
      return query;
    });
    const input = { ...capturedContext(), tools: [{ name: 'read', description: 'Read', parameters: { type: 'object', properties: {} } }] };
    const asked = await run(bridge, input, { sessionId: 'rewritten' });
    expect(asked.stopReason).toBe('toolUse');
    __test.markRebuildForSession('rewritten', 'session_compact');
    const replacement = bridge.provider.streamSimple(bridge.model, { ...input, messages: [
      ...input.messages, asked,
      { role: 'toolResult', toolCallId: 'toolu_rewrite', toolName: 'read', content: [{ type: 'text', text: 'file' }], isError: false, timestamp: 0 },
    ] }, { sessionId: 'rewritten' });
    await replacementStarted.promise;
    expect(calls).toHaveLength(2);
    expect(calls[0].close).toHaveBeenCalled();
    expect(__test.isQueryAbandoned(calls[0])).toBe(true);
    lateResult.resolve();

    const events = [];
    for await (const event of replacement) events.push(event);
    expect((await replacement.result()).content).toEqual([{ type: 'text', text: 'Current answer.' }]);
    expect(events.filter(event => event.type === 'text_delta').map(event => event.delta)).toEqual(['Current answer.']);
  });
});

describe('Felan Claude Code child environment', () => {
  it('does not mutate the daemon environment at activation or query time', async () => {
    vi.stubEnv('CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC', 'daemon-value');
    for (const key of anthropicKeys) vi.stubEnv(key, `test-${key}`);
    const before = { ...process.env };
    const bridge = activate();
    bridge.start('env-session');
    const calls = injectQuery();
    await run(bridge, capturedContext(), { sessionId: 'env-session' });
    await run(bridge);
    expect(process.env).toEqual(before);
    expect(calls).toHaveLength(2);
    for (const call of calls) expect(call.options.env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC).toBe('1');
  });

  it.each([false, true])('filters both query paths with inheritAnthropicEnvironment=%s', async (inheritAnthropicEnvironment) => {
    for (const key of anthropicKeys) vi.stubEnv(key, `test-${key}`);
    vi.stubEnv('FELAN_BRIDGE_TEST_ENV', 'preserved');
    const bridge = activate({ inheritAnthropicEnvironment });
    bridge.start('env-session');
    const calls = injectQuery();
    expect((await run(bridge, capturedContext(), { sessionId: 'env-session' })).stopReason).toBe('stop');
    expect((await run(bridge)).stopReason).toBe('stop');
    expect(calls).toHaveLength(2);
    for (const { options } of calls) {
      expect(options.env).toMatchObject({ ...__test.CC_CHILD_ENV, FELAN_BRIDGE_TEST_ENV: 'preserved' });
      for (const key of anthropicKeys) {
        if (inheritAnthropicEnvironment) expect(options.env[key]).toBe(`test-${key}`);
        else expect(options.env).not.toHaveProperty(key);
      }
    }
  });
});

describe('Felan prompt-only calls', () => {
  it.each([undefined, []])('uses a nonpersistent isolated query with tools=%s', async (tools) => {
    const bridge = activate();
    const calls = injectQuery();
    const output = await run(bridge, { ...context, tools });
    expect(output.stopReason).toBe('stop');
    expect(calls).toHaveLength(1);
    expect(calls[0].prompt).toBe(user.content);
    expect(calls[0].options).toMatchObject({ persistSession: false, maxTurns: 1, tools: [], systemPrompt: context.systemPrompt });
    expect(calls[0].query.close).toHaveBeenCalled();
    expect(__test.getSharedSession()).toBeNull();
  });

  it.each([undefined, [], null])('isolates a Models-service call with a synthetic session ID and tools=%s', async (tools) => {
    const bridge = activate();
    const calls = injectQuery();
    const sessionId = 'felan-models:3adc4ed4b815';
    const output = await run(bridge, { ...context, tools }, { sessionId });
    expect(output.stopReason).toBe('stop');
    expect(output.content).toEqual([{ type: 'text', text: 'Recommendation.' }]);
    expect(calls).toHaveLength(1);
    expect(calls[0].prompt).toBe(user.content);
    expect(calls[0].options).toMatchObject({ persistSession: false, maxTurns: 1, tools: [], systemPrompt: context.systemPrompt });
    expect(__test.getSharedSession(sessionId)).toBeNull();
  });

  it.each([undefined, 'felan-models:captured', 'untracked-session'])('isolates exact and embedded captured prompts for untracked sessionId=%s', async (sessionId) => {
    const bridge = activate();
    const { systemPrompt } = capturedContext();
    for (const prompt of [systemPrompt, `Wrapper\n${systemPrompt}\nInstructions.`]) {
      const calls = injectQuery([
        { type: 'system', subtype: 'init', session_id: 'cc-isolated' },
        { type: 'result', subtype: 'success', result: 'Isolated answer.' },
      ]);
      const output = await run(bridge, { ...context, systemPrompt: prompt }, { sessionId });
      expect(output.stopReason).toBe('stop');
      expect(calls).toHaveLength(1);
      expect(calls[0].options).toMatchObject({ persistSession: false, maxTurns: 1, systemPrompt: prompt });
      expect(calls[0].query.close).toHaveBeenCalled();
      expect(__test.getSharedSession(sessionId ?? null)).toBeNull();
    }
  });

  it.each(['new', 'resume', 'fork'])('fails closed for an uncaptured, tool-less live session after %s', async (reason) => {
    const bridge = activate();
    bridge.start('live-session', reason);
    const calls = injectQuery();
    const output = await run(bridge, context, { sessionId: 'live-session' });
    expect(output.stopReason).toBe('error');
    expect(output.errorMessage).toContain('prompt-capture: no capture');
    expect(calls).toHaveLength(0);
    expect(__test.getSharedSession('live-session')).toBeNull();
  });

  it.each(['captured-session', 'child-session'])('keeps exact and derived captures on the provider path for live sessionId=%s', async (sessionId) => {
    const bridge = activate();
    bridge.start(sessionId);
    const systemPrompt = `${PI_PREAMBLE}: Felan capture routing test.`;
    bridge.emit('before_agent_start', {
      messageType: 'user', prompt: '',
      systemPrompt,
      systemPromptOptions: { customPrompt: 'Retain captured instructions.' },
    });
    for (const prompt of [systemPrompt, `Child wrapper\n${systemPrompt}\nChild instructions.`]) {
      const calls = injectQuery([
        { type: 'system', subtype: 'init', session_id: 'cc-captured' },
        { type: 'result', subtype: 'success', result: 'Provider answer.' },
      ]);
      const output = await run(bridge, { ...context, systemPrompt: prompt }, { sessionId });
      expect(output.stopReason).toBe('stop');
      expect(calls).toHaveLength(1);
      expect(calls[0].options).not.toHaveProperty('persistSession', false);
      expect(calls[0].options.systemPrompt).toMatchObject({ type: 'preset', preset: 'claude_code' });
      expect(calls[0].options.systemPrompt.append).toContain('Retain captured instructions.');
      expect(calls[0].options.systemPrompt.append).not.toContain(PI_PREAMBLE);
      if (prompt !== systemPrompt) expect(calls[0].options.systemPrompt.append).toContain('Child wrapper');
      expect(__test.getSharedSession(sessionId)?.sessionId).toBe('cc-captured');
    }
  });

  it('untracks a shutdown session without untracking another live session', async () => {
    const a = activate();
    const b = activate();
    a.start('A');
    b.start('B');
    const calls = injectQuery();
    expect((await run(a, context, { sessionId: 'A' })).stopReason).toBe('error');
    expect(calls).toHaveLength(0);
    a.shutdown('A');
    expect((await run(a, context, { sessionId: 'A' })).stopReason).toBe('stop');
    expect(calls).toHaveLength(1);
    expect(calls[0].options.persistSession).toBe(false);
    const output = await run(b, context, { sessionId: 'B' });
    expect(output.stopReason).toBe('error');
    expect(output.errorMessage).toContain('prompt-capture: no capture');
    expect(calls).toHaveLength(1);
  });

  it.each([undefined, 'cleared-session'])('untracks cleared sessions with reset sessionId=%s', async (sessionId) => {
    const bridge = activate();
    bridge.start('cleared-session');
    __test.resetSharedSession(sessionId);
    const calls = injectQuery();
    expect((await run(bridge, context, { sessionId: 'cleared-session' })).stopReason).toBe('stop');
    expect(calls[0].options.persistSession).toBe(false);
  });

  it.each([undefined, 'felan-models:invalid-lifecycle'])('never tracks synthetic or undefined lifecycle sessionId=%s', async (sessionId) => {
    const bridge = activate();
    bridge.start(sessionId);
    const calls = injectQuery();
    expect((await run(bridge, context, { sessionId })).stopReason).toBe('stop');
    expect(calls[0].options.persistSession).toBe(false);
  });

  it('keeps a live session tracked after an SDK failure clears its mirror', async () => {
    const bridge = activate();
    bridge.start('failed-session');
    injectQuery([], new Error('SDK failure'));
    expect((await run(bridge, capturedContext(), { sessionId: 'failed-session' })).stopReason).toBe('error');
    const calls = injectQuery();
    const output = await run(bridge, context, { sessionId: 'failed-session' });
    expect(output.stopReason).toBe('error');
    expect(output.errorMessage).toContain('prompt-capture: no capture');
    expect(calls).toHaveLength(0);
  });

  it('normalizes transcript prompt and tool removals before selecting the isolated path', async () => {
    const bridge = activate();
    const calls = injectQuery();
    const tool = { name: 'read', description: 'read', parameters: { type: 'object', properties: {} } };
    const output = await run(bridge, { messages: [
      { role: 'system', content: context.systemPrompt, tools: [tool], timestamp: 0 },
      { role: 'system', content: '', toolsRemoved: ['read'], timestamp: 1 },
      user,
    ] });
    expect(output.stopReason).toBe('stop');
    expect(calls[0].options.persistSession).toBe(false);
    expect(calls[0].options.systemPrompt).toBe(context.systemPrompt);
  });

  it.each([false, true])('preserves images in isolated prompts with accompanying text=%s', async (withText) => {
    const bridge = activate();
    const calls = injectQuery();
    const image = { type: 'image', data: 'aW1hZ2U=', mimeType: 'image/png' };
    const content = [...(withText ? [{ type: 'text', text: 'Describe this image.' }] : []), image];
    const output = await run(bridge, { ...context, messages: [{ ...user, content }] });
    expect(output.stopReason).toBe('stop');
    expect(calls[0].options.persistSession).toBe(false);
    const input = [];
    for await (const message of calls[0].prompt) input.push(message);
    expect(input).toEqual([{
      type: 'user', parent_tool_use_id: null,
      message: { role: 'user', content: [
        ...(withText ? [{ type: 'text', text: 'Describe this image.' }] : []),
        { type: 'image', source: { type: 'base64', media_type: 'image/png', data: image.data } },
      ] },
    }]);
  });

  it.each([
    { label: 'tools', input: { ...context, tools: [{ name: 'read', description: 'read', parameters: {} }] } },
    { label: 'multiple messages', input: { ...context, messages: [user, user] } },
    { label: 'non-user message', input: { ...context, messages: [{ role: 'assistant', content: [], timestamp: 0 }] } },
  ])('preserves capture failures for $label instead of bypassing them', async ({ input, options }) => {
    const bridge = activate();
    const calls = injectQuery();
    const output = await run(bridge, input, options);
    expect(output.stopReason).toBe('error');
    expect(output.errorMessage).toContain('prompt-capture: no capture');
    expect(calls).toHaveLength(0);
  });

  it('keeps cacheRetention none routing for a session-scoped multi-message summary', async () => {
    const bridge = activate();
    bridge.start('summary');
    const calls = injectQuery();
    const output = await run(bridge, { ...context, messages: [user, user] }, { sessionId: 'summary', cacheRetention: 'none' });
    expect(output.stopReason).toBe('stop');
    expect(calls[0].options.persistSession).toBe(false);
  });

  it.each([
    PI_PREAMBLE,
    `Intro\n${PI_PREAMBLE}, with tools.`,
    'See docs/custom-provider.md and docs/packages.md.',
  ])('rejects isolated harness text: %s', async (systemPrompt) => {
    const bridge = activate();
    const calls = injectQuery();
    for (const options of [undefined, { sessionId: 'felan-models:guard' }, { cacheRetention: 'none', sessionId: 'summary' }]) {
      const output = await run(bridge, { ...context, systemPrompt }, options);
      expect(output.stopReason).toBe('error');
      expect(output.errorMessage).toContain('prompt-capture: refusing to send this prompt');
      expect(output.errorMessage).toContain('@felan-ai/ext-claude-code README (Compatibility section)');
      expect(output.errorMessage).toContain('/claude-code status');
      expect(output.errorMessage).not.toContain('Compatibility with other extensions');
    }
    expect(calls).toHaveLength(0);
  });

  it.each([`A quotation: ${PI_PREAMBLE}`, 'See docs/custom-provider.md.'])('allows non-harness references: %s', async (systemPrompt) => {
    const bridge = activate();
    injectQuery();
    expect((await run(bridge, { ...context, systemPrompt })).stopReason).toBe('stop');
  });
});

describe('Felan prompt capture against a real Pi session', () => {
  // The bridge ranks Pi's built-in prompt sections by name. This turn fails with a prompt-capture error
  // whenever Pi's builder renders a built-in section the bridge does not rank where Pi puts it.
  it('answers the first turn of a session whose prompt Pi itself rendered', async () => {
    const cwd = mkdtempSync(join(tmpdir(), 'claude-bridge-pi-prompt-'));
    const agentDir = process.env.PI_CODING_AGENT_DIR;
    const calls = injectLiveQuery();
    const { session } = await createTestSession({
      cwd, agentDir,
      sessionManager: SessionManager.inMemory(cwd),
      settingsManager: SettingsManager.inMemory({ compaction: { enabled: false }, retry: { enabled: false } }),
      extensionFactories: [(pi) => activateClaudeCodeBridge(pi, { settings: {}, agentDir, supportedModels: catalogModelRows })],
      model: {
        id: 'claude-sonnet-4-6', name: 'Claude Sonnet 4.6', api: 'claude-code', provider: 'claude-code', baseUrl: 'claude-code',
        reasoning: false, input: ['text'], contextWindow: 200000, maxTokens: 8192, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
      },
    });
    onTestFinished(async () => {
      await session.extensionRunner.emit({ type: 'session_shutdown' });
      session.dispose();
      rmSync(cwd, { recursive: true, force: true });
    });
    await session.bindExtensions({ onError: (error) => { throw new Error(error.error); } });
    expect(session.systemPrompt).toMatch(/<model>[^]*<cwd>/u);

    await session.prompt('ping');

    const answer = session.messages.at(-1);
    expect(answer.errorMessage).toBeUndefined();
    expect(answer).toMatchObject({ role: 'assistant', content: [{ type: 'text', text: 'Answer 1.' }] });
    expect(calls).toHaveLength(1);
  });
});

describe('Felan Claude Code authentication guidance', () => {
  const failures = ['Invalid API key', 'Please run /login', 'not logged in', 'authentication_error', 'OAuth token has expired', 'Invalid bearer token'];

  it.each(failures)('labels %s in provider and isolated result errors', async (failure) => {
    const bridge = activate();
    bridge.start('auth');
    injectQuery([{ type: 'result', subtype: 'success', is_error: true, result: failure }]);
    for (const options of [{ sessionId: 'auth' }, undefined]) {
      const output = await run(bridge, options ? capturedContext() : { messages: [user] }, options);
      expect(output.stopReason).toBe('error');
      expect(output.errorMessage).toContain('Claude Code is not signed in on this machine; run `claude` and then `/login`, then retry.');
      expect(output.errorMessage).toContain(failure);
      expect(output.errorMessage).not.toContain('inheritAnthropicEnvironment');
    }
  });

  it.each([false, true])('handles thrown SDK errors with inherited credentials=%s', async (inheritAnthropicEnvironment) => {
    vi.stubEnv('ANTHROPIC_AUTH_TOKEN', 'test-token');
    const bridge = activate({ inheritAnthropicEnvironment });
    bridge.start('auth');
    injectQuery([], new Error('Invalid bearer token'));
    for (const options of [{ sessionId: 'auth' }, undefined]) {
      const output = await run(bridge, options ? capturedContext() : { messages: [user] }, options);
      expect(output.errorMessage).toContain('run `claude` and then `/login`');
      expect(output.errorMessage.includes('inheritAnthropicEnvironment')).toBe(inheritAnthropicEnvironment);
      expect(output.errorMessage).not.toContain('test-token');
    }
  });

  it.each([{ sessionId: 'auth' }, undefined])('reports synchronous SDK failures on the stream with options=%s', async (options) => {
    const bridge = activate();
    bridge.start('auth');
    __test.setQuery(() => { throw new Error('Invalid API key'); });
    const output = await run(bridge, options ? capturedContext() : { messages: [user] }, options);
    expect(output.stopReason).toBe('error');
    expect(output.errorMessage).toContain('run `claude` and then `/login`');
  });

  it('retains query-time environment attribution when a later activation changes settings', async () => {
    vi.stubEnv('ANTHROPIC_API_KEY', 'test-key');
    const bridge = activate({ inheritAnthropicEnvironment: true });
    bridge.start('auth');
    __test.setQuery(() => {
      const query = (async function* () {
        activate({ inheritAnthropicEnvironment: false });
        yield { type: 'result', subtype: 'error_during_execution', errors: ['authentication_error'] };
      })();
      query.interrupt = async () => {};
      query.close = () => {};
      return query;
    });
    expect((await run(bridge, capturedContext(), { sessionId: 'auth' })).errorMessage).toContain('inheritAnthropicEnvironment');
  });

  it('does not diagnose a successful mention or unrelated error as an authentication failure', () => {
    expect(__test.resultErrorText({ type: 'result', subtype: 'success', result: 'Please run /login' })).toBeUndefined();
    expect(__test.resultErrorText({ type: 'result', subtype: 'error_during_execution', errors: ['overloaded'] })).toBe('overloaded');
    expect(__test.resultErrorText({ type: 'result', subtype: 'error_during_execution', error: { message: 'not logged in' } })).toContain('run `claude`');
    expect(__test.resultErrorText({ type: 'result', subtype: 'error_during_execution', result: 'not logged in' })).toContain('run `claude`');
  });
});

describe('Felan process-wide settings', () => {
  it('uses the latest activation settings even through the first registered provider', async () => {
    vi.stubEnv('ANTHROPIC_BASE_URL', 'https://example.invalid');
    const first = activate({ pathToClaudeCodeExecutable: '/old/claude', inheritAnthropicEnvironment: false });
    first.start('settings');
    activate({ pathToClaudeCodeExecutable: '/latest/claude', inheritAnthropicEnvironment: true, strictMcpConfig: false, autoMemoryEnabled: true });
    const calls = injectQuery();
    await run(first, capturedContext(), { sessionId: 'settings' });
    await run(first);
    expect(calls).toHaveLength(2);
    for (const { options } of calls) {
      expect(options.pathToClaudeCodeExecutable).toBe('/latest/claude');
      expect(options.env.ANTHROPIC_BASE_URL).toBe('https://example.invalid');
    }
    expect(calls[0].options.extraArgs).not.toHaveProperty('strict-mcp-config');
    expect(calls[0].options.settings.autoMemoryEnabled).toBe(true);
  });
});

describe('Felan Claude Code worker sessions', () => {
  const tool = { name: 'read', description: 'Read', parameters: { type: 'object', properties: {} } };

  function worker(id, systemPrompt) {
    const handlers = new Map();
    registerClaudeCodeWorkerHooks({ on: (event, handler) => handlers.set(event, handler) });
    const ctx = { cwd: process.env.PI_CODING_AGENT_DIR, ui: { notify: vi.fn() },
      sessionManager: { getSessionId: () => id }, getSystemPrompt: () => systemPrompt };
    return { handlers, emit: (event, data = {}) => handlers.get(event)?.(data, ctx) };
  }

  it('serves a worker that loads only the worker hooks with its own instructions and cwd', async () => {
    const bridge = activate();
    const systemPrompt = 'Felan worker test: rendered worker prompt.';
    const memoryWorker = worker('memory-worker', systemPrompt);
    await memoryWorker.emit('session_start', { reason: 'resume' });
    await memoryWorker.emit('before_agent_start', { messageType: 'user', prompt: 'Process the staged input.', systemPrompt,
      systemPromptOptions: { appendSystemPrompt: 'Edit only staged memory.', selectedTools: ['read'] } });
    const calls = injectLiveQuery();
    const output = await run(bridge, { systemPrompt, messages: [user], tools: [tool] }, { sessionId: 'memory-worker' });
    expect(output.stopReason).toBe('stop');
    expect(calls).toHaveLength(1);
    expect(calls[0].options.systemPrompt.append).toContain('Edit only staged memory.');
    expect(calls[0].options.cwd).toBe(process.env.PI_CODING_AGENT_DIR);
    expect(calls[0].exited).toBe(false);
    await memoryWorker.emit('session_shutdown');
    expect(calls[0].exited).toBe(true);
    expect(__test.liveQueries.has('memory-worker')).toBe(false);
    expect(sessionCwdFor('memory-worker')).toBe(process.cwd());
  });

  it('registers no worker hooks before the provider activates', async () => {
    vi.resetModules();
    const fresh = await import('../src/bridge/index.js');
    const on = vi.fn();
    fresh.registerClaudeCodeWorkerHooks({ on });
    expect(on).not.toHaveBeenCalled();
  });
});

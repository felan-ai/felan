import type {
  ExtensionContext,
  FelanExtensionAPI,
  LogRecord,
  ToolDefinition,
} from '@felan-ai/agent-core';
import type { SessionExecution, SessionsService } from '@felan-ai/agent-core';
import { createLogger, FELAN_THINKING_LEVELS, SessionsServiceError, parseModelReference } from '@felan-ai/agent-core';
import { describe, expect, it, vi } from 'vitest';
import {
  createSubagentsExtension,
  type SubagentDescriptor,
} from '../src/index.js';

const descriptor = {
  id: 'reviewer',
  description: 'Review\nchanges',
  thinking: 'high' as const,
  defaultMaxTurns: 7,
  allowNesting: false,
};
describe('@felan-ai/ext-subagents', () => {
  it('registers exactly the canonical tools with a descriptor-derived enum', () => {
    const harness = createHarness();

    expect([...harness.tools.keys()]).toEqual([
      'Agent',
      'list_subagents',
      'get_subagent_result',
      'steer_subagent',
      'cancel_subagent',
    ]);
    const schema = harness.tools.get('Agent')!.parameters as any;
    expect(schema.properties.subagent_type.anyOf).toEqual([
      expect.objectContaining({ const: 'reviewer' }),
    ]);
    expect(schema.properties.thinking.enum).toEqual(FELAN_THINKING_LEVELS);
    expect(schema.properties.max_turns.description).toContain('final result');
    expect(schema.properties.timeout_seconds.description).toContain('Wall-clock');
    expect(Object.keys(schema.properties)).toEqual([
      'prompt',
      'description',
      'subagent_type',
      'model',
      'thinking',
      'max_turns',
      'timeout_seconds',
    ]);
    const resultSchema = harness.tools.get('get_subagent_result')!.parameters as any;
    expect(Object.keys(resultSchema.properties)).toEqual(['agent_id', 'acknowledge_completion']);
    expect(harness.capabilities).toEqual([
      expect.objectContaining({
        id: 'subagents',
        instructions: expect.stringMatching(/reviewer \(Review changes; thinking: high\).*xhigh model tier selectively.*always run asynchronously.*disjoint scope.*hard assistant-turn budget.*Completion notices.*one active task per session/s),
      }),
    ]);
    expect(harness.tools.get('Agent')!.description).toBe(
      'Start a tracked asynchronous child agent and return its queued record after admission. The subagents system capability supplies type descriptions; the subagent_type schema lists every valid type ID.',
    );
    expect(harness.tools.get('Agent')!.description).not.toContain('Review changes');
    expect((schema.properties.model as any).description).toContain('xhigh');
    expect(harness.tools.get('Agent')!.promptSnippet).toContain('asynchronous');
    expect(harness.tools.get('get_subagent_result')!.description).toContain('acknowledge_completion');
    expect((harness.tools.get('list_subagents')!.parameters as any).properties.limit.maximum).toBe(50);
  });

  it('forwards explicit completion acknowledgement without changing the default read', async () => {
    const harness = createHarness();

    await execute(harness, 'get_subagent_result', { agent_id: 'child' });
    expect(harness.host.execution).toHaveBeenNthCalledWith(1, 'child', { acknowledge: false });

    await execute(harness, 'get_subagent_result', {
      agent_id: 'child',
      acknowledge_completion: true,
    });
    expect(harness.host.execution).toHaveBeenNthCalledWith(2, 'child', { acknowledge: true });
  });

  it('uses definition settings before parent fallbacks', async () => {
    const harness = createHarness();
    const result = await execute(harness, 'Agent', {
      prompt: 'Review',
      description: 'review',
      subagent_type: 'reviewer',
    });

    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({
        label: 'reviewer',
        model: { provider: 'provider', id: 'model' },
        thinking: 'high',
        maxTurns: 7,
      }),
      undefined,
    );
    expect(resultText(result)).toContain('status: running');
  });

  it('uses definition model and thinking over tool arguments', async () => {
    const planner = { provider: 'anthropic', id: 'claude-opus-4-6' } as any;
    const lowModel = { provider: 'openai-codex', id: 'gpt-5.6-luna' } as any;
    const harness = createHarness({
      descriptor: {
        id: 'explore',
        description: 'Explore changes',
        model: 'low',
        thinking: 'off',
        allowNesting: false,
      },
      parentModel: planner,
      parentThinking: 'max',
      models: [planner, lowModel],
    });

    expect(harness.capabilities[0]?.instructions).toContain('model: low');
    expect(harness.capabilities[0]?.instructions).toContain('thinking: off');
    expect(harness.tools.get('Agent')!.description).not.toContain('model: low');

    await execute(harness, 'Agent', {
      prompt: 'Explore',
      description: 'explore',
      subagent_type: 'explore',
      model: 'inherit',
      thinking: 'high',
    });

    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({
        model: parseModelReference('openai-codex/gpt-5.6-luna')!,
        thinking: 'off',
      }),
      undefined,
    );

    await execute(harness, 'Agent', {
      prompt: 'Explore',
      description: 'explore',
      subagent_type: 'explore',
      model: 'auto',
      thinking: 'max',
    });
    expect(harness.host.create).toHaveBeenNthCalledWith(
      2,
      expect.objectContaining({
        model: parseModelReference('openai-codex/gpt-5.6-luna')!,
        thinking: 'off',
      }),
      undefined,
    );
  });

  it('preserves Pi max thinking in the request', async () => {
    const harness = createHarness({
      descriptor: {
        id: 'reviewer',
        description: 'Review changes',
        allowNesting: false,
      },
      parentThinking: 'max',
    });
    await execute(harness, 'Agent', {
      prompt: 'Review',
      description: 'review',
      subagent_type: 'reviewer',
      thinking: 'max',
    });

    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({ thinking: 'max' }),
      undefined,
    );
  });

  it('normalizes an inherited Pi minimal thinking level to low', async () => {
    const harness = createHarness({
      descriptor: {
        id: 'reviewer',
        description: 'Review changes',
        allowNesting: false,
      },
      parentThinking: 'minimal',
    });
    await execute(harness, 'Agent', {
      prompt: 'Review',
      description: 'review',
      subagent_type: 'reviewer',
    });

    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({ thinking: 'low' }),
      undefined,
    );
  });

  it('normalizes validation and host failures without throwing', async () => {
    const harness = createHarness();
    for (const model of ['auto', 'preferred-model', '/model', 'provider/']) {
      const invalidModel = await execute(harness, 'Agent', {
        prompt: 'Review',
        description: 'review',
        subagent_type: 'reviewer',
        model,
      });
      expect(resultText(invalidModel)).toContain('unsupported_model');
      expect(resultText(invalidModel)).toContain('xhigh');
    }
    expect(harness.host.create).not.toHaveBeenCalled();

    (harness.host.cancel as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new SessionsServiceError('inaccessible', 'not yours'));
    const denied = await execute(harness, 'cancel_subagent', { agent_id: 'child' });
    expect(resultText(denied)).toBe('Subagent error: not_child — not yours');
  });

  it.each([
    { tool: 'Agent', method: 'create', params: { prompt: 'Review', description: 'review', subagent_type: 'reviewer' } },
    { tool: 'list_subagents', method: 'executions', params: {} },
    { tool: 'get_subagent_result', method: 'execution', params: { agent_id: 'child' } },
    { tool: 'steer_subagent', method: 'steer', params: { agent_id: 'child', message: 'focus' } },
    { tool: 'cancel_subagent', method: 'cancel', params: { agent_id: 'child' } },
  ] as const)('reports parent_unavailable when $tool cannot use session services', async ({ tool, method, params }) => {
    const harness = createHarness();
    harness.host[method].mockRejectedValueOnce(new SessionsServiceError('unavailable', 'parent is closing'));

    const result = await execute(harness, tool, params);

    expect(result.details).toEqual({ error: { code: 'parent_unavailable', message: 'parent is closing' } });
    expect(resultText(result)).toContain('parent_unavailable');
    expect(resultText(result)).toContain('parent is closing');
  });

  it('accepts inheritance and exact provider/model selectors', async () => {
    const harness = createHarness();

    await execute(harness, 'Agent', {
      prompt: 'Review',
      description: 'review',
      subagent_type: 'reviewer',
      model: 'inherit',
    });
    await execute(harness, 'Agent', {
      prompt: 'Review',
      description: 'review',
      subagent_type: 'reviewer',
      model: 'provider/exact-model',
    });

    expect(harness.host.create).toHaveBeenNthCalledWith(
      1,
      expect.objectContaining({ model: parseModelReference('provider/model')! }),
      undefined,
    );
    expect(harness.host.create).toHaveBeenNthCalledWith(
      2,
      expect.objectContaining({ model: parseModelReference('provider/exact-model')! }),
      undefined,
    );
  });

  it('resolves model tiers with current-provider preference independently of thinking', async () => {
    const anthropicPlanner = { provider: 'anthropic', id: 'claude-opus-4-6' } as any;
    const anthropicTarget = { provider: 'anthropic', id: 'claude-haiku-4-5' } as any;
    const openaiTarget = { provider: 'openai-codex', id: 'gpt-5.6-luna' } as any;
    const harness = createHarness({
      descriptor: {
        id: 'reviewer',
        description: 'Review changes',
        allowNesting: false,
      },
      parentModel: anthropicPlanner,
      parentThinking: 'max',
      models: [openaiTarget, anthropicTarget],
    });

    await execute(harness, 'Agent', {
      prompt: 'Review',
      description: 'review',
      subagent_type: 'reviewer',
      model: 'low',
    });

    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({
        model: parseModelReference('anthropic/claude-haiku-4-5')!,
        thinking: 'max',
      }),
      undefined,
    );
  });

  it('resolves the exceptional xhigh tier to an authenticated model', async () => {
    const fable = { provider: 'anthropic', id: 'claude-fable-5' } as any;
    const harness = createHarness({
      parentModel: { provider: 'openai-codex', id: 'gpt-5.6-sol' },
      models: [fable],
    });

    await execute(harness, 'Agent', {
      prompt: 'Review the architecture',
      description: 'review architecture',
      subagent_type: 'reviewer',
      model: 'xhigh',
    });

    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({ model: parseModelReference('anthropic/claude-fable-5')! }),
      undefined,
    );
  });

  it('reports an unavailable tier before calling the host', async () => {
    const harness = createHarness({ models: [] });

    const result = await execute(harness, 'Agent', {
      prompt: 'Review',
      description: 'review',
      subagent_type: 'reviewer',
      model: 'medium',
    });

    expect(resultText(result)).toContain('no authenticated model is available for the medium tier');
    expect(harness.host.create).not.toHaveBeenCalled();
  });

  it('uses the classifier tier when the descriptor has no model', async () => {
    const anthropicOpus = { provider: 'anthropic', id: 'claude-opus-4-6' } as any;
    const classify = vi.fn(async () => ({
      answers: { model_tier: { type: 'choice', choice: 'high' } },
      metadata: { provider: 'typesafe', model: 'jev-latest' },
    }));
    const harness = createHarness({
      descriptor: { id: 'general', description: 'General purpose', allowNesting: true },
      parentModel: { provider: 'openai-codex', id: 'gpt-5.6-sol' },
      models: [anthropicOpus],
      runtime: { classifier: { classify } },
    });

    const result = await execute(harness, 'Agent', {
      prompt: 'Investigate a hard concurrency bug',
      description: 'debug',
      subagent_type: 'general',
    });

    expect(classify).toHaveBeenCalledTimes(1);
    const [state, questions] = classify.mock.calls[0]! as unknown as [any, Record<string, { criteria: Record<string, string> }>];
    expect(state).toMatchObject({
      prompt: 'Investigate a hard concurrency bug',
      description: 'debug',
      subagent_type: 'general',
      agent_description: 'General purpose',
    });
    expect(Object.keys(questions.model_tier!.criteria)).toEqual(['low', 'medium', 'high', 'xhigh']);
    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({ model: parseModelReference('anthropic/claude-opus-4-6')! }),
      undefined,
    );
    expect(resultText(result)).toContain('status: running');
  });

  it('keeps the descriptor model ahead of the call model without classifying', async () => {
    const anthropicOpus = { provider: 'anthropic', id: 'claude-opus-4-6' } as any;
    const classify = vi.fn();
    const harness = createHarness({
      descriptor: {
        id: 'reviewer',
        description: 'Review changes',
        model: 'high',
        allowNesting: false,
      },
      models: [anthropicOpus],
      runtime: { classifier: { classify } },
    });

    await execute(harness, 'Agent', {
      prompt: 'Review',
      description: 'review',
      subagent_type: 'reviewer',
      model: 'provider/explicit-model',
    });

    expect(classify).not.toHaveBeenCalled();
    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({ model: parseModelReference('anthropic/claude-opus-4-6')! }),
      undefined,
    );
  });

  it.each([
    ['anthropic/claude-opus-5-5', 'anthropic/claude-opus-5-5'],
    ['low', 'openai-codex/gpt-5.6-luna'],
    ['inherit', 'provider/model'],
  ])('uses explicit model %s without calling the classifier', async (model, expected) => {
    const anthropicOpus = { provider: 'anthropic', id: 'claude-opus-5-5' } as any;
    const openaiLow = { provider: 'openai-codex', id: 'gpt-5.6-luna' } as any;
    const classify = vi.fn(async () => ({
      answers: { model_tier: { type: 'choice', choice: 'high' } },
    }));
    const harness = createHarness({
      descriptor: { id: 'general', description: 'General purpose', allowNesting: true },
      models: [anthropicOpus, openaiLow],
      runtime: { classifier: { classify } },
    });

    await execute(harness, 'Agent', {
      prompt: 'Task',
      description: 'task',
      subagent_type: 'general',
      model,
    });

    expect(classify).not.toHaveBeenCalled();
    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({ model: parseModelReference(expected)! }),
      undefined,
    );
  });

  it('reports an unavailable explicit tier without classifying or spawning', async () => {
    const classify = vi.fn();
    const harness = createHarness({ models: [], runtime: { classifier: { classify } } });

    const result = await execute(harness, 'Agent', {
      prompt: 'Review', description: 'review', subagent_type: 'reviewer', model: 'high',
    });

    expect(resultText(result)).toContain('no authenticated model is available for the high tier');
    expect(classify).not.toHaveBeenCalled();
    expect(harness.host.create).not.toHaveBeenCalled();
  });

  it('falls back to the parent model if the classified tier is unavailable', async () => {
    const classify = vi.fn(async () => ({ answers: { model_tier: { type: 'choice', choice: 'xhigh' } } }));
    const harness = createHarness({
      descriptor: { id: 'general', description: 'General purpose', allowNesting: true },
      parentModel: { provider: 'openai-codex', id: 'gpt-5.6-sol' },
      models: [],
      runtime: { classifier: { classify } },
    });

    const result = await execute(harness, 'Agent', {
      prompt: 'Task', description: 'task', subagent_type: 'general',
    });

    expect(resultText(result)).toContain('status: running');
    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({ model: parseModelReference('openai-codex/gpt-5.6-sol')! }),
      undefined,
    );
  });

  it('falls back to the parent model and logs a warn when the classifier fails', async () => {
    const logs: LogRecord[] = [];
    const classify = vi.fn(async () => { throw new Error('classifier unavailable'); });
    const harness = createHarness({
      descriptor: { id: 'general', description: 'General purpose', allowNesting: true },
      runtime: {
        classifier: { classify },
        logger: createLogger({ level: 'debug', destination: { write: (record) => { logs.push(record); } } }),
      },
    });

    await execute(harness, 'Agent', {
      prompt: 'Task',
      description: 'task',
      subagent_type: 'general',
    });

    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({ model: parseModelReference('provider/model')! }),
      undefined,
    );
    const warning = logs.find((record) => record.level === 'warn');
    expect(warning?.fields).toMatchObject({ component: 'subagent-model', outcome: 'failed' });
    expect(JSON.stringify(warning)).not.toContain('Task');
  });

  it('falls back to the parent model when the classifier returns an invalid choice', async () => {
    const classify = vi.fn(async () => ({ answers: { model_tier: { type: 'choice', choice: 'urgent' } } }));
    const harness = createHarness({
      descriptor: { id: 'general', description: 'General purpose', allowNesting: true },
      runtime: { classifier: { classify } },
    });

    await execute(harness, 'Agent', {
      prompt: 'Task',
      description: 'task',
      subagent_type: 'general',
    });

    expect(harness.host.create).toHaveBeenCalledWith(
      expect.objectContaining({ model: parseModelReference('provider/model')! }),
      undefined,
    );
  });

  it('maps list, result, steer, and cancel requests to the host', async () => {
    const harness = createHarness();
    await execute(harness, 'list_subagents', { include_descendants: true, limit: 5 });
    await execute(harness, 'get_subagent_result', { agent_id: 'child' });
    await execute(harness, 'steer_subagent', { agent_id: 'child', message: 'focus' });
    await execute(harness, 'cancel_subagent', { agent_id: 'child', reason: 'stop' });

    expect(harness.host.executions).toHaveBeenCalledWith({ includeDescendants: true });
    expect(harness.host.execution).toHaveBeenCalledWith('child', { acknowledge: false });
    expect(harness.host.steer).toHaveBeenCalledWith('child', 'focus', undefined);
    expect(harness.host.cancel).toHaveBeenCalledWith('child', 'stop', undefined);
  });

  it.each([
    { tool: 'steer_subagent', method: 'steer', params: { agent_id: 'child', message: 'focus' }, args: ['child', 'focus'] },
    { tool: 'cancel_subagent', method: 'cancel', params: { agent_id: 'child', reason: 'stop' }, args: ['child', 'stop'] },
  ] as const)('lets $tool stop waiting when the parent run is aborted', async ({ tool, method, params, args }) => {
    const harness = createHarness();
    const { signal } = new AbortController();

    await harness.tools.get(tool)!.execute('call', params, signal, undefined, harness.context as Parameters<ToolDefinition['execute']>[4]);

    expect(harness.host[method]).toHaveBeenCalledWith(...args, { signal });
  });

  it('renders bounded list status without result bodies or errors', async () => {
    const harness = createHarness();
    (harness.host.executions as ReturnType<typeof vi.fn>).mockResolvedValueOnce({
      items: [{ ...harness.record, result: { text: 'private result body', error: 'private error', truncated: false } }],
    });

    const result = await execute(harness, 'list_subagents', { limit: 1 });
    expect(resultText(result)).toContain('status: running');
    expect(resultText(result)).not.toContain('private result body');
    expect(resultText(result)).not.toContain('private error');
    expect((result as any).details[0]).not.toHaveProperty('result');
    expect((result as any).details[0]).not.toHaveProperty('error');
  });

  it('renders normalized terminal error codes without changing the tool surface', async () => {
    const harness = createHarness();
    harness.host.execution.mockResolvedValueOnce({ ...harness.record, state: 'failed',
      result: { text: '', error: 'model_request_failed: Model transport failed', truncated: false } });

    const result = await execute(harness, 'get_subagent_result', { agent_id: 'child' });

    expect(resultText(result)).toContain('model_request_failed: Model transport failed');
    expect([...harness.tools.keys()]).toHaveLength(5);
  });

  it('keeps the canonical surface available when no agent types are configured', async () => {
    const harness = createHarness();
    const tools = new Map<string, ToolDefinition<any, any, any>>();
    createSubagentsExtension(harness.host as unknown as SessionsService, [])({
      registerCapability: () => {},
      registerTool: (tool: ToolDefinition<any, any, any>) => tools.set(tool.name, tool),
      getThinkingLevel: () => 'medium',
    } as unknown as FelanExtensionAPI);

    expect([...tools.keys()]).toEqual([...harness.tools.keys()]);
    const result = await tools.get('Agent')!.execute(
      'call',
      { prompt: 'Work', description: 'work', subagent_type: 'general-purpose' },
      undefined,
      undefined,
      { model: { provider: 'provider', id: 'model' } } as Parameters<ToolDefinition['execute']>[4],
    );
    expect(resultText(result)).toContain('unknown_agent_type');
    expect(harness.host.create).not.toHaveBeenCalled();
  });
});

function createHarness(options: {
  parentThinking?: 'minimal' | 'medium' | 'max';
  descriptor?: SubagentDescriptor;
  parentModel?: any;
  models?: any[];
  scopedModels?: any[];
  runtime?: Record<string, unknown>;
} = {}) {
  const tools = new Map<string, ToolDefinition<any, any, any>>();
  const capabilities: Array<{ id: string; instructions: string }> = [];
  const record: SessionExecution = { id: 'child', parent: 'parent', label: 'reviewer', description: 'review', state: 'running', createdAt: '2026-01-01T00:00:00.000Z' };
  const selectedDescriptor = options.descriptor ?? descriptor;
  const parentModel = options.parentModel ?? { provider: 'provider', id: 'model' };
  const models = options.models ?? [
    parentModel,
    { provider: 'provider', id: 'exact-model' },
  ];
  const host = {
    current: { id: 'parent', root: 'root' },
    create: vi.fn(async () => record), executions: vi.fn(async () => ({ items: [record] })),
    execution: vi.fn(async () => record), steer: vi.fn(async () => {}), cancel: vi.fn(async () => {}),
  };
  const pi = {
    ...(options.runtime === undefined ? {} : { runtime: options.runtime }),
    registerCapability: (capability: { id: string; instructions: string }) => capabilities.push(capability),
    registerTool: (tool: ToolDefinition<any, any, any>) => tools.set(tool.name, tool),
    getThinkingLevel: () => options.parentThinking ?? 'medium',
  } as unknown as FelanExtensionAPI;
  createSubagentsExtension(host as unknown as SessionsService, [{ descriptor: selectedDescriptor, prompt: 'Work' }])(pi);
  const context = {
    model: parentModel,
    modelRegistry: {
      getAvailable: () => models,
    },
    scopedModels: (options.scopedModels ?? []).map((model) => ({ model })),
  } as unknown as ExtensionContext;
  return { pi, tools, host, capabilities, context, record };
}

async function execute(
  harness: ReturnType<typeof createHarness>,
  name: string,
  params: Record<string, unknown>,
) {
  const tool = harness.tools.get(name)!;
  return tool.execute('call', params, undefined, undefined, harness.context as Parameters<ToolDefinition['execute']>[4]);
}

function resultText(result: { content: Array<{ type: string; text?: string }> }): string | undefined {
  return result.content.find((entry) => entry.type === 'text')?.text;
}

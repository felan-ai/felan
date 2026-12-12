import { describe, expect, it, vi } from 'vitest';
import {
  selectDynamicThinkingLevel,
  supportsDynamicThinking,
  builtinProviders,
  getSupportedThinkingLevels,
  type Api,
  type Classifier,
  type Model,
} from '../src/index.js';

const evidence = { conversation: [{ role: 'user', text: 'Earlier request' }], tool_activity: [] } as const;

function model(provider: string, api: Api, id: string, supported = false): Model<Api> {
  return {
    provider, api, id, reasoning: true, input: ['text'],
    thinkingLevelMap: { off: null, low: 'low', medium: 'medium', high: 'high', xhigh: 'xhigh', max: 'max' },
    compat: { supportsMidConvoEffort: supported },
  } as Model<Api>;
}

function classifier(choice: string): Classifier & { classify: ReturnType<typeof vi.fn> } {
  return { classify: vi.fn().mockResolvedValue({ answers: { effort: { type: 'choice', choice } } }) };
}

describe('dynamic thinking selection', () => {
  it.each(['openai', 'openai-codex'])('uses the real %s GPT-6.3 Astra catalog and excludes off', async (provider) => {
    const astra = builtinProviders().find(candidate => candidate.id === provider)?.getModels()
      .find(candidate => candidate.id === 'gpt-6.3-astra');
    expect(astra).toBeDefined();
    expect(astra!.thinkingLevelMap?.off).toBeNull();
    expect(getSupportedThinkingLevels(astra!)).not.toContain('off');
    const effort = classifier('low');
    expect(await selectDynamicThinkingLevel(effort, astra!, 'Help', evidence, 'high')).toBe('low');
    expect(Object.keys(effort.classify.mock.calls[0]?.[1].effort.criteria)).not.toContain('off');
    expect(await selectDynamicThinkingLevel(classifier('off'), astra!, 'Help', evidence, 'high')).toBeUndefined();
  });
  it('selects model-supported efforts using provider-specific guidance and bounded evidence', async () => {
    const codex = classifier('high');
    const selected = await selectDynamicThinkingLevel(
      codex, model('openai-codex', 'openai-codex-responses', 'gpt-6-sol', true),
      'Investigate a race condition', evidence, 'low',
    );
    expect(selected).toBe('high');
    expect(codex.classify).toHaveBeenCalledOnce();
    expect(codex.classify.mock.calls[0]?.[0]).toMatchObject({ request: 'Investigate a race condition', session: evidence });
    expect(codex.classify.mock.calls[0]?.[1].effort.criteria.high).toMatch(/complex|debug/iu);

    const anthropic = classifier('medium');
    expect(await selectDynamicThinkingLevel(
      anthropic, model('anthropic', 'anthropic-messages', 'claude-opus-5-5', true),
      'Write a summary', evidence, 'high',
    )).toBe('medium');
    expect(anthropic.classify.mock.calls[0]?.[1].effort.criteria.medium).toBeTruthy();
  });

  it('does not classify an unsupported provider or accept an invalid answer', async () => {
    const unsupported = classifier('low');
    expect(await selectDynamicThinkingLevel(
      unsupported, model('custom', 'openai-responses', 'gpt-6-sol', true), 'Help', evidence, 'high',
    )).toBeUndefined();
    expect(unsupported.classify).not.toHaveBeenCalled();

    expect(await selectDynamicThinkingLevel(
      classifier('off'), model('openai-codex', 'openai-codex-responses', 'gpt-6-astra', true),
      'Help', evidence, 'high',
    )).toBeUndefined();
  });

  it.each(['openai-codex', 'openai'])(
    'classifies GPT-6.1 Sol effort on %s Codex Responses', async (provider) => {
      const effort = classifier('low');
      expect(await selectDynamicThinkingLevel(
        effort, model(provider, 'openai-codex-responses', 'gpt-6.1-sol', true),
        'Give a concise answer', evidence, 'high',
      )).toBe('low');
      expect(effort.classify).toHaveBeenCalledOnce();
      expect(Object.keys(effort.classify.mock.calls[0]?.[1].effort.criteria))
        .toEqual(['low', 'medium', 'high', 'xhigh', 'max']);
    },
  );

  it.each(['gpt-6-astra', 'gpt-6-sol', 'gpt-6.1-sol', 'gpt-6-luna', 'gpt-6.1-terra', 'gpt-6.2-astra', 'gpt-6.2-sol'])(
    'classifies %s effort on official OpenAI Responses', async (id) => {
      const effort = classifier('low');
      expect(await selectDynamicThinkingLevel(
        effort, model('openai', 'openai-responses', id, true),
        'Give a concise answer', evidence, 'high',
      )).toBe('low');
      expect(effort.classify).toHaveBeenCalledOnce();
    },
  );

  it.each([
    ['openai-codex', 'openai-codex-responses'],
    ['openai', 'openai-codex-responses'],
    ['openai', 'openai-responses'],
  ] as const)('classifies GPT-6.2 Sol and future flagged models on %s/%s', async (provider, api) => {
    for (const id of ['gpt-6.2-sol', 'future-effort-model']) {
      const effort = classifier('low');
      expect(await selectDynamicThinkingLevel(
        effort, model(provider, api, id, true), 'Give a concise answer', evidence, 'high',
      )).toBe('low');
      expect(effort.classify).toHaveBeenCalledOnce();
    }
  });

  it.each([
    ['openai-codex', 'openai-codex-responses'],
    ['openai', 'openai-codex-responses'],
    ['openai', 'openai-responses'],
  ] as const)('rejects unflagged models on %s/%s even with extension support', async (provider, api) => {
    for (const id of ['gpt-6-sol', 'gpt-6-cyber']) {
      const unflagged = model(provider, api, id);
      expect(supportsDynamicThinking(unflagged, () => true)).toBe(false);
      delete unflagged.compat;
      expect(supportsDynamicThinking(unflagged, () => true)).toBe(false);
      const effort = classifier('low');
      expect(await selectDynamicThinkingLevel(
        effort, unflagged, 'Give a concise answer', evidence, 'high', undefined, () => true,
      )).toBeUndefined();
      expect(effort.classify).not.toHaveBeenCalled();
    }
  });

  it.each([
    ['openai', 'openai-responses', 'gpt-5.4', false],
    ['openai', 'openai-completions', 'gpt-6-astra', true],
    ['openai-codex', 'openai-responses', 'gpt-6-astra', true],
    ['OpenAI', 'openai-responses', 'gpt-6-astra', true],
    ['custom', 'openai-codex-responses', 'gpt-6-astra', true],
  ] as const)('keeps %s/%s/%s ineligible', async (provider, api, id, supported) => {
    const effort = classifier('low');
    expect(await selectDynamicThinkingLevel(
      effort, model(provider, api, id, supported),
      'Give a concise answer', evidence, 'high',
    )).toBeUndefined();
    expect(effort.classify).not.toHaveBeenCalled();
  });

  it('classifies another provider only when an extension declares native thinking updates', async () => {
    const bridged = model('claude-code', 'claude-code' as Api, 'claude-opus-5-5');
    const declined = classifier('low');
    expect(await selectDynamicThinkingLevel(declined, bridged, 'Help', evidence, 'high')).toBeUndefined();
    expect(await selectDynamicThinkingLevel(declined, bridged, 'Help', evidence, 'high', undefined, () => false))
      .toBeUndefined();
    expect(declined.classify).not.toHaveBeenCalled();

    const native = vi.fn(() => true);
    const effort = classifier('low');
    expect(await selectDynamicThinkingLevel(effort, bridged, 'Help', evidence, 'high', undefined, native)).toBe('low');
    expect(native).toHaveBeenCalledWith(bridged);
    expect(effort.classify.mock.calls[0]?.[1].effort.criteria.high).toMatch(/Claude/u);

    const openai = classifier('low');
    expect(await selectDynamicThinkingLevel(
      openai, model('openai', 'openai-responses', 'gpt-5.4'), 'Help', evidence, 'high', undefined, () => true,
    )).toBeUndefined();
    expect(await selectDynamicThinkingLevel(
      openai, model('anthropic', 'anthropic-messages', 'claude-opus-4-8'), 'Help', evidence, 'high', undefined, () => true,
    )).toBeUndefined();
    expect(openai.classify).not.toHaveBeenCalled();
  });

  it('keeps the current level when classification fails, is uncertain, or is aborted', async () => {
    const supported = model('anthropic', 'anthropic-messages', 'claude-opus-5-5', true);
    const failing = { classify: vi.fn().mockRejectedValue(new Error('classifier unavailable')) };
    expect(await selectDynamicThinkingLevel(failing, supported, 'Analyze', evidence, 'medium')).toBeUndefined();
    const uncertain = { classify: vi.fn().mockResolvedValue({
      answers: { effort: { type: 'choice', choice: 'max', confidence: 0.2 } },
    }) };
    expect(await selectDynamicThinkingLevel(uncertain, supported, 'Analyze', evidence, 'medium')).toBeUndefined();

    const controller = new AbortController();
    const pending = { classify: vi.fn().mockImplementation(async () => {
      controller.abort();
      return { answers: { effort: { type: 'choice', choice: 'high' } } };
    }) };
    expect(await selectDynamicThinkingLevel(pending, supported, 'Analyze', evidence, 'medium', controller.signal))
      .toBeUndefined();
  });
});

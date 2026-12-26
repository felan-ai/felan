import { MODEL_TIERS, selectModelForTier, type ModelReference, type ModelRuntime } from '@felan-ai/agent-core';
import type { HostModel } from '@felan-ai/daemon/session-runtime';

const FAILED = 'The model could not answer.';
const MAX_OUTPUT_TOKENS = 4096;

export function createHostModel(options: {
  readonly models: Pick<ModelRuntime, 'getAvailable' | 'completeSimple'>;
  /** The low-tier pick stays with this model's provider when that provider has one. */
  defaultModel?(): Promise<ModelReference | undefined>;
  readonly timeoutMs?: number;
}): HostModel {
  return {
    async invoke(params, signal) {
      const deadline = AbortSignal.timeout(options.timeoutMs ?? 60_000);
      const requestSignal = signal ? AbortSignal.any([signal, deadline]) : deadline;
      let available;
      let preferred: ModelReference | undefined;
      try {
        requestSignal.throwIfAborted();
        [available, preferred] = await Promise.all([options.models.getAvailable(undefined, { signal: requestSignal }), options.defaultModel?.()]);
        requestSignal.throwIfAborted();
      } catch { throw new Error(requestSignal.aborted ? FAILED : 'Could not check the available models.'); }
      const candidates = available.filter(model => model.input.includes('text'));
      const requested = params.model;
      const model = requested
        ? candidates.find(model => model.provider === requested.provider && model.id === requested.id)
        // Tiers are listed strongest first, and the cheapest tier that has a model wins.
        : [...MODEL_TIERS].reverse().map(tier => selectModelForTier(tier, candidates, preferred ? { preferredModel: preferred } : {})?.model).find(Boolean);
      if (!model) throw new Error(requested ? 'The chosen model is not available.' : 'No model is available. Connect a model provider first.');

      let answer;
      try {
        answer = await options.models.completeSimple(model, {
          ...(params.instructions ? { systemPrompt: params.instructions } : {}),
          messages: [{ role: 'user', content: params.input, timestamp: Date.now() }],
        }, { signal: requestSignal, maxTokens: MAX_OUTPUT_TOKENS, reasoning: 'minimal', cacheRetention: 'none', maxRetries: 0 });
        requestSignal.throwIfAborted();
      } catch { throw new Error(FAILED); }
      if (answer.stopReason === 'error' || answer.stopReason === 'aborted') throw new Error(FAILED);
      const text = answer.content.flatMap(part => part.type === 'text' ? [part.text] : []).join('').trim();
      if (!text) throw new Error(FAILED);
      return { text, model: { provider: model.provider, id: model.id } };
    },
  };
}

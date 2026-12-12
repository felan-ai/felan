import assert from 'node:assert/strict';
import { ai, core, inReferenceEnvironment } from '../scripts/reference.mjs';

await inReferenceEnvironment(async () => {
  const { builtinProviders, getBuiltinModels } = await import(new URL('providers/all.js', ai));
  const { calculateCost, clampThinkingLevel, getSupportedThinkingLevels } = await import(new URL('models.js', ai));
  const { defaultModelPerProvider } = await import(new URL('model-resolver.js', core));
  const { streamSimple } = await import(new URL('api/openai-completions.js', ai));
  const providers = builtinProviders();
  const find = (provider, id, type = 'chat') => providers.find(p => p.id === provider)
    ?.getAllModels().find(m => m.id === id && m.type === type);
  const metadata = [
    ['radius', 'deepseek-v4.1-flash'], ['radius', 'flux-3-1-image', 'image'],
    ['openrouter', 'cloudflare/clef-2', 'classifier'], ['openrouter', 'cloudflare/clef', 'classifier'],
    ['openrouter', 'openai/gpt-5-image', 'image'], ['openrouter', 'liquid/d1.2-ultra', 'classifier'],
    ['mistral', 'zai-glm-5-4'], ['kimi-coding', 'kimi-for-coding'],
    ...['claude-fable-5', 'gemini-3.8-flash', 'gemini-4-argon', 'kimi-k3', 'grok-4.6'].map(id => ['github-copilot', id]),
    ...['global.xai.grok-4.7', 'us.xai.grok-4.7'].map(id => ['amazon-bedrock', id]),
  ].map(([provider, id, type = 'chat']) => ({ provider, id, type, model: find(provider, id, type) ?? null }));

  const openrouter = providers.find(p => p.id === 'openrouter').getAllModels();
  const imageCounts = Object.fromEntries(['openrouter-chat-images', 'openrouter-images'].map(api =>
    [api, openrouter.filter(m => m.type === 'image' && m.api === api).length]));

  const ultraProvider = 'google-ai-ultra';
  const ultra = {
    provider: ultraProvider,
    registered: providers.some(p => p.id === ultraProvider),
    defaultId: defaultModelPerProvider[ultraProvider],
    staticIds: getBuiltinModels(ultraProvider).map(m => m.id),
  };

  const astra = providers.flatMap(p => p.getModels().filter(m => m.id.includes('gpt-6.3-astra')).map(m => ({
    provider: p.id, id: m.id, map: m.thinkingLevelMap,
    levels: getSupportedThinkingLevels(m), off: clampThinkingLevel(m, 'off'), minimal: clampThinkingLevel(m, 'minimal'),
  })));
  const priced = find('openai', 'gpt-6.3-astra');
  const threshold = priced.cost.tiers[0].inputTokensAbove;
  const pricing = [-1, 0, 1].map(delta => {
    const usage = { input: threshold - 21 + delta, output: 13, cacheRead: 20, cacheWrite: 1, totalTokens: threshold + delta + 13,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } };
    return { delta, usage, cost: calculateCost(priced, { ...usage, cost: {} }) };
  });

  const qwenModel = find('qwen-token-plan', 'qwen3.6-flash');
  const context = { messages: [{ role: 'user', content: 'fixture', timestamp: 0 }] };
  const options = { reasoning: 'low', thinkingBudgets: { low: 1234 }, maxTokens: 4096 };
  const qwen = { provider: qwenModel.provider, id: qwenModel.id, context, options, cases: [] };
  for (const nullOff of [false, true]) {
    const model = nullOff ? { ...qwenModel, thinkingLevelMap: { ...qwenModel.thinkingLevelMap, off: null } } : qwenModel;
    let payload;
    const result = await streamSimple(model, context, {
      ...options, apiKey: 'fixture', onPayload(value) {
        payload = value;
        throw Error('Recorded payload without sending it');
      },
    }).result();
    assert.equal(result.errorMessage, 'Recorded payload without sending it');
    qwen.cases.push({ nullOff, levels: getSupportedThinkingLevels(model), off: clampThinkingLevel(model, 'off'),
      budgetField: model.compat.thinkingTokenBudgetField, budget: payload[model.compat.thinkingTokenBudgetField] });
  }
  process.stdout.write(JSON.stringify({ metadata, imageCounts, ultra, astra, pricing, qwen }));
});

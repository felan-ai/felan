import assert from 'node:assert/strict';

export const provider = 'openai-codex';
export const account = 'synthetic-k58-account';
export const token = `header.${Buffer.from(JSON.stringify({ 'https://api.openai.com/auth': { chatgpt_account_id: account } })).toString('base64url')}.signature`;
export const offer = { provider, model: 'gpt-live-1.1-codex', offer: 'v=0\r\ns=synthetic offer\r\n', instructions: 'Speak Bulgarian. Speak clearly.', voice: 'cove', initialItems: [{ role: 'user', text: 'Hello.' }, { role: 'assistant', text: 'Welcome.' }] };
export const route = { provider, instructions: 'Find the right session.', tools: [{ type: 'function', name: 'list_sessions', description: 'List sessions.', parameters: { type: 'object', additionalProperties: false } }], input: [{ type: 'message', role: 'user', text: 'Which sessions are active?' }] };
export const answer = { role: 'assistant', api: 'openai-codex-responses', provider, model: 'gpt-6.1-sol', stopReason: 'stop', timestamp: 0, content: [{ type: 'text', text: 'A project is active.' }, { type: 'toolCall', id: 'list_1', name: 'list_sessions', arguments: {} }], usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } } };
export function fixtureModels(origin) {
  assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/u);
  return {
    isUsingSubscription: () => true,
    getAuth: async () => ({ source: 'OAuth', auth: { apiKey: token, baseUrl: `${origin}/backend///`, headers: { 'x-provider': 'synthetic', 'x-unused': null, Authorization: 'stale' } } }),
    getAvailable: async () => [{ id: 'gpt-6.1-sol', provider, api: 'openai-codex-responses' }],
    completeSimple: async (model, context, options) => {
      const response = await fetch(`${origin}/router`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ model, context, options: { reasoning: options.reasoning, maxTokens: options.maxTokens } }), signal: options.signal });
      return response.json();
    },
  };
}

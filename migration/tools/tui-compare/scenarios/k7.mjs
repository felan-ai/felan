const wait = text => ({ wait: { text, timeoutMs: 5000 } });
const settled = { wait: { settle: true, timeoutMs: 4000 } };
const select = name => [{ prompt: '/model' }, wait('ctrl+s select for this session'), { text: name }];
const reply = (model, text) => ({ model, parts: [{ text }] });

export default [{
  id: 'k7-providers',
  model: {
    api: 'openai-responses',
    settings: { transport: 'sse' },
    extraProviders: {
      'openai-codex': { api: 'openai-codex-responses', models: [{ id: 'codex-fixture', name: 'Codex fixture' }] },
      'messages-fixture': { api: 'anthropic-messages', models: [{ id: 'anthropic-fixture', name: 'Anthropic fixture' }] },
    },
  },
  provider: [
    reply('script', 'The Responses adapter answered.'),
    reply('codex-fixture', 'The Codex adapter answered.'),
    reply('anthropic-fixture', 'The Anthropic adapter answered.'),
  ],
  steps: [
    ...select('gpt-5.6-luna'), wait('Model Name: GPT-5.6 Luna'), settled, { checkpoint: 'built-in-model' }, { keys: 'C-c' }, settled,
    { prompt: 'Reply from Responses.' }, wait('The Responses adapter answered.'), settled, { checkpoint: 'responses' },
    ...select('codex-fixture'), wait('Model Name: Codex fixture'), { keys: 'C-s' }, settled,
    { prompt: 'Reply from Codex.' }, wait('The Codex adapter answered.'), settled, { checkpoint: 'codex' },
    ...select('anthropic-fixture'), wait('Model Name: Anthropic fixture'), { keys: 'C-s' }, settled,
    { prompt: 'Reply from Anthropic.' }, wait('The Anthropic adapter answered.'), settled, { checkpoint: 'anthropic' },
  ],
}];

import { keys, screen } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const until = text => ({ wait: { text, timeoutMs: 6500 } });
const settled = { wait: { settle: true, timeoutMs: 4500 } };

// Keys the screen itself dispatches: the thinking cycle, the model picker and the model cycle.
export default [{
  id: 'shortcuts',
  model: { extraModels: [{ id: 'reasoning-fixture', name: 'Reasoning fixture', reasoning: true }], settings: { defaultModel: 'reasoning-fixture', defaultThinkingLevel: 'low' } },
  steps: [
    keys('BTab'), until('Thinking level: medium'), settled, screen('thinking-cycled'),
    keys('C-l'), until('ctrl+s select for this session'), settled, screen('model-selector'), keys('Escape'), settled,
    keys('C-p'), until('Model: script'), settled, screen('model-cycled'),
  ],
}];

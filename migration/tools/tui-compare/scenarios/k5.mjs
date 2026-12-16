import { keys, screen, settle } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const until = text => ({ wait: { text, timeoutMs: 20000 } });
const idle = () => ({ wait: { idle: true, timeoutMs: 20000 } });
const stable = () => settle(3500);
const first = 'The bicycle followed the blue road.';
const second = 'The route ends at the red bridge under the blue signs.';
const summary = 'The route follows the blue road to the red bridge.';
const prompts = [
  { prompt: 'The first turn records the violet bicycle and the blue road. Keep the route and the travel notes.' },
  until(first), idle(),
  { prompt: 'For the second turn, explain where the route ends and which blue signs mark the last segment.' },
];
const reply = (text, after) => ({ parts: [{ text, ...(after && { after }) }] });
const compact = [
  until('Compacting context'),
  { release: 'summary' }, until('Context compacted'), stable(), screen('notice'),
  keys('C-o'), until(summary), stable(), screen('summary'),
];

export default [
  {
    id: 'compact-manual',
    steps: [...prompts, until(second), idle(), { prompt: '/compact Keep names of places.' }, ...compact],
    provider: [reply(first), reply(second), reply(summary, 'summary')],
    model: { settings: { compaction: { keepRecentTokens: 20 } } },
  },
  {
    id: 'compact-threshold',
    steps: [...prompts, ...compact],
    provider: [reply(first), { ...reply(second), usage: { prompt_tokens: 6000, completion_tokens: 20, total_tokens: 6020 } }, reply(summary, 'summary')],
    model: { contextWindow: 8192, settings: { compaction: { keepRecentTokens: 20, reserveTokens: 3000 } } },
  },
  {
    id: 'compact-branch',
    steps: [
      ...prompts, until(second), idle(),
      { prompt: '/tree' }, until('Session Tree'),
      { text: 'For the second turn' }, until('Type to search: For the second turn'), keys('Enter'),
      until('No summary'), keys('Down', 'Enter'), idle(),
      until('For the second turn, explain where the route ends'), screen('editor-prefill'), keys('C-u'),
      { prompt: '/tree' }, until('Session Tree'),
      { text: 'abandoned branch ended' }, until('The user explored a different conversation branch'), stable(), screen('summary-entry'),
    ],
    provider: [reply(first), reply(second), reply('The abandoned branch ended at the red bridge.')],
  },
];

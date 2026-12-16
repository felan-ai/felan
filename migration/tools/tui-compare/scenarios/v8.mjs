import { keys, screen, settle } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const until = text => ({ wait: { text, timeoutMs: 6500 } });
const idle = () => ({ wait: { idle: true, timeoutMs: 8500 } });
const reply = (text, after) => ({ parts: [{ text, after }] });
const held = gate => ({ parts: [{ text: 'The fixture is still speaking.' }, { text: ' The fixture finished.', after: gate }] });
const openQueue = [
  { prompt: 'Start a gated reply.' }, until('The fixture is still speaking.'),
  { prompt: '/steer First queued line.' }, until('Steering: First queued line.'),
  { prompt: '/follow-up Second queued line.' }, until('Follow-up: Second queued line.'),
  { text: 'Current draft.' }, until('Current draft.'),
];

export default [
  {
    id: 'v8-dequeue',
    steps: [
      keys('M-Up'), until('No queued messages to restore'), settle(), screen('empty-queue'),
      ...openQueue, keys('M-Up'), until('Restored 2 queued messages to editor'),
      { release: 'finish' }, until('The fixture finished.'), idle(), screen('restored-draft'),
    ],
    provider: [held('finish')],
  },
  {
    id: 'v8-interrupt-queue',
    steps: [
      ...openQueue, keys('Escape'), until('Restored 2 queued messages to editor'),
      until('Interrupted'), idle(), screen('cancelled-with-draft'),
    ],
    provider: [held('never')],
  },
  {
    id: 'v8-follow-up',
    steps: [
      { prompt: '/close' }, until('No session attached. Use /new or /sessions.'),
      { text: 'Retain this follow-up.' }, keys('C-q'), until('Session is not ready.'),
      settle(), screen('rejected-draft'),
      keys('C-c'), settle(), keys('Up'), settle(), screen('follow-up-history'),
    ],
  },
  {
    id: 'v8-queued-submit',
    steps: [
      { prompt: 'Where did the bicycle go?' }, until('The bicycle followed the blue road.'), idle(),
      { prompt: 'Where did the route end?' }, until('The route ended at the red bridge.'), idle(),
      { prompt: '/tree' }, until('Session Tree'),
      { text: 'bicycle followed' }, until('Type to search: bicycle followed'), keys('Enter'),
      until('No summary'), keys('Down', 'Enter'),
      { text: 'Send this after the branch change.' }, until('Send this after the branch change.'),
      keys('Enter'), settle(), { release: 'branch' },
      until('The queued submission arrived.'), idle(), screen('submitted-after-branch-change'),
    ],
    provider: [
      reply('The bicycle followed the blue road.'), reply('The route ended at the red bridge.'),
      reply('The abandoned branch ended at the red bridge.', 'branch'), reply('The queued submission arrived.'),
    ],
  },
  {
    id: 'v8-thinking-toggle',
    steps: [
      keys('C-t'), settle(), screen('thinking-without-tool-notice'),
      keys('C-o'), until('Tool output: expanded'), settle(), screen('tool-notice'),
    ],
  },
];

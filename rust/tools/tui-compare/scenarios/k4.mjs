import { keys, screen, settle } from '../../../../scripts/tui-parity/scenarios/helpers.mjs';

const until = text => ({ wait: { text, timeoutMs: 20000 } });
const stable = () => settle(3500);
const idle = () => ({ wait: { idle: true, timeoutMs: 20000 } });
const reply = text => ({ parts: [{ text }] });
const turn = (prompt, answer) => [{ prompt }, until(answer), idle()];

export default [
  {
    id: 'k4-powerline',
    provider: [reply('The powerline reply is complete.')],
    steps: [...turn('Show the powerline after a reply.', 'The powerline reply is complete.'), stable(), screen('reply-and-footer')],
  },
  {
    id: 'k4-context',
    provider: [reply('The context note is ready.')],
    steps: [...turn('Leave a context note.', 'The context note is ready.'), { prompt: '/context' }, until('Context usage'), stable(), screen('context')],
  },
  {
    id: 'k4-prewalk',
    steps: [{ prompt: '/prewalk' }, until('Prewalk armed.'), stable(), screen('armed'),
      { prompt: '/prewalk status' }, until('Prewalk: armed'), stable(), screen('status'),
      { prompt: '/prewalk exit' }, until('Prewalk is off.'), stable(), screen('exit')],
  },
  {
    id: 'k4-markitdown',
    steps: [{ prompt: '/markitdown' }, until('MarkItDown document reader'), stable(), screen('status')],
  },
  {
    id: 'k4-prompt-history',
    provider: [reply('First history reply.'), reply('Second history reply.')],
    steps: [...turn('First history prompt.', 'First history reply.'), ...turn('Second history prompt.', 'Second history reply.'),
      keys('C-r'), until('Prompt history'), until('2 results'), stable(), screen('history')],
  },
  {
    id: 'k4-session-title',
    provider: [reply('The title request has a reply.')],
    steps: [...turn('Create an automatic session title.', 'The title request has a reply.'),
      { prompt: '/sessions' }, until('Scripted session title'), stable(), screen('automatic-title')],
  },
  {
    id: 'k4-output-style',
    provider: [reply('The explanatory style reply.')],
    steps: [{ prompt: '/settings' }, until('General settings'), { text: 'Output style' }, until('Output style'), keys('Enter'),
      until('Response detail and explanation style'), until('concise'), screen('style-before'), keys('Enter'), until('explanatory'),
      stable(), screen('style-explanatory'), { resume: 'fresh' }, ...turn('Reply with the selected output style.', 'The explanatory style reply.'), screen('reply')],
  },
  {
    id: 'k4-slash-list',
    steps: [{ text: '/' }, stable(), screen('commands')],
  },
];

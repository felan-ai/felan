import { keys, screen, settle } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const until = text => ({ wait: { text, timeoutMs: 20000 } });
const stable = () => settle(3500);
const reply = text => ({ parts: [{ text }] });
const tool = (name, args) => ({ parts: [{ tool: name, id: `call_${name}`, args }], finish: 'tool_calls' });
const restart = [{ prompt: '/daemon restart force' }, until('will be interrupted'), keys('Down','Enter'), until('Daemon restarted'), { resume: true }];
export default [
  {
    id: 'process-control',
    provider: [tool('bash', { command: 'printf ready; exec cat', background: true, tty: true }), reply('The terminal is ready.'), reply('The terminal stopped.')],
    steps: [{ prompt: 'Start a terminal.' }, until('The terminal is ready.'), { prompt: '/processes' }, until('1 running'), stable(), screen('running'),
      keys('Enter'), until('Output page'), keys('a'), stable(), keys('Enter'), until('Send exact stdin'), keys('Down','Down','Down','Down','Enter'),
      until('Exact text or control bytes'), { text: 'violet' }, keys('C-j','Enter'), until('Recent processes'), keys('Enter'), until('violet'), stable(), screen('written'), keys('s'), until('Recent processes'), keys('q'), until('The terminal stopped.'), stable(), screen('stopped')],
  },
  {
    id: 'restart-slow',
    provider: [{ parts: [{ text: 'Waiting for restart.' }, { text: 'Unexpected finish.', after: 'never' }] }, reply('The replacement replied.')],
    steps: [{ prompt: 'Start a slow reply.' }, until('Waiting for restart.'), ...restart, until('Start a slow reply.'), stable(), { prompt: 'Reply after restart.' }, until('The replacement replied.'), stable(), screen('resumed')],
  },
  {
    id: 'restart-question',
    // The reply waits so both daemons finish the footer's background refresh before the question opens (see `ask-user`).
    provider: [{ ...tool('ask_user', { question: 'Which color?', options: [{ title: 'Violet' }, { title: 'Blue' }], allowFreeform: false }), startDelay: 500 }, reply('Answer received.')],
    steps: [{ prompt: 'Ask which color.' }, until('Violet'), stable(), screen('question'), { resume: 'fresh' }, ...restart, until('Violet'), keys('Enter'), until('Answer received.'), stable(), screen('answered')],
  },
  {
    id: 'idle-eviction',
    titles: ['Leave an eviction note.'],
    provider: [reply('A note for after eviction.')],
    steps: [{ prompt: 'Leave an eviction note.' }, until('A note for after eviction.'), { prompt: '/new' }, until('New session started'), { waitForEviction: true },
      { prompt: '/sessions' }, until('Leave an eviction note'), keys('Enter'), until('A note for after eviction.'), stable(), screen('reattached')],
  },
];

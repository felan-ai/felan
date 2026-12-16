import { keys, screen, settle as stable } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const settle = () => stable(3500);
const idle = () => ({ wait: { idle: true, timeoutMs: 20000 } });
const until = text => ({ wait: { text, timeoutMs: 20000 } });
const command = text => [{ text }, keys('Enter'), settle()];
const reply = text => ({ parts: [{ text }] });
const call = (tool, args) => ({ parts: [{ id: `call_${tool}`, tool, args }], finish: 'tool_calls' });
const completed = (text, marker) => [{ prompt: text }, until(marker), idle()];
const scenario = (id, steps, provider = [], files = {}) => ({ id, steps, provider, files });

export default [
  scenario('startup', [screen('first-launch'), screen('startup'),
    { resize: [40, 24] }, settle(), screen('narrow'),
    { resize: [120, 40] }, settle(), screen('wide'),
    ...completed('Explain the project.', 'Startup fixture response.'), screen('after-first-prompt')],
  [reply('Startup fixture response.')]),
  scenario('slash-list', [{ text: '/' }, settle(), screen('commands')]),
  scenario('greeting', [...completed('Say hello.', 'Hello from the fixture.'), screen('greeting')], [reply('Hello from the fixture.')]),
  scenario('tool', [...completed('Read note.txt.', 'Read the note.'), screen('collapsed'), keys('C-o'), settle(), screen('expanded')],
    [call('read', { path: 'note.txt' }), reply('Read the note.')], { 'note.txt': 'A violet bicycle.\n'.repeat(16) }),
  scenario('ask-user', [{ prompt: 'Ask which color.' }, until('Violet'), settle(), screen('question'), keys('Enter'), until('Answer received.'), idle(), screen('answered')],
    // The question stays on screen with the footer as the last background refresh left it. A reply that
    // starts within a few milliseconds lands before or after that refresh depending on the daemon.
    [{ ...call('ask_user', { question: 'Which color?', options: [{ title: 'Violet' }, { title: 'Blue' }], allowFreeform: false }), startDelay: 500 }, reply('Answer received.')]),
  scenario('cancel', [{ prompt: 'Start a slow reply.' }, until('Waiting here.'), keys('Escape'), idle(), screen('cancelled')],
    [{ parts: [{ text: 'Waiting here.' }, { text: 'Unexpected completion.', after: 'never' }] }]),
  scenario('shell', [...command('!echo hi'), screen('context'), ...command('!!echo hi'), screen('no-context')]),
  scenario('resize', [{ resize: [80, 24] }, settle(), screen('narrow'), { resize: [120, 40] }, settle(), screen('wide')]),
  scenario('editor', [...Array.from({ length: 12 }, (_, i) => [...(i ? [keys('C-j')] : []), { text: `line ${i + 1}: an unsent editor test` }]).flat(), settle(), screen('multiline')]),
  scenario('resume', [...completed('Leave a note.', 'A note for client two.'), screen('original'), { resume: true }, until('A note for client two.'), settle(), screen('second-client')], [reply('A note for client two.')]),
  scenario('tasks', [...completed('Create a task.', 'The task is ready.'), ...command('/tasks'), screen('tasks')],
    [call('TaskCreate', { title: 'Write a note' }), reply('The task is ready.')]),
  scenario('background', [...completed('Run the background command.', 'The process finished.'), ...command('/processes'), screen('processes')],
    [call('bash', { command: 'sleep 1; echo violet', background: true, tty: true }), reply('The command was submitted.'), reply('The process finished.')]),
  scenario('settings', [...command('/settings'), screen('settings')]),
  scenario('model', [...command('/model'), screen('selector')]),
  scenario('help', [...command('/help'), screen('help')]),
  scenario('daemon-status', [...command('/daemon status'), screen('status')]),
];

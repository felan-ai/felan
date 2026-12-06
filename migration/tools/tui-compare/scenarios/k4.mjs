import { keys, screen, settle } from '../../../../scripts/tui-parity/scenarios/helpers.mjs';
import { webOrigin } from '../../session-compare/web-fixture.mjs';
import prewalkReview from './prewalk-review.mjs';
import browserConsent from './v10.mjs';

const until = text => ({ wait: { text, timeoutMs: 20000 } });
const stable = () => settle(3500);
const idle = () => ({ wait: { idle: true, timeoutMs: 20000 } });
const reply = text => ({ parts: [{ text }] });
const turn = (prompt, answer) => [{ prompt }, until(answer), idle()];

export default [
  ...prewalkReview,
  {
    id: 'k8-memory',
    tools: {},
    memoryFixture: true,
    legacy: { transcript: 'insights-blue' },
    provider: [{ memorySummary: 'The fixture project calls its release checklist the blue notebook.',
      startDelay: 100, parts: [{ text: 'The project calls it' }, { text: ' the blue notebook.', delay: 100 }] }],
    steps: [{ prompt: '/resume' }, until('What color was the second bicycle?'), keys('Enter'), until('It was blue.'), stable(),
      { prompt: '/memory' }, until('Memory history'), stable(), screen('memory-history'), keys('Escape'), stable(),
      { resume: 'fresh' }, ...turn('What does the project call its release checklist?', 'The project calls it the blue notebook.'),
      until('Memory: 1 pending'), stable(), screen('new-session')],
  },
  {
    id: 'k8-insights',
    tools: {},
    provider: [],
    // The only session is dated 2022, so the totals, the day range and the hour chart do not depend on
    // when the two sides run. A turn made here would start in a different hour on each side now and then.
    // Insights reads the sessions a client has attached to, so the seeded one is resumed first. Its
    // transcript already has a thinking-level entry, so resuming appends nothing dated today.
    legacy: { transcript: 'insights-blue' },
    steps: [{ prompt: '/resume' }, until('What color was the second bicycle?'), keys('Enter'), until('It was blue.'), stable(),
      { prompt: '/insights' }, until('Felan Code Insights'), until('Last 30 days'), until('Loaded 1'),
      keys('r'), until('Last 90 days'), keys('r'), until('All time'), until('Sessions 1   Messages 2'), stable(), screen('all-time')],
  },
  {
    id: 'k8-mcp',
    tools: { rtk: '0.40.0' },
    mcpFixture: 'tools',
    provider: [
      { parts: [{ tool: 'mcp', id: 'call_docs', args: { action: 'call', server: 'docs', tool: 'find_docs', args: { query: 'bicycle' } } }], finish: 'tool_calls' },
      reply('The fixture mentions a violet bicycle.'),
    ],
    steps: [{ prompt: '/mcp' }, until('MCP servers'), stable(), screen('servers'), keys('Escape'), stable(),
      ...turn('Look up bicycle in the docs.', 'The fixture mentions a violet bicycle.'), until('Called MCP tool · docs · find_docs')],
  },
  {
    id: 'k8-rtk-ansi',
    tools: {
      rtk: '0.40.0',
      setsid: { script: `exec /usr/bin/perl -MPOSIX=setsid -e 'defined(setsid()) or die "setsid: $!"; exec @ARGV or die "exec: $!"' -- "$@"` },
    },
    provider: [
      { parts: [{ tool: 'bash', id: 'call_rtk', args: { command: "printf '\\033[31mCrimson batch\\033[0m, \\033[32mjade batch\\033[0m'" } }], finish: 'tool_calls' },
      reply('Both batches printed.'),
    ],
    steps: [...turn('Print both color batches.', 'Both batches printed.'), keys('C-o'),
      until('Crimson batch, jade batch'), stable(), screen('completed')],
  },
  {
    id: 'k8-web-fetch',
    tools: { rtk: '0.40.0' },
    webFixture: 'html',
    model: { settings: { extensionConfig: { webAccess: { ssrf: { allowRanges: ['127.0.0.1/32'] } } } } },
    provider: [
      { parts: [{ tool: 'fetch_content', id: 'call_web', args: { urls: [`${webOrigin}/page`], findText: ['violet bicycle'], ignoreLlmsTxt: true } }], finish: 'tool_calls' },
      reply('The page mentions a bicycle.'),
    ],
    steps: [...turn('Fetch the fixture page.', 'The page mentions a bicycle.'), stable(), screen('completed')],
  },
  {
    id: 'k8-codebase-memory',
    tools: { rtk: '0.40.0' },
    steps: [{ prompt: '/codebase-memory' }, until('Use /codebase-memory install to install it.'), stable(), screen('unavailable')],
  },
  {
    id: 'k8-browser-run',
    tools: { rtk: '0.40.0', 'agent-browser': { fixture: 'agent-browser.sh' } },
    provider: [
      { parts: [{ tool: 'browser', id: 'call_browser', args: { operation: 'run', args: ['snapshot', '-i'] } }], finish: 'tool_calls' },
      reply('The snapshot contains a violet bicycle.\n\n- Source: fixture\n- Command: snapshot\n- Mode: interactive elements\n- Result: success\n- Item: bicycle\n- Color: violet'),
    ],
    steps: [...turn('Inspect the browser fixture snapshot.', 'The snapshot contains a violet bicycle.'),
      { resize: [120, 30] }, keys('M-t'), until('Tool Activity'),
      until('agent-browser output:'), stable(), screen('result')],
  },
  {
    id: 'k4-powerline',
    provider: [reply('The powerline reply is complete.')],
    steps: [...turn('Show the powerline after a reply.', 'The powerline reply is complete.'), stable(), screen('reply-and-footer')],
  },
  {
    id: 'k4-powerline-child',
    model: { extraModels: [{ id: 'powerline-child', name: 'Powerline worker' }] },
    provider: [
      { parts: [{ tool: 'Agent', id: 'call_powerline_child', args: {
        subagent_type: 'general', model: 'm1/powerline-child', prompt: 'Check the notebook.', description: 'Check the notebook',
      } }], finish: 'tool_calls' },
      reply('The child is checking the notebook.'),
      { model: 'powerline-child', parts: [{ text: 'The notebook is blue.', after: 'powerline-child' }] },
      reply('The parent got the notebook result.'),
    ],
    steps: [{ prompt: 'Ask a subagent to check the notebook.' }, until('The child is checking the notebook.'),
      until('● general'), { release: 'powerline-child' }, until('The parent got the notebook result.'), idle(),
      keys('M-a'), until('Viewing general'), until('The notebook is blue.'), stable(), screen('child-footer')],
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
  ...browserConsent,
];

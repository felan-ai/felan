import { keys, screen } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';
import { webOrigin } from '../../session-compare/web-fixture.mjs';

const until = text => ({ wait: { text, timeoutMs: 6500 } });
const settled = { wait: { settle: true, timeoutMs: 4500 } };
const idle = { wait: { idle: true, timeoutMs: 12000 } };
const open = (prompt, text) => [{ prompt }, until(text), settled];
const capture = checkpoint => [settled, screen(checkpoint)];
const scroll = (key, count) => keys(...Array(count).fill(key));
const reply = text => ({ parts: [{ text }] });
const setting = (filter, description) => [{ text: filter }, until(filter), keys('Enter'), until(description), settled];
const settings = () => open('/settings', 'General settings');
const general = () => [...settings(), keys('Enter'), until('Hardware cursor'), settled];
const back = [keys('Escape'), settled];
const call = (tool, args) => ({ parts: [{ tool, id: `call_${tool}`, args }], finish: 'tool_calls' });

const resumeLabels = [
  'First note', 'Another draft', 'Build notes', 'Release details', 'Editor notes', 'Prepare a checklist',
  'Update the guide', 'Review the tests', 'Check the logs', 'Archive the report', 'Migration notes',
  'Dependency notes', 'Draft the changelog', 'Oldest note',
];
const resumeRows = resumeLabels.map((prompt, index) => ({
  id: `01900000-0000-7000-8000-0123456789${String(index).padStart(2, '0')}`,
  title: index === 3 ? 'Release plan' : undefined,
  prompt,
  timestamp: new Date(Date.UTC(2024, -index, 2, 3, 4, 5)).toISOString(),
}));

export default [
  {
    id: 'm3-autocomplete-filter',
    steps: [{ text: '/mo' }, until('Select model (opens selector UI)'), ...capture('filtered'), keys('Escape'), ...capture('escaped')],
  },
  {
    id: 'm3-editor-clear',
    steps: [
      ...open('/help', 'PgUp/PgDn page'), screen('submitted'),
      keys('PageDown'), ...capture('help-page-2'), keys('PageDown'), ...capture('help-page-3'),
      keys('PageDown'), ...capture('help-page-4'), keys('PageUp'), ...capture('help-page-up'),
      scroll('Down', 20), ...capture('help-arrow-scroll'), scroll('Down', 200), ...capture('help-bottom'),
      keys('Escape'), settled, keys('Up'), until('/help'), ...capture('history-inserted'),
    ],
  },
  {
    id: 'm3-shell-output',
    steps: [
      { prompt: "!printf 'first batch\\n'; /bin/sleep 1; printf 'last batch\\n'" },
      until('\n last batch'), ...capture('delayed-output'),
      { prompt: "!!printf 'stderr-only\\n' >&2; exit 7" }, until('(exit 7)'), ...capture('stderr-nonzero'),
    ],
  },
  {
    id: 'm3-exit-keys',
    provider: [{ startDelay: 500, parts: [{ text: 'Waiting for the interruption.' }, { text: 'Unexpected completion.', after: 'never' }] }],
    steps: [
      { prompt: 'Start a gated reply.' }, until('Waiting for the interruption.'), screen('streaming'), keys('Escape'),
      until('Interrupted'), idle, screen('cancelled'), { text: 'Clear this unsent draft.' }, until('Clear this unsent draft.'),
      keys('C-c'), ...capture('ctrl-c'), keys('C-d'), until('Pane is dead'), screen('ctrl-d'),
    ],
  },
  {
    id: 'm3-unknown-command',
    steps: [...open('/parity-no-such-command', 'Unknown or unavailable command: /parity-no-such-command'), screen('unknown-command')],
  },
  {
    id: 'm3-model-choice',
    model: { extraModels: [{ id: 'violet-model', name: 'Violet fixture' }, { id: 'blue-model', name: 'Blue fixture' }] },
    steps: [
      ...open('/model', 'ctrl+s select for this session'), screen('selector'),
      { text: 'violet-model' }, until('Model Name: Violet fixture'), keys('Enter'), until('Default model: m1/violet-model'), ...capture('enter-default'),
      ...open('/model', 'ctrl+s select for this session'), { text: 'blue-model' }, until('Model Name: Blue fixture'),
      keys('C-s'), until('Model: blue-model'), ...capture('ctrl-s-session'),
      { resume: 'fresh' }, until('violet-model'), ...capture('fresh-default'),
    ],
  },
  {
    id: 'm3-thinking',
    model: { extraModels: [{ id: 'reasoning-fixture', name: 'Reasoning fixture', reasoning: true }], settings: { defaultModel: 'reasoning-fixture', defaultThinkingLevel: 'low' } },
    steps: [
      ...open('/thinking', 'ctrl+s set as default'), screen('options'),
      { text: 'medium' }, until('Moderate reasoning'), keys('Enter'), until('Thinking level: medium'), ...capture('session-selected'),
      ...open('/thinking', 'ctrl+s set as default'), screen('reopened'),
      { text: 'high' }, until('Deep reasoning'), keys('C-s'), until('Default thinking level: high'), ...capture('default-selected'),
    ],
  },
  {
    id: 'm3-login-nav',
    declaredDifferences: [{
      name: 'ultra-setup-provider',
      reason: 'I-041, ADR-049: the Rust daemon does not offer Google AI Ultra. Only its unconfigured row and the resulting viewport and provider count differ.',
      checkpoints: ['providers', 'provider-selection'],
    }],
    steps: [
      ...open('/login', 'Select authentication method'), screen('methods'), keys('Enter'),
      until('Select provider to configure'), ...capture('providers'), keys('Down'), ...capture('provider-selection'),
      { text: 'radius' }, until('→ Radius'), ...capture('radius-provider'), keys('C-a', 'C-k'),
      { text: 'codex' }, until('→ OpenAI Codex'), ...capture('filtered'), keys('Escape'),
      until('Select authentication method'), ...capture('back'), keys('Escape'), ...capture('cancelled'),
    ],
  },
  {
    id: 'm3-logout-nav',
    fixtureCredential: true,
    steps: [...open('/logout', 'Select provider to logout'), screen('accounts'), keys('Escape'), ...capture('cancelled')],
  },
  {
    id: 'm3-task-detail',
    legacy: { id: '01900000-0000-7000-8000-012345678900', title: 'Notebook tasks', prompt: 'Plan the notebook work.' },
    taskFixture: true,
    steps: [
      ...open('/resume', 'Notebook tasks'), keys('Enter'), until('Plan the notebook work.'), idle,
      ...open('/tasks', 'Write a violet note'), screen('list'), keys('Enter'), until('Use the notebook on the shelf.'), ...capture('detail'),
      keys('BSpace'), until('T-AABB01'), ...capture('back-to-list'), keys('g'), ...capture('graph'), keys('g'), ...capture('back-from-graph'),
    ],
  },
  {
    id: 'm3-tool-inspector',
    files: { 'inspector.txt': 'A violet notebook sits on the shelf.\n' },
    provider: [call('read', { path: 'inspector.txt' }), reply('The notebook location is confirmed.')],
    steps: [
      { prompt: 'Read the inspector fixture.' }, until('The notebook location is confirmed.'), idle,
      keys('M-t'), until('Tool Activity'), until('A violet notebook sits on the shelf.'), ...capture('alt-t'),
      keys('Escape'), settled, ...open('/tools', 'Tool Activity'), until('A violet notebook sits on the shelf.'), ...capture('tools-command'),
    ],
  },
  {
    id: 'm3-savings',
    steps: [...open('/savings', 'Felan Code Savings'), screen('dashboard'), keys('Escape'), ...capture('closed')],
  },
  {
    id: 'm3-web-search',
    webFixture: 'search',
    model: { settings: { extensionConfig: { webAccess: { ssrf: { allowRanges: ['127.0.0.1/32'] }, provider: 'searxng', searxngBaseUrl: webOrigin } } } },
    provider: [call('web_search', { query: 'violet bicycle', provider: 'searxng' }), reply('The fixture search found a bicycle.')],
    steps: [
      { prompt: 'Search the loopback fixture for a violet bicycle.' }, until('The fixture search found a bicycle.'), idle,
      screen('completed'), keys('M-t'), until('Tool Activity'), until('A loopback search'), ...capture('result'),
    ],
  },
  {
    id: 'm3-rtk-show',
    tools: { rtk: '0.40.0' },
    model: { settings: { extensionConfig: { rtkOptimizer: { guardWhenRtkMissing: false } } } },
    // A first-start scan can exceed the five-second runtime probe and cache a missing result.
    // Warm the stub without that limit, then verify it before inspecting the cached status.
    steps: [{ prompt: '!!rtk --version' }, { wait: { text: '\n rtk 0.40.0', timeoutMs: 30000 } }, idle,
      ...open('/rtk verify', 'RTK is available (rtk 0.40.0).'),
      ...open('/rtk show', 'rtk=available (rtk 0.40.0)'), screen('status')],
  },
  {
    id: 'm3-sessions',
    legacy: { id: '01900000-0000-7000-8000-012345678999', title: 'Named archive', prompt: 'Read an archived note.' },
    provider: [reply('A note for the session picker.')],
    steps: [
      { prompt: 'Leave a session picker note.' }, until('A note for the session picker.'), idle,
      ...open('/sessions', 'Named archive'), screen('current-folder'), keys('Tab'), until('Resume Session (All)'), ...capture('all-scope'),
      keys('C-s'), until('Sort: Name'), ...capture('sort'), keys('C-n'), until('Name: Named'), ...capture('named'),
      keys('C-n'), until('Name: All'), keys('C-p'), until('path (on)'), ...capture('paths'),
      ...back, { prompt: '/new' }, ...capture('new'),
    ],
  },
  {
    id: 'm3-resume-scroll',
    legacy: resumeRows,
    steps: [
      ...open('/resume', '(1/14)'), screen('list'), scroll('Down', 6), until('(7/14)'), ...capture('down-6'),
      scroll('Down', 8), until('(14/14)'), ...capture('bottom'), scroll('Up', 5), until('(9/14)'), ...capture('up-5'),
      keys('Tab'), until('Resume Session (All)'), ...capture('all-scope'), keys('C-p'), until('path (on)'), ...capture('paths'),
      keys('C-p', 'Tab'), until('Resume Session (Current Folder)'), { resize: [120, 24] }, ...capture('short-terminal'),
      scroll('Down', 5), until('(14/14)'), ...capture('short-scrolled'), { resize: [120, 40] }, ...capture('restored'),
      keys('Escape'), ...capture('closed'),
    ],
  },
  {
    id: 'm3-history-scopes',
    provider: [reply('First scoped history reply.'), reply('Second scoped history reply.')],
    steps: [
      { prompt: 'Record the violet history note.' }, until('First scoped history reply.'), idle,
      { prompt: 'Record the blue history note.' }, until('Second scoped history reply.'), idle,
      keys('C-r'), until('Prompt history — session — 2 results — complete'), ...capture('session'),
      keys('C-r'), until('Prompt history — project — 2 results — complete'), ...capture('project'),
      keys('C-r'), until('Prompt history — all — 2 results — complete'), ...capture('all'),
      keys('C-r'), until('Prompt history — session — 2 results — complete'), ...capture('back-to-session'),
      keys('Down', 'Enter'), until('\n Record the violet history note. '), ...capture('inserted'),
    ],
  },
  {
    id: 'm3-settings',
    steps: [
      ...settings(), screen('sections'), keys('Enter'), until('Hardware cursor'), ...capture('general'),
      scroll('Down', 10), ...capture('general-page-2'), scroll('Down', 10), ...capture('general-page-3'),
      scroll('Down', 10), ...capture('general-page-4'), { text: 'cursor' }, until('Show the terminal cursor.'), ...capture('cursor-search'),
      keys('Enter'), until('Display preferences saved.'), ...capture('cursor-changed'), ...back, ...back,
      ...general(), { text: 'cursor' }, until('Show the terminal cursor.'), ...capture('cursor-persisted'), ...back, ...back,
      ...settings(), ...setting('Ask User display', 'Render questions inline or in a centered overlay'), screen('ask-user-display'), ...back, ...back,
      ...settings(), ...setting('Tasks display', 'Render session tasks inline or in a centered overlay'), screen('tasks-display'), ...back, ...back,
      ...settings(), ...setting('Prompt History display', 'Render prompt history inline or in a centered overlay'), screen('prompt-history-display'), ...back, ...back,
      ...settings(), ...setting('Powerline display', 'Powerline footer style'), screen('powerline-display'), ...back, ...back,
      ...settings(), ...setting('Prewalk', 'restorePlanner'), { text: 'restore' }, until('Restore the planner after implementation'), ...capture('prewalk-before'),
      keys('Enter'), until('Settings saved.'), ...capture('prewalk-changed'), ...back, ...back,
      ...settings(), ...setting('Prewalk', 'restorePlanner'), { text: 'restore' }, until('Restore the planner after implementation'), ...capture('prewalk-persisted'),
    ],
  },
  {
    id: 'm3-themes',
    steps: [
      ...general(), { text: 'theme' }, until('Choose a theme'), ...capture('theme-search'),
      keys('Enter'), until('Select a theme, or choose automatic'), ...capture('picker'),
      keys('Down'), ...capture('preview'), keys('Enter'), until('Choose a theme or a custom'), ...capture('applied'),
    ],
  },
  {
    id: 'm3-workspace-skill',
    files: {
      '.agents/skills/fixture-note/SKILL.md': '---\nname: fixture-note\ndescription: A workspace skill for a scratch note.\n---\nUse the note only when asked.\n',
    },
    provider: [reply('The scratch note is ready.')],
    steps: [
      { text: '/skill:fixture-note' }, until('A workspace skill for a scratch note'), ...capture('workspace-skill'),
      { text: ' about the violet pad' }, keys('Enter'), until('The scratch note is ready.'), idle, screen('skill-transcript'),
    ],
  },
  {
    id: 'm3-context-lifecycle',
    steps: [
      ...open('/context', 'Context usage'), screen('view'), keys('Escape'), idle, screen('closed-idle'),
      ...open('/context', 'Context usage'), screen('reopened'), keys('Escape'), idle, screen('reclosed-idle'),
    ],
  },
  {
    id: 'm3-fusion-models',
    model: { extraModels: [{ id: 'alternate-fixture', name: 'Alternate fixture' }],
      settings: { extensionConfig: { fusion: { participants: ['m1/script', 'm1/unavailable-fixture'], fusionModel: 'm1/alternate-fixture' } } } },
    steps: [
      ...open('/fusion-models', 'Unavailable saved model choices must be replaced before saving.'), screen('unavailable-lineup'),
      keys('Escape'), idle, screen('closed-idle'),
      ...open('/fusion-models', 'Unavailable saved model choices must be replaced before saving.'), screen('reopened'),
      keys('Escape'), idle, screen('reclosed-idle'),
    ],
  },
  {
    id: 'm3-progressive-context',
    steps: [...open('/progressive-context', 'No progressive context files loaded.'), screen('empty-list')],
  },
  {
    id: 'm3-memory-lifecycle',
    memoryFixture: true,
    legacy: { transcript: 'insights-blue' },
    steps: [
      ...open('/resume', 'What color was the second bicycle?'), keys('Enter'), until('It was blue.'), settled,
      ...open('/memory', 'Memory history'), screen('view'), keys('Escape'), idle, screen('closed-idle'),
      ...open('/memory', 'Memory history'), screen('reopened'), keys('Escape'), idle, screen('reclosed-idle'),
    ],
  },
  {
    id: 'm3-insights-filters',
    legacy: { transcript: 'insights-blue' },
    steps: [
      ...open('/resume', 'What color was the second bicycle?'), keys('Enter'), until('It was blue.'), settled,
      ...open('/insights', 'Last 30 days'), until('Loaded 1'), ...capture('last-30-days'),
      keys('r'), until('Last 90 days'), ...capture('last-90-days'),
    ],
  },
];

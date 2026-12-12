import { readFileSync } from 'node:fs';

const prior = process.argv[2] ? JSON.parse(readFileSync(process.argv[2], 'utf8')) : undefined;
const frames = name => readFileSync(new URL(`../../../migration/session-cases/${name}/server-frames.jsonl`, import.meta.url), 'utf8')
  .trim().split('\n').map(line => JSON.parse(line).frame.result).filter(row => row?.entries?.length);
const up = '\x1b[A', down = '\x1b[B', left = '\x1b[D', right = '\x1b[C';
const pageUp = '\x1b[5~', pageDown = '\x1b[6~', enter = '\r', esc = '\x1b';
const c = letter => String.fromCharCode(letter.charCodeAt(0) - 96);
const k = (...data) => data.map(value => ['key', value]);
const repeat = (count, value) => Array(count).fill(value);
const fold = '\x1b[1;3D', unfold = '\x1b[1;3C';
export const now = 1796370000000;

const colors = [
  { value: 'blue', label: '\x1b[31mBlue\x1b[0m', description: 'Short \x1b[32mdescription\x1b[0m.' },
  { value: 'leaf', label: 'Green leaf', description: 'This description wraps at narrow widths. 表🧩 Long enough to wrap on the wide display, too. '.repeat(2) },
  { value: 'shiny', label: 'Gold' },
];
const providers = [
  { value: 'anthropic', label: 'Anthropic', description: 'Claude subscription or API key' },
  { value: 'codex', label: 'Codex', description: 'ChatGPT subscription or device code' },
  { value: 'openai', label: 'OpenAI', description: 'API key' },
  { value: 'gateway', label: '\x1b[35mOpenRouter\x1b[39m', description: 'Multi-provider API key' },
];
const settings = [
  { id: 'plain', label: 'Plain \x1b[31mchoice\x1b[0m', description: 'Cycle through choices', currentValue: 'off', values: ['off', 'on'], change: 'defer' },
  { id: 'name', label: 'Name', description: 'Change the display name', currentValue: 'not set', edit: true, change: 'trim' },
  { id: 'group', label: 'Nested', description: 'Nested settings', currentValue: '…', children: [
    { id: 'child', label: 'Child', description: 'A setting inside a group', currentValue: 'on', values: ['on', 'off'], change: 'echo' },
  ] },
  { id: 'size', label: 'Size', description: 'Choose a preset or type a size', currentValue: 'small', edit: true,
    choices: [{ value: 'small', label: 'Small' }, { value: 'large', label: 'Large' }], change: 'reject' },
  { id: 'theme', label: 'Theme', description: 'Preview an appearance', currentValue: 'felan-dark',
    choices: ['system', 'felan-dark', 'felan-light'].map(value => ({ value, label: value })), change: 'echo', preview: true },
];
const addon = (id, label, purpose, flags = {}) => ({
  id, label, purpose, description: '', enabled: true, available: false, installable: true, needsSetup: false, ...flags,
});
const deps = [
  addon('managed', 'Mermaid', 'Show diagrams', { available: true, source: 'managed', version: '2.1' }),
  addon('failed', '\x1b[31mTools\x1b[0m', 'Enable\ttool output\nwith controls\x01 and 表🧩.', { failure: 'Missing\n\x1b[31mfile\x1b[0m' }),
  addon('path', 'PDF', 'Read PDFs', { available: true, source: 'path', version: '1.2' }),
  addon('running', 'Browser', 'Open sites', { installing: true }),
  addon('off', 'Extra', 'Change settings', { enabled: false }),
  addon('timed', 'Search', 'Index files', { timing: 'first-use' }),
  addon('no-install', 'Fixed', 'Read files', { installable: false, available: true }),
  addon('unavailable', 'Missing', undefined, { installable: false, reason: 'Unsupported OS' }),
];
const link = { label: 'Open in browser', url: 'https://example.test/device' };
const job = (state, kind, message, extras = {}) => ({ id: 'setup-01', state, kind, message, ...extras });
const waiting = (prompt, secret) => job('waiting', 'login', 'Authorize this client', { links: [link], prompt: prompt === 'select'
  ? { kind: 'select', id: 'method', message: 'Choose a method', choices: [{ id: 'app', label: 'App', description: 'Use an app' }, { id: 'code', label: 'Code' }] }
  : { kind: 'input', id: 'code', message: 'Paste the code', placeholder: 'Type a code', secret },
});
const jobs = {
  select: waiting('select'), secret: waiting('input', true), open: waiting('input', false),
  waiting: job('waiting', 'login', '', { links: [link] }),
  ...Object.fromEntries(['running', 'waiting', 'cancelling', 'completed', 'cancelled', 'failed'].map(state => [`progress-${state}`, job(state, 'dependencies',
    state === 'running' ? 'Mermaid: ready\n\x1b[31mTools: installing\x1b[0m\nExtra: waiting' : state === 'waiting' ? '' : `Dependencies ${state}`, state === 'running' ? { links: [link] } : {})])),
};

const realLists = prior?.sessionData.real ?? [...frames('reference/session-files'), ...frames('reference/s07'), ...frames('reference-k4-title/generated-title')].flatMap(result => result.entries).filter(row => row.session);
const seed = realLists[0];
const states = ['running', 'waiting', 'cancelling', 'idle'];
const generated = Array.from({ length: 240 }, (_, i) => {
  const session = `fixture-${String(i).padStart(3, '0')}`;
  return { ...seed, session, root: session, title: i % 4 === 1 ? '' : `Work ${i} ${i === 0 ? 'Long title 表🧩 '.repeat(15) : 'summary'}`,
    cwd: i % 3 === 1 ? '/fixture/other' : '/fixture/home/project', lastActivity: now - (i + 1) * 55_000_000,
    preview: i % 2 ? 'alpha beta refactor' : 'quoted words with unicode 表', run: { state: states[i % states.length] } };
});
const sessionData = { generated, real: realLists, empty: [], page: generated.slice(8, 24), first: generated.slice(0, 10), other: generated.filter(row => row.cwd === '/fixture/other') };

const entry = (id, parent, kind, extras = {}) => ({ id, ...(parent ? { parent } : {}), kind, summary: '', timestamp: now - 60_000, ...extras });
const fork = (id, parent, summary, label, labelTimestamp) => entry(id, parent, 'message', { role: 'user', summary,
  ...(label !== undefined ? { label } : {}), ...(labelTimestamp ? { labelTimestamp } : {}),
});
const tree = (branch, entries) => ({ revision: 1, branch, entries });
const variants = [
  fork('root', null, 'Root prompt', 'root', now - 3_600_000), entry('system', 'root', 'model_change', { title: 'Model changed' }),
  fork('start', 'system', 'Search long user text '.repeat(15), 'start', now - 3 * 86_400_000),
  entry('assistant-empty', 'start', 'message', { role: 'assistant', stopReason: 'stop' }),
  entry('assistant-aborted', 'start', 'message', { role: 'assistant', stopReason: 'aborted' }),
  entry('assistant-error', 'assistant-aborted', 'message', { role: 'assistant', stopReason: 'error', errorMessage: 'Message error 表'.repeat(12) }),
  entry('tool', 'assistant-error', 'message', { role: 'toolResult', title: 'Hidden title', summary: 'Tool content' }),
  entry('bash', 'tool', 'message', { role: 'bashExecution', summary: 'echo\ttest' }),
  entry('custom', 'bash', 'custom_message', { title: 'Custom', summary: 'Custom text', label: 'saved', labelTimestamp: now - 390 * 86_400_000 }),
  entry('compaction', 'custom', 'compaction', { title: 'Compaction', summary: 'Compact text' }),
  entry('branch-summary', 'compaction', 'branch_summary', { summary: 'Summary' }),
  entry('usage', 'branch-summary', 'usage'),
  fork('tip', 'usage', 'Final response needle'), fork('second', null, 'Another root'), fork('outside', 'missing', 'Missing parent'),
];
const deep = [fork('a-0', null, 'Root of a long branch')];
for (let i = 1; i < 95; i++) {
  deep.push(fork(`a-${i}`, `a-${i - 1}`, `Depth ${i} 表🧩 text ${i % 7 === 0 ? 'long content '.repeat(12) : ''}`));
  deep.push(fork(`s-${i}`, `a-${i - 1}`, `Sibling at depth ${i}`));
}
const wide = [fork('wide', null, 'Top'), ...Array.from({ length: 180 }, (_, i) => fork(`w-${i}`, 'wide', `Option ${i}`))];
const realTree = prior?.treeData.real ?? frames('reference/session-tree').filter(row => row.branch && row.entries[0].kind).at(-1);
const treeData = { variants: tree('tip', variants), deep: tree('a-94', deep), wide: tree('w-177', wide), empty: tree('missing', []), real: realTree };

const commands = [{ name: 'resume', description: 'Open a previous session' }, { name: 'tree', description: 'Explore a branch' }, { name: 'hint\x1b[31m', description: 'Example\x01 with a control' }, { name: 'new' }];
const alternate = { 'tui.select.up': 'ctrl+k', 'tui.select.down': 'ctrl+j', 'tui.select.confirm': 'ctrl+g', 'tui.select.cancel': ['escape', 'ctrl+b'], 'app.session.rename': [], 'app.exit': 'ctrl+g' };
const themeNames = ['system', 'felan-light', 'felan-dark', 'a', 'Zebra', 'accent', 'accent-2'];
export const inputs = { fixtureHome: '/fixture/home', colors, providers, settings, deps, jobs, sessionData, treeData, commands, alternate, themeNames,
  long: Array.from({ length: 160 }, (_, i) => ({ value: `option-${i}`, label: `Choice ${i}: ${'nested 薄い 🔵 long label '.repeat(6)}` })),
};

const item = (name, kind, steps, options = {}) => ({ name, kind, steps, options });
export const cases = [
  item('select-description', 'select', k(down, up, 'leaf', enter)),
  item('select-value-keep-initial', 'select', k('l', down, 'e', enter), { initialValue: 'leaf', confirmLabel: 'open' }),
  item('select-empty', 'select', k(up, down, enter, 'a', esc), { choices: 'empty' }),
  item('select-no-filter-match', 'select', k('z', enter, '\x7f', enter)),
  item('select-secondary', 'select', k(down, '\x1bt'), { secondary: true }),
  item('select-shortcut-release-csi-u', 'select', k(down, '\x1b[116;3:3u', '\x1b[116;3:1u'), { secondary: true }),
  item('select-shortcut-release-csi-tilde', 'select', k(down, '\x1b[15;1:3~', '\x1b[15;1:1~'), { secondary: true, bindings: { 'app.tools.inspect': 'f5' } }),
  item('select-shortcut-release-csi-arrow', 'select', k(down, '\x1b[1;3:3C', '\x1b[1;3:1C'), { secondary: true, bindings: { 'app.tools.inspect': 'alt+right' } }),
  item('select-secondary-unbound', 'select', k('\x1bt', enter), { secondary: true, bindings: { 'app.tools.inspect': [] } }),
  item('select-long', 'select', k(...repeat(15, down), pageDown, 'option-15', enter), { choices: 'long', initialValue: 'option-150' }),
  item('select-rebound', 'select', k(c('j'), c('k'), c('j'), c('g')), { bindings: alternate }),
  item('select-abort-before', 'select', [], { abortBefore: true }),
  item('select-abort-active', 'select', [...k(down), ['abort'], ...k(enter)]),
  item('select-timeout', 'select', [...k(down), ['timeout', 50], ...k(enter)], { timeout: 50 }),
  item('select-cancel-before-timeout', 'select', [...k(esc), ['timeout', 50]], { timeout: 50 }),
  item('confirm-yes', 'confirm', k(down, enter)),
  item('confirm-no', 'confirm', k(enter)),
  item('confirm-cancel', 'confirm', k(esc)),
  item('confirm-initial-yes', 'confirm', k(enter), { initialValue: 'yes' }),
  item('input-placeholder', 'input', k('Hello', left, '表', enter), { placeholder: 'Type your name' }),
  item('input-initial', 'input', k('X', right, c('e'), '!', enter), { initial: 'Initial phrase' }),
  item('input-prefill-undo-and-release', 'input', k('!', '\x1b[99;5:3u', '\x1b[127;1:3u', '\x1f', '\x1b[27;1;233~', enter), { initial: 'pré🙂' }),
  item('input-cancel', 'input', k('discard', esc)),
  item('secret-input', 'input', k('😀', '\x7f', 'secret', enter), { secret: true, initial: 'hidden' }),
  item('secret-timeout', 'input', [...k('not shown'), ['timeout', 50]], { secret: true, timeout: 50 }),
  item('secret-dispose', 'input', [...k('not shown'), ['dispose']], { secret: true }),
  item('secret-abort-before', 'input', [], { secret: true, abortBefore: true }),
  item('editor-submit', 'editor', k('start ', '\x1b\r', 'new line', enter), { initial: 'Edit me\nsecond line' }),
  item('editor-cancel', 'editor', k('edit', esc)),
  item('custom-inline', 'custom', k('a', 'b', enter)),
  item('custom-overlay', 'custom', k('a', enter), { overlay: true }),
  item('custom-deferred', 'custom', [['mount'], ...k('a', enter)], { deferred: true }),
  item('custom-deferred-abort', 'custom', [['abort'], ['mount']], { deferred: true }),
  item('custom-finish-in-factory', 'custom', [], { finishImmediately: true }),
  item('custom-factory-error', 'custom', [], { factoryError: true }),
  item('custom-deferred-error', 'custom', [['mount', false]], { deferred: true }),
  item('help-default', 'help', k(down, pageDown, pageDown, pageUp, up, esc)),
  item('help-changed', 'help', k(pageDown, pageDown, pageDown, pageDown, pageDown, esc), { bindings: alternate }),
  item('theme-preview-cancel', 'theme', k(up, up, down, esc), { current: 'felan-dark' }),
  item('theme-auto-apply', 'theme', k(down, enter, enter, down, enter, down, enter, up, esc, down, enter), { current: 'system' }),
  item('theme-auto-switch-single', 'theme', k(down, down, down, enter, up, enter), { current: 'felan-light/felan-dark' }),
  item('theme-active-cancel', 'theme', k(esc), { current: 'felan-light/felan-dark' }),
  item('settings-change', 'settings', [...k(enter, down), ['save', true], ...k(down, enter, ' new name ', enter, esc)]),
  item('settings-error', 'settings', [...k(enter), ['save', false], ...k('size', enter, down, enter, esc, esc, esc)]),
  item('settings-children', 'settings', k(down, down, enter, enter, esc, enter, esc, esc)),
  item('settings-preview', 'settings', k('theme', enter, down, esc, enter, down, enter, esc)),
  item('providers-name', 'providers', k('c', 'o', down, enter)),
  item('providers-description', 'providers', k('\x7f', 'e', enter), { initialSearch: 'device' }),
  item('providers-abort', 'providers', [['abort']]),
  item('login-select', 'login', k(down, enter), { job: 'select' }),
  item('login-input', 'login', k('code', enter), { job: 'open' }),
  item('login-secret', 'login', k('🇧🇬', 'secret', enter), { job: 'secret' }),
  item('login-no-prompt', 'login', k('abc', enter, esc), { job: 'waiting' }),
  item('add-ons-navigation', 'dependencies', k(up, down, 'x', down, 'i'), { height: 5 }),
  item('add-ons-retry', 'dependencies', k('r'), { selected: 'failed', policy: 'ask' }),
  item('add-ons-disable', 'dependencies', k('i', 'd'), { policy: 'allow' }),
  item('add-ons-enable', 'dependencies', k('e'), { selected: 'off', policy: 'deny' }),
  item('add-ons-update', 'dependencies', [...k(down), ['refresh'], ...k(esc)], { selected: 'failed', height: 5 }),
  item('add-ons-empty', 'dependencies', k(down, enter, esc), { choices: 'empty' }),
  ...['running', 'waiting', 'cancelling', 'completed', 'cancelled', 'failed'].map(state => item(`progress-${state}`, 'progress',
    [['tick'], ['tick'], ...k('x', state === 'running' ? 'L' : esc)], { job: `progress-${state}` })),
  item('sessions-empty', 'session', k(c('n'), '\t', c('n'), esc), { list: 'empty' }),
  item('sessions-generated', 'session', k(pageDown, down, up, pageUp, c('n'), '\t', c('p'), c('s'), pageDown, enter), { list: 'generated', current: 'fixture-000' }),
  item('sessions-short-viewport', 'session', k(down, down, pageDown, up, enter), { list: 'generated', height: 15 }),
  item('sessions-search', 'session', k('"quoted', ' words"', down, c('r'), c('d'), esc, c('d'), enter), { list: 'generated' }),
  item('sessions-fuzzy-delete', 'session', k('ref', '\x7f', '\x1b[127;5u', '\x7f', '\x7f', '\x1b[127;5u', enter), { list: 'generated' }),
  item('sessions-active-delete-then-rename', 'session', k(c('d'), c('r')), { list: 'generated', current: 'fixture-000' }),
  item('sessions-read-only', 'session', k('\t', c('r'), c('d'), esc), { list: 'generated', manage: false }),
  item('sessions-page', 'session', [['page'], ...k(down), ['finishPages', true], ...k(enter)], { list: 'first', pages: true }),
  item('sessions-page-empty', 'session', [['page'], ['finishPages', false], ...k(enter)], { list: 'empty', pages: true }),
  item('sessions-recorded-frames', 'session', k(c('s'), pageDown, down, c('p'), '\t', enter), { list: 'real' }),
  item('tree-empty', 'tree', k('p', pageDown, 'L', enter, esc), { tree: 'empty' }),
  item('tree-model-filters', 'tree', k(c('d'), c('t'), c('u'), c('l'), c('a'), c('o'), '\x1b[79;6u', 'T', down, up, enter), { tree: 'variants' }),
  item('tree-branch-keys', 'tree', k(fold, fold, unfold, down, fold, up, unfold, left, right, pageUp, pageDown, enter), { tree: 'variants', selected: 'root' }),
  item('tree-wide-fold-root', 'tree', k(fold, unfold, unfold, up, pageDown, enter), { tree: 'wide', selected: 'wide' }),
  item('tree-deep-horizontal', 'tree', k(fold, fold, unfold, unfold, up, down, right, enter), { tree: 'deep' }),
  item('tree-search-reset', 'tree', k('ne', 'edl', 'e', '\x7f', ' nope', esc, esc), { tree: 'variants' }),
  item('tree-search-utf16', 'tree', k('🧩', '\x7f', esc, esc), { tree: 'deep' }),
  item('tree-search-encoded-text', 'tree', k('\x1b[129513;1u', '\x1b[27;1;129513~', '🧩', esc, esc), { tree: 'deep' }),
  item('tree-label-time', 'tree', k('T', down, down, down, enter), { tree: 'variants', selected: 'root', view: { filter: 'labeledOnly', query: '', folded: [], showLabelTimestamps: false } }),
  item('tree-label-edit', 'tree', k('L', 'old ', esc, 'L', c('e'), ' renamed', enter), { tree: 'variants', selected: 'custom', view: { filter: 'all', query: '', folded: ['second'], showLabelTimestamps: true } }),
  item('tree-copy', 'tree', [...k(c('x')), ['clipboard', true], ...k(down, c('x')), ['clipboard', false], ...k(esc)], { tree: 'variants', selected: 'assistant-error' }),
  item('tree-copy-unavailable', 'tree', k(c('x'), esc), { tree: 'variants', selected: 'system', view: { filter: 'all', query: '', folded: [], showLabelTimestamps: false } }),
  item('tree-recorded-frames', 'tree', k(up, down, fold, 'T', enter), { tree: 'real' }),
];

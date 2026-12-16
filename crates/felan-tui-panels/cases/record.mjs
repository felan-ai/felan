import { existsSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4');
process.env.TZ = 'UTC';
const here = new URL('./', import.meta.url);
const dist = new URL('../../../original/apps/felan/dist/', here);
const references = new URL('../../../migration/session-cases/', here);
const load = path => import(new URL(`${path}.js`, dist));
const ext = (name, path = 'data') => load(`../node_modules/@felan-ai/ext-${name}/dist/${path}`);
const { parseUiPresentation } = await load('../node_modules/@felan-ai/session-protocol/dist/index');
const { bundledClientThemes } = await load('tui/theme');
const { renderSegments } = await load('tui/renderers/powerline/segments');
const { renderPowerlineData } = await load('tui/renderers/powerline/projected-footer');
const { DEFAULT_CONFIG, parseDisplayLines } = await load('tui/renderers/powerline/config');
const { getSymbols } = await load('tui/renderers/powerline/symbols');
const { TasksOverlay } = await load('tui/renderers/tasks/tasks-overlay');
const { ProcessViewPanel } = await load('tui/renderers/processes/process-view');
const { BackgroundBashCompletionComponent, completionJob } = await load('tui/renderers/processes/completion-message');
const { PlanReview } = await load('tui/renderers/prewalk/plan-review');
const { PromptHistoryPicker } = await load('tui/renderers/prompt-history/picker');
const { InsightsPanel } = await load('tui/renderers/insights/panel');
const { SavingsPanel } = await load('tui/renderers/savings/panel');
const { readInsightsDashboard } = await ext('insights');
const { readSavingsDashboard } = await load('savings/data');
const { emptyTaskState } = await ext('tasks');
const { getKeybindings, setCapabilities } = await load('../node_modules/@earendil-works/pi-tui/dist/index');
const pi = new URL('../node_modules/@earendil-works/pi-coding-agent/dist/index.js', dist);
const requirePi = createRequire(pathToFileURL(realpathSync(pi)));
(await import(pathToFileURL(requirePi.resolve('chalk')))).default.level = 1;
setCapabilities({ trueColor: true, hyperlinks: false });
const now = Date.parse('2026-03-20T12:00:00.000Z');
const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args) { super(...(args.length ? args : [now])); }
  static now() { return now; }
};

function find(track, scenario, predicate, last = false) {
  const file = new URL(`${track}/${scenario}/server-frames.jsonl`, references);
  let found;
  function visit(value) {
    if (!value || typeof value !== 'object') return;
    if (predicate(value)) found = value;
    if (!found || last) for (const child of Object.values(value)) visit(child);
  }
  for (const line of readFileSync(file, 'utf8').trim().split('\n')) {
    visit(JSON.parse(line));
    if (found && !last) break;
  }
  if (!found) throw new Error(`Missing input in ${track}/${scenario}`);
  return found;
}
const hint = (id, kind, extra = () => true) => v => v.hint?.id === id && v.kind === kind && extra(v);
const source = {
  powerline: find('reference-packaged', 'packaged-catalog', hint('felan.powerline', 'view')),
  tasks: find('reference-k4', 'session-actions', hint('felan.tasks', 'view')),
  process: find('reference-k4', 'process-control', v => v.kind === 'foreground' && v.state === 'running' && typeof v.command === 'string'),
  prompt: find('reference-k4', 'prompt-history', hint('felan.prompt-history', 'view', v => v.items.length > 0)),
  insights: find('reference-k8', 'insights-open', hint('felan.insights-report', 'document', v => typeof v.data?.dashboard === 'string')),
  populatedInsights: find('reference-k8', 'insights-open', hint('felan.insights-report', 'document', v => v.revision === 2)),
  savings: find('reference-packaged', 'savings-command-data', hint('felan.savings-dashboard', 'document', v => typeof v.data?.dashboard === 'string')),
};
const recordedPlanForm = readdirSync(references).filter(n => n.startsWith('reference')).flatMap(track => readdirSync(new URL(`${track}/`, references))
  .filter(scenario => scenario.includes('prewalk') && existsSync(new URL(`${track}/${scenario}/server-frames.jsonl`, references)))
  .map(scenario => [track, scenario])).map(([track, scenario]) => {
    try { return find(track, scenario, hint('prewalk.plan-review', 'form', v => typeof v.markdown === 'string')); } catch { return undefined; }
  }).find(Boolean);
const up = '\x1b[A', down = '\x1b[B', right = '\x1b[C', left = '\x1b[D', home = '\x1b[H', end = '\x1b[F';
const pgup = '\x1b[5~', pgdn = '\x1b[6~', del = '\x1b[3~', back = '\x7f';
const enter = '\r', esc = '\x1b', tab = '\t', ctrlU = '\x15', ctrlD = '\x04', ctrlR = '\x12', ctrlS = '\x13';
const move = [down, down, up, pgdn, pgup, ctrlD, ctrlU, end, home];
const many = Array.from({ length: 35 }, (_, i) => `Line ${i + 1} with 表 and words to wrap across a narrow viewport.`).join('\n');
const action = (id, target = 'element', outcome = 'submit') => ({ id, label: id, target, outcome });
const actions = (...ids) => ids.map(id => action(id, 'element', id === 'close' ? 'cancel' : 'submit'));
const doc = (id, title, markdown, ids, data) => ({ kind: 'document', id, revision: 1, title, markdown, fallback: title, actions: actions(...ids), ...(data ? { data } : {}) });
const field = (id, valueKind = 'text') => ({ id, label: id, valueKind });
const view = (id, title, fields, items, actions) => ({ kind: 'view', id, revision: 1, title, fallback: title, fields, items, actions });
const statuses = ['ready', 'waiting', 'in_progress', 'completed', 'blocked', 'cancelled'];
const taskId = i => `T-${(i + 1).toString(36).toUpperCase().padStart(6, '0')}`;
const taskItems = Array.from({ length: 25 }, (_, i) => ({ id: taskId(i), values: {
  availability: statuses[i % statuses.length], priority: i % 5, title: i % 3 ? `Task ${i}` : `Task ${i} 表 ${'long '.repeat(16).trim()}`, owner: i % 5 === 0 ? 'worker' : '', waitingOn: taskId(0),
}, fallback: `Task ${i}` }));
const taskFields = [field('availability'), field('priority', 'number'), field('title'), field('owner'), field('waitingOn')];
const tasks = view('task-view', 'Session Tasks', taskFields, taskItems, [...actions('close', 'refresh', 'previous', 'next', 'graph'), action('detail', 'item')]);
const taskGraph = view('task-graph', 'Task Graph', [...taskFields, field('depth', 'number'), field('relatedAvailability'), field('blockedBy'), field('unblocks')], taskItems.map((row, i) => ({...row, values: { ...row.values, depth: Math.floor(i / 5), relatedAvailability: JSON.stringify({[taskId(i - 1)]: 'waiting'}), blockedBy: i ? taskId(i - 1) : '', unblocks: i < taskItems.length - 1 ? taskId(i + 1) : '' }})), actions('close', 'back', 'refresh'));
const taskDetails = doc('task-detail', 'Task Detail', '# Task details', ['close', 'back', 'graph', 'refresh'], { taskId: taskId(0), prerequisites: 0, dependents: 2, records0: JSON.stringify([
  ...Object.entries({id: taskId(0), title: 'Review 表 and wide lines', status: 'pending', availability: 'ready', priority: '2', ownerSessionId: 'owner', description: many, result: 'First\n\nLast', createdAt: '2026-01-01T00:00:00Z'}).map(([field, value]) => ({field, value})),
  { relation: 'dependent', id: taskId(1), availability: 'blocked', title: 'A title 表'.repeat(14) }, { relation: 'dependent', id: taskId(2), availability: 'waiting', title: 'Short' },
]) });
const taskState = { ...emptyTaskState(), revision: 3, tasks: taskItems.slice(0, 3).map((r, i) => ({ id: r.id, title: r.values.title, status: 'pending', priority: r.values.priority, blockedBy: i > 0 ? [taskId(i - 1)] : [], description: many, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-02T00:00:00Z' })) };
const stateJobs = Array.from({ length: 18 }, (_, i) => ({ id: `job-${i}`, status: ['running', 'completed', 'failed', 'killed', 'unknown'][i % 5], command: i === 0 ? source.process.command : `Sample command ${i} 表\nsecond line`, commandTruncated: i % 2 === 1, startedAt: now - 20_000, updatedAt: now - 5000 }));
const localProcess = { viewId: 'background-processes', sequence: 1, offset: 0, total: 40, running: 4, jobs: stateJobs, selectedId: 'job-0' };
const processView = view('processes', 'Background Processes', [field('status'), field('command'), field('clipped', 'boolean')], stateJobs.map(job => ({id: job.id, fallback: job.command, values: {status: job.status, command: job.command.replace('\n', ' '), clipped: job.commandTruncated}})), [...actions('close', 'refresh', 'search', 'recent', 'previous', 'next'), action('read', 'item')]);
const processDocument = doc('process-detail', 'Bounded tail', many.replaceAll('words', '&lt;words&gt;'), ['close', 'list', 'stop', 'kill', 'refresh', 'previous-output', 'next-output']);
const manyPrompts = { ...source.prompt, items: Array.from({length: 21}, (_, i) => ({...source.prompt.items[0], id: `item-${i}`, values: {...source.prompt.items[0].values, preview: `${source.prompt.items[0].values.preview} 第${i}頁 ${'many '.repeat(i % 7)}`.trim(), clipped: i % 2 === 0}})) };
const promptDocument = doc('prompt-detail', 'Full prompt', many, ['close', 'back', 'previous', 'next']);
const promptState = { loading: false, complete: false, scanned: 50, total: 130, items: manyPrompts.items.map((row, i) => ({ id: row.id, text: `${row.values.preview}\nA second line.`, cwd: i % 2 ? '/work/wide-表' : '', sessionLabel: 'Sample', sessionName: i % 3 ? ' Sample Archive ' : undefined, timestamp: row.values.timestamp })) };
const realPowerline = source.powerline.items.map(i => ({name: i.values.segment, values: JSON.parse(i.values.data), colorKey: i.values.color}));
const segment = (name, values, colorKey = name) => ({name, colorKey, values});
const generatedPowerline = [
  segment('directory', {cwd: '/repos/表名/long folder with spaces/worktree'}),
  segment('git', {branch: 'feature/long-table-sorting', sha: '123abcd', dirty: true, changedFiles: 13, stashCount: 2, repoName: 'Felan', tag: 'release', timeSinceCommit: '30m', upstream: {name: 'origin/branch', ahead: 2, behind: 3}}),
  segment('model', {id: 'example-model-name', provider: 'example', reasoning: true, thinkingLevel: 'high', providerCount: 2}),
  segment('session', {input: 1007, output: 12222, cacheRead: 1230000, cacheWrite: 10001000, cost: 0.0625}),
  segment('subscription', {provider: 'anthropic', windows: [{label: 'Extra [$5]', usedPercent: 33, resetAt: '2026-03-21T13:13:00.000Z'}, {label: 'Daily Day', usedPercent: 56.75, resetDescription: '__ACTIVE__'}, {label: 'Weekly Week', usedPercent: 23, resetAt: '2026-03-20T13:14:00.000Z'}]}),
  segment('savings', {loading: false, periodDays: 7, result: {savedCostUsd: -32.625, hasUnpricedMeasurements: true}}),
  segment('context', {contextWindow: 204800, tokens: 153000, percent: 74.75}),
  segment('version', {version: '1.2.3-example'}),
];
const insightsData = readInsightsDashboard(source.populatedInsights.data);
Object.assign(insightsData, {
  loadedSessions: 1301,
  totals: {...insightsData.totals, sessions: 1299, messages: 999950, tokens: 2350500, cost: 0.125, userMessages: 125, avgSessionMinutes: 66.5},
  daily: Array.from({length: 28}, (_, i) => ({date: `2026-03-${String(i + 1).padStart(2, '0')}`, sessions: i % 16, messages: i * 5, cost: i / 1000, tokens: i * 4069})),
  hourly: Array.from({length: 24}, (_, i) => i % 13),
  tools: [{name:'read', count:1100}, {name:'Very long name with 表 in a narrow terminal', count:25}],
  models: [{name:'Model 表 name', sessions:30, messages:1234, tokens:1234567, cost:0.125, avgSessionMinutes:89, toolErrorsPerSession:0.125}],
  projects: Array.from({length: 30}, (_, i) => ({name: `Project ${i} 表 ${'long '.repeat(i % 6)}`.trim(), sessions: i + 1, messages: 3333 * (30 - i), tokens: i * 6800, cost: i * 0.03125, durationMinutes: i * 25})),
  thinkingLevels: [{name:'high',count:2250}], stopReasons: [{name:'stop',count:3214}],
  rage: {total:35, messagesWithSwears:18, byModel:[{name:'a model',count:26}], topWords:[{word:'example',group:'example group',count:15}], byHour:Array.from({length:24}, (_, i) => i % 9), byProject:[{name:'wide 表',count:5000}]},
  sessions: {query:'find 表', page:0, pageCount:2, matched:41, rows:Array.from({length:40}, (_, i) => ({start:'2026-03-20T12:34:56.000Z', project:`Project ${i} 表`, messages:i * 23, tokens:i * 360, durationMinutes:i * 7, cost:i * 0.03125, models:['Codex','Claude']}))},
  notice: {level:'warning', text:'Example notice'},
});
insightsData.range.to = '2026-03-28T00:00:00.000Z';
const richInsights = {...source.populatedInsights, data:{dashboard:JSON.stringify(insightsData)}, actions:[...source.populatedInsights.actions, ...actions('sessions-previous', 'sessions-next').filter(a => !source.populatedInsights.actions.some(b => b.id === a.id))]};
const savingsData = readSavingsDashboard(source.savings.data);
const savingsAll = savingsData.ranges.find(r => r.id === 'all');
const sampleSession = savingsData.sessions[0];
const sampleShare = savingsAll.sessions[0];
for (let i = 1; i < 36; i++) {
  savingsData.sessions.push({...sampleSession, id: `session-${i}`, title: `Title ${i} with 表 and words to wrap`});
  savingsAll.sessions.push({...sampleShare, session: i, savedUsd: i % 2 ? -0.005 * i : i * 100.005, decisions: i + 2200, savedTokens: -1234567});
}
savingsAll.omittedSessions = 4;
savingsAll.totals.savedUsd = -1001.005;
savingsAll.totals.savedTokens = -1002500;
const richSavings = {...source.savings, data:{dashboard:JSON.stringify(savingsData)}};
const encodeFrames = frames => {
  const pool = [];
  const lookup = new Map();
  const encoded = frames.map(frame => frame.map(line => {
    if (!lookup.has(line)) { lookup.set(line, pool.length); pool.push(line); }
    return lookup.get(line);
  }));
  return {frames:encoded, pool};
};
const configs = Object.fromEntries(generatedPowerline.map(({name}) => [name, {}]));
const out = [];
function power(theme, themeName, name, width, display, definitions, segments, statuses = [], extra = []) {
  const input = { display, definitions, segments, statuses, extra, now };
  const rendered = parseDisplayLines(definitions).map(line => renderSegments(line, { data: { segments }, symbols: getSymbols(display.charset), statuses }));
  out.push({name: `powerline/${name}/${themeName}/${width}`, panel: 'powerline', theme: themeName, width, input, expected: {...encodeFrames([renderPowerlineData({...display, lines: rendered}, theme, width, extra)]), results: []}});
}
const defaults = DEFAULT_CONFIG.display;
const rows = 18;
const briefPlan = '# Plan review\n\n1. Review the current work.\n9. Keep the wide 表 labels.\n\n> Review only.\r\n\n`text`';
function panelCase(theme, themeName, name, panel, width, input, keys = [], settings = {}) {
  const cols = settings.rows ?? rows;
  const results = [];
  const emit = value => results.push(value ?? null);
  const choose = (id, item) => results.push([id ?? null, item ?? null]);
  const host = { terminal: {rows: cols}, requestRender() {} };
  const redraw = () => {};
  let component;
  const timers = new Map();
  let timer = 0;
  const originalTimers = [globalThis.setTimeout, globalThis.clearTimeout];
  const flush = () => { const pending = [...timers.values()]; timers.clear(); for (const task of pending) task(); };
  if (panel === 'prompt' || panel === 'prompt-local') {
    globalThis.setTimeout = (task, delay) => { timers.set(++timer, () => task(delay)); return timer; };
    globalThis.clearTimeout = id => timers.delete(id);
  }
  try {
    if (['tasks', 'process', 'prompt', 'insights', 'savings'].includes(panel)) parseUiPresentation(input);
    switch (panel) {
      case 'tasks': component = new TasksOverlay(undefined, theme, () => choose('close'), redraw, undefined, settings.overlay ? 'overlay' : 'inline', { initial: settings.navigation }, {source: input, action: choose}); break;
      case 'tasks-local': {
        let publish;
        component = new TasksOverlay({ subscribe: cb => { publish = cb; return () => {}; }, snapshot: () => { if (component) choose('refresh'); return new Promise(() => {}); } }, theme, () => choose('close'), redraw, undefined, settings.overlay ? 'overlay' : 'inline', { requestDetails: settings.requestDetails ? id => choose('detail', id) : undefined });
        publish(input);
        break;
      }
      case 'process': component = new ProcessViewPanel(undefined, theme, emit, redraw, settings.navigation, {source: input, action: choose, dismiss: () => choose('close')}); break;
      case 'process-local': component = new ProcessViewPanel(input, theme, emit, redraw, settings.navigation); break;
      case 'completion': component = new BackgroundBashCompletionComponent(completionJob(input.details), input.fallback, settings.expanded, settings.padding, theme); break;
      case 'plan': component = new PlanReview(host, theme, getKeybindings(), input, emit, settings.max === undefined ? undefined : result => Buffer.byteLength(result.feedback ?? '') > settings.max ? 'This response is too large. Shorten the feedback and try again.' : undefined); component.focused = true; break;
      case 'prompt': component = new PromptHistoryPicker(undefined, theme, redraw, () => choose('close'), settings.overlay ? 'overlay' : 'inline', settings.navigation, {source: input, action: choose, use: () => emit('use'), search: (query, scope) => emit({query, scope})}); break;
      case 'prompt-local': component = new PromptHistoryPicker(async (scope, query, update) => { emit({query, scope}); update(input); return input; }, theme, redraw, emit, settings.overlay ? 'overlay' : 'inline', settings.navigation); component.focused = true; if (settings.start) { flush(); flush(); } break;
      case 'insights': component = new InsightsPanel(input, input.data ? readInsightsDashboard(input.data) : undefined, {tab:'overview', scroll:{}, metric:'sessions', sort:'messages'}, theme, () => cols, redraw, emit); break;
      case 'savings': {
        const d = input.data ? readSavingsDashboard(input.data) : undefined;
        component = new SavingsPanel(input, d, {tab: d?.initialTab ?? 'overview', range:d?.initialRange ?? '30d', scroll:{}, selected:0}, theme, () => cols, redraw, emit); break;
      }
      default: throw new Error(`Unknown panel ${panel}`);
    }
    const frames = [component.render(width)];
    for (const k of keys) {
      if (typeof k === 'number') component.handleMouse({ type: 'wheel', wheelDelta: k });
      else component.handleInput(k);
      if (panel.startsWith('prompt')) flush();
      frames.push(component.render(width));
    }
    component.dispose?.();
    out.push({name: `${panel}/${name}/${themeName}/${width}`, panel, theme: themeName, width, input, keys, settings, expected: {...encodeFrames(frames), results}});
  } finally { [globalThis.setTimeout, globalThis.clearTimeout] = originalTimers; }
}
for (const [themeName, theme] of bundledClientThemes()) {
  if (!['felan-light', 'felan-dark'].includes(themeName)) continue;
  const p = (name, panel, width, input, keys, settings) => panelCase(theme, themeName, name, panel, width, input, keys, settings);
  for (const width of [40, 80, 120]) {
    power(theme, themeName, 'reference', width, defaults, defaults.lines, realPowerline, ['build complete', '● 1 process']);
    const extended = {...configs, status: {}, git: {showSha:true, showTag:true, showTimeSinceCommit:true, showUpstream:true, showRepoName:true}, session:{type:'breakdown'}, context:{displayStyle:'blocks', width:17, warningThreshold:55, criticalThreshold:73}};
    for (const style of ['minimal', 'capsule', 'powerline']) for (const charset of ['text', 'unicode']) {
      power(theme, themeName, `${style}-${charset}`, width, {style, charset, autoWrap:true, padding:1}, [{segments: extended}], generatedPowerline, ['\x1b[31mred\x1b[0m\nwide 表','completed','watching','warning','done again', '  '], ['Extra row 表 '.repeat(15)]);
    }
    p('reference-empty', 'tasks', width, source.tasks, ['g', 'r', 'a', 'q']);
    p('list', 'tasks', width, tasks, [up, ...Array(22).fill(down), 'j', 'k', end, ctrlD, ctrlU, home, enter, right, '[', ']', 'g', 'r', 'a', esc], {overlay: true});
    p('graph', 'tasks', width, taskGraph, ['j', 'k', ...move, 'g', 'r', esc]);
    p('detail', 'tasks', width, taskDetails, ['j', 'k', ...move, back, left, 'g', 'a', 'q']);
    p('view', 'process', width, processView, [up, down, home, end, enter, right, 's', 'k', 'r', '[', ']', ctrlD, ctrlU, ctrlR, 'h', 'a', 'q']);
    p('document', 'process', width, processDocument, [...move, left, back, '[', ']', 'a', 's', 'k', 'r', esc]);
    p('feedback', 'plan', width, `${recordedPlanForm?.markdown ?? briefPlan}\n\n${many.replaceAll('\n', '\n\n')}`, [pgdn, pgup, ctrlD, ctrlU, home, end, -1, 1, 'j', 'k', up, down, enter, 'foo', '\n', '表', enter, esc, enter, back, back, back, back, back, back, 'ok', enter], { max: 5 });
    p('view', 'prompt', width, manyPrompts, [up, ...Array(15).fill(down), enter, '[', ']', ctrlS, ctrlR, '\x1b[114;9u', '表', back, '\x1ba', '\x03'], {overlay: true});
    p('document', 'prompt', width, promptDocument, [...Array(14).fill(down), up, '[', ']', left, back, 'u', enter, esc]);
    p('populated-reference', 'insights', width, source.populatedInsights, ['2', '3', '4', '5', 'q']);
    p('populated', 'insights', width, richInsights, ['1', end, home, 'm', 'm', '2', '3', 's', 's', 's', '4', down, pgdn, end, home, '5', '4', right]);
    p('long', 'savings', width, richSavings, ['1', end, home, '3', pgdn, end, up, enter, pgdn, esc, home, '4', 'R']);
    p('reference', 'insights', width, source.insights, [...move, -1, 1, 'm', 'm', tab, '3', 's', 's', 's', 's', '4', '5', '1', '2', '4', right]);
    p('reference', 'savings', width, source.savings, [...move, '2', tab, down, pgdn, end, home, enter, 1, esc, '4', 'r', 'r', 'r', 'r', 'r', '1', '3', 'R']);
    for (const status of ['completed', 'failed', 'killed', 'unknown', 'running']) {
      p(status, 'completion', width, {details:{job:{id:'bash-20260203-a0b1c2', command:'sample command\nwith 表 and words', status, exitCode:1, signal:'STOP', error:'Wide failure 表'}}, fallback:'# Fallback\r\n- One\n* Two\n+ Three\nFour'}, [], {expanded:width !== 80, padding:2});
    }
  }
  for (const width of [0, 1, 12]) {
    power(theme, themeName, 'narrow', width, {style:'powerline', charset:'unicode', autoWrap:false, padding:0}, [{segments:{model:{align:'right'}, directory:{style:'full'}, context:{enabled:false}}}], generatedPowerline);
    p('tiny', 'plan', width, '', [down, down, enter], {rows: width === 12 ? 2 : 1});
  }
  for (const [i, style] of ['bar', 'dots', 'blocks-line', 'text'].entries()) {
    const charset = i % 2 ? 'text' : 'unicode';
    const data = generatedPowerline.map(s => s.name === 'subscription' ? segment(s.name, {provider:['openai', 'codex', 'xai', 'anthropic'][i], windows: [{label:'Main 5h', usedPercent:20, resetDescription:'tomorrow'}]}) : s);
    power(theme, themeName, `options-${style}`, 80, {style:'minimal', charset, autoWrap:false, padding:2}, [{segments:{context:{displayStyle:style, showPercentageOnly: i === 3}, directory:{style:'basename'}, session:{type:['tokens','cost','both','breakdown'][i]}, subscription:{showPercentage: i % 2 === 0, showProviderName:i > 1, showReset: i % 2 === 0, colorKey:'extensionStatus3'}}}], data);
  }
  for (const [name, data] of Object.entries({loading:{loading:true}, oauth:{error:{code:'NO_CREDENTIALS'}}, companion:{error:{code:'COMPANION_UNAVAILABLE'}}, 'rate-limit':{error:{code:'HTTP_ERROR', httpStatus:429}}, http:{error:{code:'HTTP_ERROR', httpStatus:503}}, failure:{error:{code:'FETCH_ERROR'}}, empty:{}})) {
    power(theme, themeName, name, 80, defaults, [{segments:{subscription:{}, savings:{}, git:{}, context:{showTokensOnly: true}}}], [segment('subscription', {provider:'openai',windows:[],...data}), segment('savings', {loading:name === 'loading',periodDays:7}), segment('git', {dirty:false,branch:'main'}), segment('context', {contextWindow:128000,tokens:null,percent:null})]);
  }
  power(theme, themeName, 'fractional-widths', 120, {style:'minimal', charset:'unicode', autoWrap:true, padding:1.75}, [{segments:{context:{displayStyle:'blocks-line',width:7.25}}}, {segments:{context:{displayStyle:'text'}}}], generatedPowerline);
  power(theme, themeName, 'subscription-reset-windows', 120, defaults, [{segments:{subscription:{}}}], [segment('subscription',{provider:'openai',windows:[{label:'past',usedPercent:10,resetAt:'2026-03-19T12:00:00.000Z'},{label:'minutes',usedPercent:23,resetAt:'2026-03-20T12:15:00.000Z'},{label:'hours',usedPercent:33,resetAt:'2026-03-20T13:00:00.000Z'},{label:'days',usedPercent:43,resetAt:'2026-03-21T12:00:00.000Z'}]})]);
  p('previous', 'insights', 80, richInsights, ['4', left]);
  p('local', 'tasks-local', 80, taskState, ['r', 'j', 'k', end, home, enter, ctrlD, ctrlU, left, 'g', pgdn, end, 'g', 'q']);
  p('empty', 'tasks-local', 80, emptyTaskState(), ['g', 'g', enter, esc]);
  p('page', 'process-local', 80, localProcess, [down, up, ctrlD, ctrlU]);
  p('last', 'process-local', 80, localProcess, ['G']);
  p('open', 'process-local', 80, localProcess, [down, right]);
  p('stop', 'process-local', 80, localProcess, ['s']);
  p('kill', 'process-local', 80, localProcess, ['k']);
  p('empty', 'process-local', 80, {...localProcess, jobs:[], total:0, running:0, selectedId:undefined}, [enter, 'r']);
  for (const [name, index, script] of [['scroll', 0, [down, ctrlD, up, ctrlU, home, '[', ']', 'q']], ['jump-first', 1, ['g']], ['jump-last', 1, [end]], ['back', 2, [back]], ['close', 2, [esc]]]) {
    p(name, 'process-local', 80, {...localProcess, detail:{id:'job-0', index, chunks:3, text:many}}, script);
  }
  p('feedback-success', 'plan', 80, briefPlan, ['j', enter, 'table', '\n', '表', enter]);
  p('approve', 'plan', 80, briefPlan, [enter]);
  p('dismiss', 'plan', 80, briefPlan, [esc]);
  p('empty-view', 'prompt', 80, {...source.prompt, items:[]}, [enter, 'x', esc]);
  p('local', 'prompt-local', 80, promptState, [down, '\x10', '\x0e', pgdn, pgup, 'v', 'b', '表', back, del, ctrlR, ctrlS, '\x1b[114;9u', enter], {start:true});
  p('loading', 'prompt-local', 80, {...promptState, loading:true, items:[]}, [esc]);
  p('reference-item', 'prompt', 80, source.prompt, [enter]);
  p('search', 'insights', 80, source.insights, ['/']);
  p('open', 'insights', 80, source.insights, ['o']);
  p('range', 'insights', 80, source.insights, ['r']);
  p('close', 'insights', 80, source.insights, ['q']);
  p('markdown', 'insights', 80, doc('plain-insights', 'Insights fallback', briefPlan, []), [...move, esc]);
  p('close', 'savings', 80, source.savings, [esc]);
  p('markdown', 'savings', 80, doc('plain-savings', 'Savings fallback', briefPlan, []), [...move, esc]);
}
const target = process.argv[2] ?? new URL('panels.jsonl', here);
writeFileSync(target, `${out.map(row => JSON.stringify(row)).join('\n')}\n`);
console.log(`Recorded ${out.length} cases and ${out.reduce((n, r) => n + r.expected.frames.length, 0)} frames.`);

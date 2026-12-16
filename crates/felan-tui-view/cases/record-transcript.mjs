import { createRequire } from 'node:module';
import { existsSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const here = new URL('./', import.meta.url);
const dist = new URL('../../../original/apps/felan/dist/', here);
const references = new URL('../../../migration/session-cases/', here);
const pi = new URL('../node_modules/@earendil-works/pi-coding-agent/dist/index.js', dist);
const requirePi = createRequire(pathToFileURL(realpathSync(pi)));
const chalk = (await import(pathToFileURL(requirePi.resolve('chalk')))).default;
chalk.level = 1;
const { setThemeInstance } = await import(new URL('modes/interactive/theme/theme.js', pi));
const { setCapabilities, setKeybindings, Text } = await import(new URL('../node_modules/@earendil-works/pi-tui/dist/index.js', dist));
const load = path => import(new URL(`${path}.js`, dist));
const { createClientKeybindings } = await load('tui/keybindings');
const { projectTuiTranscript, transcriptNoteText } = await load('tui/transcript');
const { ToolInspector, inspectTools } = await load('tui/tool-inspector');
const { ShellExecution, shellExecutionMessage } = await load('tui/shell-execution');
const { startupHeader } = await load('tui/startup-header');
const { FELAN_VERSION } = await load('version');
const { createSessionTitleSync } = await load('client/session-title');
const { AgentTranscript } = await load('subagents/agent-transcript');
const { TranscriptAssistant, TranscriptSkillInvocation, TranscriptCompaction } = await load('subagents/transcript-components');
const { SubagentCompletionComponent, completionNotices } = await load('subagents/completion-presentation');
const { CompactionMethodMessageComponent } = await load('compaction-presentation');
const { inlineText, summaryLines, messageText } = await load('tui/completion-text');
const { renderThinkingGroupMarkdown } = await load('thinking-groups');
const { terminalToolPresentation } = await load('tui/tool-presentation');
const { presentContextDocument } = await load('tui/renderers/context-view');
const { presentMemoryHistory } = await load('tui/renderers/memory');
const { presentFusionPickerView, presentFusionReviewDocument } = await load('tui/renderers/fusion');
const { bundledClientThemes, clientMarkdownTheme } = await load('tui/theme');
const { createSessionState, reduceSession } = await load('client/reducer');
const { presentationCliOptions } = await load('tui/presentation-preferences');
const { processStatus, powerlineViewData } = await load('client/powerline-presenter');
const protocol = await import(new URL('../../../original/packages/session-protocol/dist/index.js', here));

const keys = createClientKeybindings();
const bindings = Object.fromEntries(['app.interrupt', 'app.clear', 'app.exit', 'app.tools.expand', 'app.tools.inspect', 'app.thinking.toggle'].map(key => [key, keys.getKeys(key)]));
setKeybindings(keys);
Date.now = () => 1766784000000;
const tui = { terminal: { rows: 24 }, requestRender() {} };
const rows = [];
const widths = [40, 80, 120];
const themeNames = ['felan-dark', 'felan-light'];
const modes = ['256color', 'truecolor'];
const options = { hideThinking: false, showImages: false, imageWidthCells: 60, outputPad: 1, toolMode: 'grouped', mermaid: 'off' };
const render = (name, kind, input, create, setups = [{ input: {}, update: () => {} }]) => {
  const table = [];
  for (const mode of modes) {
    setCapabilities({ trueColor: mode === 'truecolor', hyperlinks: false, images: null });
    const themes = bundledClientThemes();
    for (const name of themeNames) {
      const theme = themes.get(name);
      setThemeInstance(theme);
      const markdown = clientMarkdownTheme(() => theme);
      const component = create(theme, markdown);
      table.push({ mode, theme: name, steps: setups.map(({ input, update }) => {
        update(component);
        return { input, widths: widths.map(width => component.render(width)) };
      }) });
      component.dispose?.();
    }
  }
  rows.push({ name, kind, input, table });
};
const expanded = [false, true, false].map(expanded => ({ input: { expanded }, update: component => component.setExpanded(expanded) }));
const asst = (content, extra = {}) => ({ role: 'assistant', timestamp: 123, content, ...extra });
const text = text => ({ type: 'text', text });
const thinking = thinking => ({ type: 'thinking', thinking });
const basic = asst([text('Starting. **Example**'), thinking('I need the total. See p. 2.\n\n```text\nabc\n```'), thinking('Second block.'), { type: 'toolCall', id: 'tool', name: 'read', arguments: { path: '/fixture' } }, text('Result 表.')]);
for (const [name, message] of Object.entries({ mixed: basic, aborted: asst([], { stopReason: 'aborted' }), error: asst([], { stopReason: 'error', errorMessage: '\x1b[31mexample\x1b[0m' }), length: asst([text('text')], { stopReason: 'length' }) })) {
  render(`assistant/${name}`, 'assistant', { message }, (theme, markdown) => new TranscriptAssistant(message, false, markdown, 1, () => theme, 'off'), [false, true].map(hidden => ({ input: { hidden }, update: component => component.setHideThinkingBlock(hidden) })));
}
const stream = asst([text('Long partial **text')]);
const longer = asst([text('Long partial **text**.\n\nNew paragraph.'), thinking('A thought.')]);
render('assistant/stream', 'assistant', { message: stream, streaming: true }, (theme, markdown) => new TranscriptAssistant(stream, false, markdown, 1, () => theme, 'off', true), [stream, longer].map(message => ({ input: { message }, update: component => component.updateContent(message, true) })));
const skill = { name: 'sample skill', content: '## Heading\n\n> Instructions. 表' };
render('skill', 'skill', { skill, hint: 'ctrl+o' }, (theme, markdown) => new TranscriptSkillInvocation(skill, markdown, () => theme, 1, () => 'ctrl+o'), expanded);
const compact = { role: 'compactionSummary', tokensBefore: 29840, timestamp: 123, summary: 'First **summary**.\n\n- Two\n- Three' };
render('compaction/boxed', 'compaction', { message: compact, method: 'Summary', layout: 'boxed' }, (theme, markdown) => new TranscriptCompaction(compact, markdown, () => theme, 1, () => 'ctrl+o', 'Summary'), expanded);
render('compaction/inline', 'compaction', { message: compact, method: 'Summary', layout: 'inline' }, (_theme, markdown) => new CompactionMethodMessageComponent(compact, 'Summary', markdown, 1), expanded);
const command = 'echo 表😀';
const element = { kind: 'document', hint: { id: 'shell.execution', version: '1.0.0' }, data: { commandLength: command.length, excludeFromContext: true }, markdown: `\`\`\`\`\n$ ${command}\n${Array.from({ length: 28 }, (_, i) => `Line ${i}\t\x1b[31mcolored\x1b[0m ${'表'.repeat(30)}`).join('\n')}\n\`\`\`\`` };
for (const [name, value] of Object.entries({ valid: element, invalid: { ...element, data: { ...element.data, commandLength: command.length - 1 } }, fence: { ...element, markdown: element.markdown + '\n' } })) {
  rows.push({ name: `shell/${name}/parse`, kind: 'shell-parse', input: { element: value }, expected: shellExecutionMessage(value) ?? null });
}
for (const [name, running, change] of [['running', true, {}], ['failed', false, { exitCode: 2, truncated: true, fullOutputPath: '/fixture/out.txt' }], ['cancelled', false, { cancelled: true, exitCode: 130 }]]) {
  const message = { ...shellExecutionMessage(element), ...change };
  render(`shell/${name}`, 'shell', { message, running }, theme => new ShellExecution(message, running, 1, () => theme), expanded);
}
const summary = '# Test\n\n- First\n- Second\n- Third\n- Fourth ' + '表'.repeat(240);
const notice = { deliveryId: 'message', parentSessionId: 'parent', executionId: 'fixture-execution', label: 'Worker 表', summary };
for (const [name, details] of Object.entries({ no: {}, error: { notice: { ...notice, summary: undefined, status: 'failed', error: { message: 'Example failed' } } }, success: { notice: { ...notice, status: 'completed' } }, timeout: { notice: { ...notice, status: 'timed_out' } }, cancel: { notice: { ...notice, status: 'cancelled' } }, many: { notices: ['cancelled', 'failed', 'completed', 'timed_out'].map(status => ({ ...notice, status })) } })) {
  const setups = [false, true].map(expanded => ({ input: { expanded }, update: component => { component.expanded = expanded; } }));
  render(`completion/${name}`, 'completion', { details, fallback: summary }, theme => ({ render(width) { return new SubagentCompletionComponent(completionNotices(details), summary, this.expanded, 1, theme).render(width); } }), setups);
}
for (const value of ['one. Two? Three! Four.', '\n\r', ' Mr. Smith visited Spain. Then left. ', '屏幕一。屏幕二？屏幕三！', '`````\n`text`', summary]) {
  rows.push({ name: 'text', kind: 'text', input: { value }, expected: {
    inline: inlineText(value), summary: summaryLines(value), message: messageText([text(value), { type: 'image' }, text('next')]),
    thinking: renderThinkingGroupMarkdown(value, { messageType: 'assistant-thinking' }),
  } });
}
const inspectorHistory = [{ content: [{ type: 'tool_call', id: 'one', name: 'read', arguments: { path: '/fixture' } }, { type: 'tool_call', id: 'two', name: 'list', arguments: {} },
  { type: 'tool_result', id: 'one', text: '\x1b[31mError\x1b[0m\n' + 'Long output 表\n'.repeat(26), details: { '900': 'numeric', '01': 'string' }, isError: true }] }];
const inspectorSnapshot = { tools: [{ id: 'three', name: 'unknown', state: 'interrupted', output: 'Example', truncated: true, details: { value: 1e30 } }] };
const inspected = inspectTools(inspectorHistory, inspectorSnapshot);
rows.push({ name: 'inspector/project', kind: 'inspect-project', input: { history: inspectorHistory, snapshot: inspectorSnapshot }, expected: inspected });
render('inspector/keys', 'inspector', { tools: inspected }, theme => new ToolInspector(() => inspected, () => theme, () => {}, () => {}), ['', '\x1b[6~', '\x1b[6~', '\x1b[B', '\x1b[B', '\x1b[A', '\x1b'].map(key => ({ input: { key }, update: component => { if (key) component.handleInput(key); } })));
render('inspector/empty', 'inspector', { tools: [] }, theme => new ToolInspector(() => [], () => theme, () => {}, () => {}));
for (const expanded of [false, true]) for (const quiet of [false, 'header', true]) {
  render(`startup/${expanded}/${quiet}`, 'startup', { version: FELAN_VERSION, expanded, quiet }, theme => ({ render(width) { return new Text(startupHeader(theme, keys, expanded, quiet), 1, 0).render(width); } }));
}
for (const [tool, variants] of Object.entries({
  apply_patch: [[{}, { isPartial: true }], [{}, { isError: true }], [{}, {}]], bash: [[{ command: 'echo 表', background: true }, {}], [{ command: 'tty', tty: true }, {}]],
  TaskCreate: [[{ title: 'Read one file' }, {}]], TaskUpdate: [[{ task_id: 'T-EXAMPL', status: 'completed' }, {}]], TaskList: [[{}, {}]], TaskGet: [[{ task_id: 'T-EXAMPL' }, {}]],
})) for (const [args, context] of variants) {
  render(`tool/${tool}`, 'tool', { tool, args, context }, theme => terminalToolPresentation(tool).renderCall(args, theme, context));
}
for (const [name, args] of Object.entries({
  codebase_memory: { command: 'trace_path', arguments: { name: 'function 表', file_pattern: 'test.rs' } },
  read_symbol: { name: 'theme', file_path: 'example.rs' },
  search_and_read_symbols: { query: 'hello\u200d'.repeat(35), file_pattern: 'example.rs' },
  search_code: { pattern: 'foo\x1b[31m bar', path_filter: 'src/' },
})) {
  const messages = [asst([{ type: 'toolCall', id: 'tool', name, arguments: args }]), {
    role: 'toolResult', toolCallId: 'tool', toolName: name, content: [text('Retained result.')], isError: false, timestamp: 124,
  }];
  const projection = { agentId: 'fixture', cwd: '/fixture', messages, pendingTools: [], settings: { ...options, toolMode: 'full' } };
  render(`transcript/legacy-tool/${name}`, 'transcript', { projection }, theme => {
    const transcript = new AgentTranscript(tui, keys, terminalToolPresentation, () => theme);
    transcript.showProjection(projection);
    return transcript;
  });
}
const titleInputs = [null, { title: '', cwd: '/fixture/other' }, { title: '\x1b[31mNamed\x1b[0m', cwd: '/fixture/other' }, { title: 'Named', cwd: '/fixture/other' }, { title: ' ', cwd: 'C:\\work\\bar\\' }, null];
const titles = [];
const syncTitle = createSessionTitleSync({ setTitle: title => titles.push(title) }, '/fixture/fallback');
for (const input of titleInputs) syncTitle(input ?? undefined);
rows.push({ name: 'titles', kind: 'titles', input: { titleInputs, fallback: '/fixture/fallback' }, expected: titles });

const traversed = new Set();
const hints = new Map();
const projectionCases = new Map();
const memoryElements = new Map();
let frames = 0;
for (const track of readdirSync(references).filter(name => /^reference(?:-|$)/.test(name)).sort()) for (const scenario of readdirSync(new URL(`${track}/`, references)).sort()) {
  const file = new URL(`${track}/${scenario}/server-frames.jsonl`, references);
  if (!existsSync(file)) continue;
  const states = new Map();
  for (const line of readFileSync(file, 'utf8').trim().split('\n')) {
    if (!line) continue;
    const { frame, connection } = JSON.parse(line);
    let action, session;
    if (frame.result?.snapshot) {
      const snapshot = protocol.parseOperationResult('attach', frame.result).snapshot;
      session = snapshot.session;
      action = { type: 'snapshot', snapshot };
    } else if (frame.session && (frame.rev || frame.stream)) {
      session = frame.session;
      action = { type: 'update', update: protocol.parseServerEnvelope(frame) };
    } else continue;
    const key = `${connection}:${session}`;
    const previous = states.get(key);
    if (!previous && action.type !== 'snapshot') continue;
    const state = reduceSession(previous ?? createSessionState(session), action);
    states.set(key, state);
    frames++;
    if (!state.snapshot) continue;
    traversed.add(`${track}/${scenario}`);
    const snapshot = state.snapshot;
    for (const item of snapshot.presentation) if (item.hint) {
      const name = `${item.kind}/${item.hint.id}/${item.hint.version}`;
      if (!hints.has(name)) hints.set(name, { name, hint: { id: item.hint.id, version: item.hint.version } });
      if (item.hint.id === 'felan.memory-history' && !memoryElements.has(item.kind)) memoryElements.set(item.kind, item);
    }
    for (const item of snapshot.interactions) if (item.request.kind === 'form' && item.request.form.hint) {
      const hint = item.request.form.hint;
      hints.set(`form/${hint.id}/${hint.version}`, { name: `form/${hint.id}/${hint.version}`, hint: { id: hint.id, version: hint.version } });
    }
    const history = snapshot.history.entries;
    const projected = { session, cwd: snapshot.cwd, tools: snapshot.tools, history: { entries: history }, activeStreams: snapshot.activeStreams,
      presentation: snapshot.presentation.filter(item => item.hint?.id === 'shell.execution' || item.kind === 'message_display') };
    const match = [];
    for (const message of history) {
      if (message.role === 'custom') match.push(message.customType);
      const stop = message.details?.felanMessageDisplay?.stopReason;
      if (stop && ['aborted', 'error', 'length'].includes(stop)) match.push(stop);
    }
    if (projected.presentation.some(item => item.hint?.id === 'shell.execution')) match.push('running-shell');
    if (snapshot.activeStreams.length) match.push('streaming');
    if (snapshot.tools.some(tool => tool.state === 'running')) match.push('running-tool');
    if (snapshot.tools.some(tool => tool.state === 'failed')) match.push('failed-tool');
    for (const category of match) if (category && !projectionCases.has(category)) projectionCases.set(category, { name: `${track}/${scenario}/${category}`, snapshot: projected, history });
  }
  if (['s01', 's02', 'compact-manual', 'execution-steer', 'shell-execution', 'remote-prompt'].includes(scenario)) {
    const state = [...states.values()].find(state => state.snapshot?.history.entries.length > 1);
    if (state) {
      const snapshot = state.snapshot;
      projectionCases.set(`${track}/${scenario}`, { name: `${track}/${scenario}/final`, snapshot: { session: snapshot.session, cwd: snapshot.cwd,
        tools: snapshot.tools, history: { entries: snapshot.history.entries }, activeStreams: snapshot.activeStreams, presentation: snapshot.presentation.filter(item => item.hint?.id === 'shell.execution' || item.kind === 'message_display') },
        history: snapshot.history.entries });
      if (snapshot.presentation.some(item => item.hint?.id === 'felan.powerline')) {
        const presentation = snapshot.presentation;
        rows.push({ name: `${track}/${scenario}/powerline`, kind: 'powerline', input: { presentation, processes: snapshot.processes },
          expected: { data: powerlineViewData(presentation) ?? null, processes: processStatus(snapshot.processes) ?? null } });
      }
    }
  }
}
const notes = [{ text: 'Example warning', level: 'warning' }, { text: 'Example error', level: 'error', after: 'removed' }];
const seen = new Set();
for (const [category, { name, snapshot, history }] of projectionCases) {
  const id = JSON.stringify([snapshot.session, history, snapshot.tools, snapshot.activeStreams]);
  if (seen.has(id)) continue;
  seen.add(id);
  const promptEchoes = [{ text: 'Unconfirmed echo', timestamp: 100 }];
  const projection = projectTuiTranscript(snapshot, history, options, notes, promptEchoes);
  rows.push({ name, kind: 'projection', input: { snapshot, notes, promptEchoes, settings: options }, expected: projection });
  if (['streaming', 'running-shell', 'felan.compaction.v1', 'failed-tool'].includes(category) || name.endsWith('/final')) {
    render(name, 'transcript', { projection }, theme => {
      const transcript = new AgentTranscript(tui, keys, terminalToolPresentation, () => theme);
      transcript.showProjection(projection);
      return transcript;
    }, [false, true].map(expanded => ({ input: { expanded }, update: component => { if (component.toolsExpanded !== expanded) component.handleInput('\x0f'); } })));
  }
}
rows.push({ name: 'notes', kind: 'notes', input: { notes }, expected: notes.map(transcriptNoteText) });
const context = { kind: 'document', id: 'context', revision: 1, title: 'Context usage', markdown: '# Context details\n\n- One\n- Two\n- Three', actions: [{ id: 'close', outcome: 'cancel', target: 'element' }] };
for (const mode of modes) {
  setCapabilities({ trueColor: mode === 'truecolor', hyperlinks: false, images: null });
  const themes = bundledClientThemes();
  for (const name of themeNames) {
    const theme = themes.get(name);
    let expected;
    const ui = { custom(factory) {
      const component = factory(tui, theme, keys, () => {});
      expected = widths.map(width => component.render(width));
    } };
    await presentContextDocument(context, ui, new AbortController().signal);
    rows.push({ name: `context/${mode}/${name}`, kind: 'context', input: { context, mode, theme: name }, expected });
  }
}
const fusionView = { kind: 'view', id: 'models', revision: 1, title: 'Choose a model', fallback: 'Models available for this session.',
  fields: [{ id: 'model', label: 'Model', valueKind: 'text' }], items: [{ id: 'example', values: { model: 'Example 表' }, fallback: 'Example model' }],
  actions: [{ id: 'inspect', label: 'Inspect', outcome: 'submit', target: 'item' }, { id: 'cancel', label: 'Cancel', outcome: 'cancel', target: 'element' }] };
const fusionDocument = { kind: 'document', id: 'review', revision: 1, title: 'Review model', fallback: 'Review model details.', markdown: '## Example\n\n- Detail 表.\n- More information.',
  actions: [{ id: 'close', label: 'Close', outcome: 'cancel', target: 'element' }] };
for (const [kind, element, present] of [
  ['fusion-view', fusionView, presentFusionPickerView], ['fusion-document', fusionDocument, presentFusionReviewDocument],
  ...[...memoryElements.values()].map(element => ['memory-view', element, presentMemoryHistory]),
]) {
  for (const mode of modes) {
    setCapabilities({ trueColor: mode === 'truecolor', hyperlinks: false, images: null });
    const themes = bundledClientThemes();
    for (const name of themeNames) {
      const theme = themes.get(name);
      let expected;
      const ui = { custom(factory) {
        const component = factory(tui, theme, keys, () => {});
        expected = widths.map(width => component.render(width));
      } };
      await present(element, ui, new AbortController().signal);
      rows.push({ name: `${kind}/${mode}/${name}`, kind, input: { element, mode, theme: name }, expected });
    }
  }
}
writeFileSync(new URL('keybindings.json', here), JSON.stringify(bindings) + '\n');
writeFileSync(new URL('transcript.jsonl', here), rows.map(row => JSON.stringify(row)).join('\n') + '\n');
writeFileSync(new URL('hints.jsonl', here), [...hints.values()].map(row => JSON.stringify(row)).join('\n') + '\n');
writeFileSync(new URL('presentation-cli-options.json', here), JSON.stringify(presentationCliOptions) + '\n');
console.log(`Read ${frames} frames in ${traversed.size} scenarios with attached sessions. Recorded ${rows.length} transcript and component cases, ${hints.size} hint shapes, and ${rows.reduce((n, row) => n + (row.table?.reduce((m, config) => m + config.steps.length * widths.length, 0) ?? 0), 0)} width-specific renders.`);

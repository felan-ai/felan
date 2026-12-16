import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';

const here = new URL('./', import.meta.url);
const dist = new URL('../../../original/apps/felan/dist/', here);
const references = new URL('../../../migration/session-cases/', here);
const pi = new URL('../node_modules/@earendil-works/pi-tui/dist/index.js', dist);
const { setCapabilities } = await import(pi);
const { getLocalToolDisplayMode } = await import(new URL('tool-activity/mode.js', dist));
const { ToolActivityState } = await import(new URL('tool-activity/state.js', dist));
const { createToolActivityDisplayDefinition, toolCallLabel, toolGroupSummary } = await import(new URL('tool-activity/presentation.js', dist));
const { bundledClientThemes } = await import(new URL('tui/theme.js', dist));
const { createSessionState, reduceSession } = await import(new URL('client/reducer.js', dist));
const { projectedNativeMessage, projectedStreamingMessage } = await import(new URL('client/message-display.js', dist));
const protocol = await import(new URL('../../../original/packages/session-protocol/dist/index.js', here));

const keys = ['id', 'name', 'args', 'status', 'isPartial', 'isError', 'startedAt', 'completedAt', 'result', 'relatedCommand'];
function probe(state) {
  const calls = state.calls();
  return {
    calls: calls.map(call => Object.fromEntries(keys.map(key => [key, call[key]]))),
    groups: state.groups(),
    placements: calls.map(call => [call.id, state.placement(call.id) ?? null]),
  };
}

const states = [];
const renders = new Map();
const now = 1766784000000;
function makeFixture(name, mode = 'grouped', hint = true, cwd = '/fixture') {
  const state = new ToolActivityState(mode, hint);
  let listener;
  const manager = { getCwd: () => cwd, getBranch: () => [], buildContextEntries: () => [] };
  const session = { sessionManager: manager, state: { pendingToolCalls: new Set() }, subscribe(callback) { listener = callback; return () => { listener = undefined; }; } };
  state.attach(session);
  let i = 0;
  const fixtures = new Map();
  function record(action, options = {}) {
    const { render = true } = options;
    if (action.now !== undefined) clock = action.now;
    switch (action.kind) {
      case 'event': listener(action.event); break;
      case 'renderer': state.observeRendererCall(action.id, action.name, action.args); break;
      case 'snapshot': state.showSnapshot(action.messages, cwd, unpack(action.live)); break;
      case 'extend': action.extended = state.extendSnapshot(action.messages, unpack(action.live)); break;
      case 'tool': state.projectTool(action.id, action.state, action.output); break;
      case 'rebuild':
        manager.getBranch = () => action.branch.map(message => ({ type: 'message', message }));
        manager.buildContextEntries = () => action.context.map(message => ({ type: 'message', message }));
        session.state = { streamingMessage: action.live?.streaming, pendingToolCalls: new Set(action.live?.pending ?? []) };
        state.rebuild(); break;
      case 'mode': state.setMode(action.mode); break;
    }
    const expected = probe(state);
    const ref = JSON.stringify(expected);
    if (!fixtures.has(ref)) fixtures.set(ref, fixtures.size);
    steps.push({ ...action, fixtureIndex: fixtures.get(ref) });
    if (render) {
      for (const group of state.groups()) {
        const calls = group.callIds.map(id => state.call(id));
        const signature = JSON.stringify([hint, group.standalone, calls.map(({ name, args, isError, status, result, relatedCommand, startedAt, completedAt }) => (
          [name, args, isError, status, result, relatedCommand, startedAt, completedAt]
        ))]);
        if (!renders.has(signature)) {
          const context = { toolCallId: group.id, invalidate() {} };
          const labels = calls.map(toolCallLabel);
          const summary = toolGroupSummary(calls);
          renders.set(signature, { name: `${name}/${i}/${group.id}`, fixture: name, step: i, group: group.id, labels, summary,
            table: renderGroup(calls, context, hint, cwd) });
        }
      }
    }
    i++;
  }
  const steps = [];
  return { record, finish: () => states.push({ name, mode, hint, cwd, steps, fixtures: [...fixtures.keys()].map(JSON.parse) }) };
}

function unpack(live) {
  return live && { streaming: live.streaming, trailingMessages: live.trailing, pendingToolCalls: new Set(live.pending) };
}

const configs = [];
for (const mode of ['256color', 'truecolor']) {
  setCapabilities({ trueColor: mode === 'truecolor', hyperlinks: false });
  for (const [name, theme] of bundledClientThemes()) {
    if (name.startsWith('felan-')) configs.push({ mode, name, theme });
  }
}
function renderGroup(calls, context, hint, cwd) {
  const state = new ToolActivityState('grouped', hint);
  const placements = new Map();
  calls.forEach((call, index) => {
    const id = call.id;
    placements.set(id, { groupId: context.toolCallId, anchor: index === 0 });
  });
  const group = { id: context.toolCallId, callIds: calls.map(call => call.id) };
  const facade = {
    ...state, group: id => id === group.id ? group : undefined,
    call: id => calls.find(call => call.id === id), placement: id => placements.get(id),
    observeRendererCall() {}, registerRenderer() {}, inspectorHintEnabled: hint, cwd,
  };
  const definition = createToolActivityDisplayDefinition(facade, calls[0].name, {});
  return configs.map(({ name, mode, theme }) => ({ name, mode, states: [false, true].map(expanded => {
    const component = definition.renderCall(calls[0].args, theme, { ...context, expanded, outputPad: 1 });
    return [40, 80, 120].map(width => component.render(width));
  }) }));
}

const toolCall = (id, name, args) => ({ type: 'toolCall', id, name, arguments: args });
const assistant = (content, at = now, rest) => ({ role: 'assistant', timestamp: at, content, ...rest });
const text = text => ({ type: 'text', text });
const result = (id, name, content, details, isError = false, timestamp = now + 1450) => ({ role: 'toolResult', timestamp, content, details, isError, toolCallId: id, toolName: name });
const start = message => ({ type: 'message_start', message });
const update = message => ({ type: 'message_update', message });
const end = message => ({ type: 'message_end', message });
let clock = now;
Date.now = () => clock;
function recordEvents(fixture, events) { for (const event of events) fixture.record({ kind: 'event', event, now: clock += 51 }); }

const common = {
  read: { path: '/fixture/表'.repeat(44) }, read_file: { file_path: '.agents/skills/design/references/colors.md' },
  grep: { pattern: 'ab\x1b[31mc\x1b[0m\tdef', path: '\\foo\\.memory\\index.md' }, find: { pattern: '**/SKILL.md' }, ls: { path: '/fixture' },
  apply_patch: { input: '*** Begin Patch\n*** Update File: path/one\n*** Move to: path/two\n*** Delete File: path/one\n*** End Patch' },
  view_image: { path: 'example.png' }, edit: { path: 'doc.md' }, write: { file_path: 'doc.md' },
  bash: { cmd: 'cat .memory/index.md', background: true }, 'mcp__codex__exec_command': { command: 'printf "example"' },
  exec_command: { cmd: 'head -n 2 .agents/skills/design/SKILL.md' }, write_stdin: { chars: 'foo', session_id: 500 },
  list_background_bash: { status: 'running' }, read_background_bash: { id: 'bg' }, wait_background_bash: { id: 'bg' },
  stop_background_bash: { id: 'bg' }, write_background_bash: { id: 'bg' }, web_search: { queries: ['a query'] },
  fetch_content: { url: 'https://example.test' }, agent: { description: 'Read one file', subagent_type: 'explore' },
  list_subagents: { include_descendants: true }, get_subagent_result: { agent_id: 'sample' },
  steer_subagent: { agent_id: 'sample' }, cancel_subagent: { agent_id: 'sample' }, taskcreate: { title: 'Read the book' },
  taskupdate: { task_id: 'T-EXAMPL' }, tasklist: { view: 'current' }, taskget: { task_id: 'T-EXAMPL' },
  browser: { operation: 'skill', skill: 'core', full: true }, browser_authorize: { reason: 'Read the test page' },
  codebase_memory: { command: 'query_graph', arguments: { query: 'example' } }, exit_plan_mode: {},
  ask_user: { description: 'Pick something' }, 'custom.write_tool': { id: 21 }, 'unknown.tool': { query: 'x' },
};
const tools = Object.entries(common).concat(['status', 'reconnect', 'list', 'search', 'describe', 'call', 'authenticate', 'logout', 'other'].map(action => ['mcp', { action, server: 'fixture', query: 'test', tool: 'lookup' }]),
  [['write_stdin', { session_id: '500' }], ['browser', { operation: 'run', args: ['get', 'title'] }],
    ['bash', { cmd: 'printf "%s" start; cat .memory/index.md 2> /dev/null' }],
    ['bash', { cmd: 'sed -n "1,3p" .agents/skills/design/SKILL.md' }],
    ['bash', { cmd: 'cat .memory/index.md | grep example other.txt' }], ['bash', { cmd: 'sed -i p .memory/index.md' }],
    ['bash', { cmd: 'cat "$(echo .memory/index.md)"' }], ['bash', { cmd: 'find .memory -delete' }], ['bash', { cmd: 'cat .agents/skills/../other/SKILL.md' }],
    ['read_symbol', { name: 'theme', file_path: 'example.rs' }],
    ['search_and_read_symbols', { query: 'theme', file_pattern: 'example.rs' }],
    ['search_code', { pattern: 'theme', path_filter: 'src/' }]]);
for (const [i, [name, args]] of tools.entries()) {
  const fixture = makeFixture(`tool/${i}/${name}`);
  const id = 'tool';
  const details = name === 'taskupdate' ? { task: { title: 'Task title from result' } } : name === 'exit_plan_mode' ? { decision: 'approved' } : undefined;
  const content = name === 'view_image' ? [{ type: 'image', data: 'c2FtcGxl', mimeType: 'image/png' }]
    : [text('first\x1b[31m red\x1b[0m\rsecond\tTab\r\nthird\nfourth\nlast ' + '表'.repeat(121))];
  const call = assistant([toolCall(id, name, args)]);
  recordEvents(fixture, [start(assistant([])), update(call), { type: 'tool_execution_start', toolCallId: id, toolName: name, args },
    { type: 'tool_execution_update', toolCallId: id, toolName: name, args, partialResult: { content: [text('Progress')] } },
    { type: 'tool_execution_end', toolCallId: id, toolName: name, result: { content, details }, isError: false }, end(call)]);
  fixture.finish();
}

const lifecycle = makeFixture('live-branch-and-boundaries');
const branchTool = toolCall('old', 'exec_command', { cmd: 'echo example' });
const branchResult = result('old', 'exec_command', [text('exec_command aborted; process continues as session 41')]);
const branchNext = assistant([toolCall('new', 'write_stdin', { session_id: 41 })]);
lifecycle.record({ kind: 'rebuild', branch: [assistant([branchTool]), branchResult], context: [branchNext], live: { pending: ['new'] }, now });
recordEvents(lifecycle, [{ type: 'entry_appended', entry: { type: 'custom' } }, { type: 'agent_end' }, { type: 'auto_retry_start' },
  start(assistant([toolCall('newer', 'read', { path: '/fixture' })])), end(assistant([toolCall('newer', 'read', { path: '/fixture' })], now, { stopReason: 'error' }))]);
lifecycle.finish();
const sequence = makeFixture('projection-links-and-groups', 'grouped', false);
const one = toolCall('start', 'exec_command', { cmd: 'cat /fixture/file' });
const two = toolCall('write', 'write_stdin', { session_id: 11 });
const three = toolCall('read', 'read_background_bash', { id: 'bg' });
const four = toolCall('question', 'ask_user', {});
const five = toolCall('image', 'read', { path: 'file' });
const six = toolCall('unretained', 'ls', {});
const history = [assistant([one]), result('start', 'exec_command', [text('Process running with session ID 11\nOutput:\nhello')]),
  assistant([two, four, five]), result('image', 'read', [{ type: 'image', mimeType: 'image/png', data: 'c2FtcGxl' }]),
  { role: 'user', content: [text('next')] }, assistant([three]), result('read', 'read_background_bash', [text('done')], { job: { meta: { id: 'bg', command: 'echo hello' } } })];
sequence.record({ kind: 'snapshot', messages: history, live: { pending: ['question'] }, now });
sequence.record({ kind: 'tool', id: 'question', state: 'failed', output: 'failed' });
sequence.record({ kind: 'extend', messages: [assistant([six])], live: { pending: ['unretained'] }, now });
sequence.record({ kind: 'renderer', id: 'synthetic', name: 'write', args: {}, now });
sequence.record({ kind: 'extend', messages: [], live: { pending: [] }, now });
sequence.record({ kind: 'snapshot', messages: [...history, assistant([six], now, { stopReason: 'aborted' })], now });
sequence.record({ kind: 'snapshot', messages: [assistant([six], now, { stopReason: 'error', errorMessage: 'Example failure' })], now });
sequence.record({ kind: 'mode', mode: 'full' });
sequence.record({ kind: 'snapshot', messages: [assistant([six])], now });
sequence.record({ kind: 'tool', id: 'unknown', state: 'completed', output: 'unknown' });
sequence.finish();

let frameCount = 0;
let sourceCount = 0;
const scenarios = readdirSync(references).filter(name => /^reference(?:-|$)/.test(name)).sort();
for (const track of scenarios) {
  for (const scenario of readdirSync(new URL(`${track}/`, references)).sort()) {
    const source = new URL(`${track}/${scenario}/server-frames.jsonl`, references);
    if (!existsSync(source)) continue;
    sourceCount++;
    const active = new Map();
    for (const line of readFileSync(source, 'utf8').trim().split('\n')) {
      if (!line) continue;
      const { connection, frame } = JSON.parse(line);
      if (frame.result?.snapshot) {
        const snapshot = protocol.parseOperationResult('attach', frame.result).snapshot;
        const name = `${track}/${scenario}/${connection}/${snapshot.session}`;
        const entry = active.get(name) ?? { reducer: createSessionState(snapshot.session), actions: [] };
        active.set(name, entry);
        entry.actions.push({ type: 'snapshot', snapshot });
      } else if (frame.session && (frame.rev || frame.stream)) {
        active.get(`${track}/${scenario}/${connection}/${frame.session}`)?.actions.push({ type: 'update', update: protocol.parseServerEnvelope(frame) });
      }
    }
    for (const [name, entry] of active) {
      let previous;
      let fixture;
      for (const action of entry.actions) {
        entry.reducer = reduceSession(entry.reducer, action);
        frameCount++;
        const snapshot = entry.reducer.snapshot;
        if (!snapshot) { fixture?.record({ kind: 'unchanged' }, { render: false }); continue; }
        const messages = snapshot.history.entries.map(projectedNativeMessage).filter(Boolean);
        const streaming = projectedStreamingMessage(snapshot);
        fixture ??= makeFixture(name, 'grouped', false, snapshot.cwd);
        const pending = snapshot.tools.filter(tool => tool.state === 'running').map(tool => tool.id);
        const replay = { messages, live: { streaming, pending } };
        const key = JSON.stringify(replay);
        const completed = new Set(messages.filter(message => message.role === 'toolResult').map(message => message.toolCallId));
        const tools = snapshot.tools.filter(tool => !completed.has(tool.id));
        const changed = key !== previous?.key;
        const changedTools = changed ? tools : tools.filter(tool => JSON.stringify(tool) !== previous.tools.get(tool.id));
        if (changed) fixture.record({ kind: 'snapshot', ...replay, now });
        for (const tool of changedTools) fixture.record({ kind: 'tool', id: tool.id, state: tool.state, output: `${tool.output}${tool.truncated ? '\n[Tool output truncated]' : ''}` });
        if (!changed && changedTools.length === 0) fixture.record({ kind: 'unchanged' }, { render: false });
        previous = { key, tools: new Map(tools.map(tool => [tool.id, JSON.stringify(tool)])) };
      }
      fixture?.finish();
    }
  }
}
const modeCases = [{}, { felanTui: {} }, { felanTui: { toolDisplay: 'grouped' } }, { felanTui: { toolDisplay: 'full' } },
  { felanTui: { toolDisplay: 'other' } }, { felanTui: null }, { felanTui: { toolDisplay: null } }, [], null].map(settings => {
  try { return { settings, result: getLocalToolDisplayMode({ getGlobalSettings: () => settings }) }; }
  catch (error) { return { settings, error: error.message }; }
});
function file(name, rows) { writeFileSync(new URL(`${name}.jsonl`, here), rows.map(row => JSON.stringify(row)).join('\n') + '\n'); }
file('activity-state', states);
file('activity-render', [...renders.values()]);
file('activity-mode', modeCases);
console.log(`Read ${frameCount} attach and update frames from ${sourceCount} scenarios. Recorded ${states.reduce((n, fixture) => n + fixture.steps.length, 0)} state steps, ${renders.size * 24} rendered outputs, and ${modeCases.length} mode cases.`);

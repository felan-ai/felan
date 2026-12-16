import { createRequire } from 'node:module';
import { existsSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4');
if (!process.env.HOME?.startsWith('/tmp/') || !process.env.FELAN_AGENT_DIR?.startsWith('/tmp/')) {
  throw new Error('Run with a temporary home and agent directory. See README.md.');
}

const here = new URL('./', import.meta.url);
const dist = new URL('../../../original/apps/felan/dist/', here);
const pi = new URL('../node_modules/@earendil-works/pi-coding-agent/dist/index.js', dist);
const requirePi = createRequire(pathToFileURL(realpathSync(pi)));
(await import(pathToFileURL(requirePi.resolve('chalk')))).default.level = 1;
const { setThemeInstance } = await import(new URL('modes/interactive/theme/theme.js', pi));
const { setCapabilities, setKeybindings } = await import(new URL('../node_modules/@earendil-works/pi-tui/dist/index.js', dist));
const { TuiAltScreen } = await import(new URL('../node_modules/@earendil-works/pi-tui/dist/tui-alt-screen.js', dist));
const load = path => import(new URL(`${path}.js`, dist));
const { AgentNavigator, AgentRailEditor, AGENT_NAVIGATOR_OVERLAY_OPTIONS } = await load('subagents/agent-navigator');
const { createClientKeybindings } = await load('tui/keybindings');
const { bundledClientThemes, clientSelectListTheme } = await load('tui/theme');
const { terminalToolPresentation } = await load('tui/tool-presentation');
const { createSessionState, reduceSession } = await load('client/reducer');
const { projectTuiTranscript } = await load('tui/transcript');
const protocol = await import(new URL('../../../original/packages/session-protocol/dist/index.js', here));

const epoch = Date.parse('2026-12-02T23:46:50.250Z');
const originalNow = Date.now;
const performanceNow = Object.getOwnPropertyDescriptor(performance, 'now');
const settings = { hideThinking: false, showImages: false, imageWidthCells: 60, outputPad: 1, toolMode: 'grouped', mermaid: 'off' };
const key = (data) => ['key', data];
const down = key('\x1b[B'), up = key('\x1b[A'), pgup = key('\x1b[5~'), pgdown = key('\x1b[6~');
const home = key('\x1b[H'), end = key('\x1b[F'), enter = key('\r'), tab = key('\t'), esc = key('\x1b');
const wheelUp = key('\x1b[<64;5;4M'), wheelDown = key('\x1b[<65;5;4M');
const draw = ['draw'];
const row = (id, state, extra = {}) => ({
  id, parent: 'root', label: id, description: 'Read the outline and summarize the notes.', state,
  createdAt: '2026-12-02T23:46:50.000Z',
  ...(state === 'queued' ? {} : { startedAt: '2026-12-02T23:46:50.000Z' }),
  ...(state === 'queued' || state === 'running' ? {} : { completedAt: '2026-12-02T23:46:50.150Z' }),
  ...extra,
});
const cost = cost => ({ input: 456, output: 789, cacheRead: 123, cacheWrite: 0, cacheWrite1h: 0, cost });
const running = row('Worker', 'running', { model: { provider: 'fixture', id: 'large' }, usage: cost(0.0625) });
const assistant = (content, extra = {}) => ({ role: 'assistant', timestamp: 125, content, ...extra });
const thought = thinking => ({ type: 'thinking', thinking });
const text = text => ({ type: 'text', text });
const projection = (id, messages, extra = {}) => ({ agentId: id, cwd: '/fixture', settings, messages, pendingTools: [], ...extra });
const project = (id, value, status) => ['transcript', id, value, status ?? null];
const runningProjection = projection(running.id, [], {
  streaming: assistant([thought('Check the facts.'), text('Working. **One**')]),
});
const tall = projection(running.id, [assistant([thought('Find what is still pending.'), text(
  Array.from({ length: 45 }, (_, i) => `Line ${i + 1} with **content** and 表.\n\n`).join(''),
)], { timestamp: 124 })]);
const nested = [
  row('Finished', 'completed', { result: { text: '\x1b[32mFinished summary.\x1b[39m\n\n' + 'Long result text. '.repeat(21), truncated: false }, usage: cost(0) }),
  row('Queued', 'queued', { parent: 'Finished', description: '\n\x1b[1m  Long description 表 '.repeat(20) }),
  row('Grandchild', 'running', { parent: 'Queued', usage: cost(0.0015) }),
  row('Leaf', 'failed', { parent: 'Grandchild', result: { text: '', error: 'Could not open the fixture.', truncated: false } }),
  row('Cancelled', 'cancelled'),
  row('A long running label with more words than fit in a narrow prompt field', 'running'),
  row('Missing label', 'queued', { label: undefined, createdAt: 'invalid' }),
  row('Last', 'completed'),
];
const scripts = [
  { name: 'empty', records: [], steps: [draw, down, up, enter, key('x'), ['status', 'Connection limited.'], key('q')] },
  { name: 'catalog-order-three-levels', records: nested, steps: [draw, key('x'), ['reply', 'Cannot stop yet.\nExtra details.'], up, key('x'), down, enter, key('a'), tab, key('j'), key('s'), key('k'), key('j'),
    ['activity', 'Grandchild', '\n\x1b[33m  using read, list…\x1b[39m\t'], down, down, down, enter, esc] },
  { name: 'queued-cancel', records: [nested[1]], steps: [draw, enter, key('s'), key('x'), ['records', [row('Queued', 'cancelled')]], ['reply', null], key('x'), esc] },
  { name: 'steer-and-live-deltas', records: [running], steps: [draw, project(running.id, projection(running.id, [])),
    ['activity', running.id, 'thinking…'], project(running.id, runningProjection), key('\x14'), key('\x0f'), tab,
    key('  sample '), key('\x1b[D'), key('\x7f'), enter, key('!'), enter,
    project(running.id, projection(running.id, [], { streaming: assistant([thought('Check the facts.'), text('Working. **One** more line.')]) })),
    ['reply', null], enter, ['reply', 'Could not send.\nDetails remain in the caller.'],
    ['size', null, 6], ['size', null, 16], enter, key('q'), key('\x03')] },
  { name: 'scroll-and-follow', records: [running], steps: [draw, project(running.id, tall), pgup, wheelUp, wheelDown, home, pgdown,
    project(running.id, { ...tall, streaming: runningProjection.streaming }), end, pgdown, pgup, ['size', 40, 8], home, ['size', null, 4], pgdown,
    ['size', null, 16], end, key('q')] },
  { name: 'scroll-and-follow-shared-timestamp', records: [running], steps: [draw,
    project(running.id, { ...tall, messages: [assistant(tall.messages[0].content)] }),
    home, pgdown, project(running.id, { ...tall, messages: [assistant(tall.messages[0].content)], streaming: runningProjection.streaming }), end, esc] },
  { name: 'selected-removed', initial: 'Grandchild', records: nested, steps: [draw, enter, key('draft'),
    ['records', nested.filter(row => row.id !== 'Grandchild')],
    ['records', [running]], ['records', []], ['records', nested.slice(0, 3)], esc] },
  { name: 'transcript-status', records: [running], steps: [draw, ['status', 'Connecting…'], project(running.id, null, 'Loading transcript\nSecond line'),
    ['status', null], project(running.id, projection('other', [])), project(running.id, runningProjection), ['time', 1250], esc] },
  { name: 'tool-results', records: [running], steps: [draw,
    project(running.id, projection(running.id, [], { streaming: assistant([{ type: 'toolCall', id: 't1', name: 'read', arguments: { path: '/fixture/notes.txt' } }]), pendingTools: ['t1'], tools: [{ id: 't1', state: 'running', output: '', truncated: false }] })),
    key('\x0f'), key('\x14'), ['activity', running.id, 'using read…'],
    project(running.id, projection(running.id, [assistant([{ type: 'toolCall', id: 't1', name: 'read', arguments: { path: '/fixture/notes.txt' } }]),
      { role: 'toolResult', timestamp: 130, toolCallId: 't1', toolName: 'read', content: [text('Example result.')], isError: false }])), key('\x0f'), esc] },
  ...['completed', 'failed', 'cancelled'].map(state => ({ name: `while-selected/${state}`, records: [running],
    steps: [draw, project(running.id, runningProjection), enter, key('draft'),
      ['records', [{ ...running, state, completedAt: '2026-12-02T23:46:52.800Z', result: { text: 'Final result.', truncated: false } }]],
      project(running.id, null), enter, key('x'), key('q')] })),
  ...[true, false].map(inEditor => ({ name: `editor/${inEditor ? 'inline' : 'separate'}`, kind: 'rail', inEditor, records: [nested[0], nested[1], nested[2], running],
    steps: [draw, ['text', 'first\nsecond'], home, up, down, down, down, enter, up, up, down, esc, down,
      key('z'), down, ['records', [nested[2], nested[1]]], down, enter,
      ['records', [nested[0]]], down, enter, ['records', nested], ['time', 61_000], down, ['size', null, 5], enter] })),
];

const references = new URL('../../../migration/session-cases/', here);
for (const track of readdirSync(references).filter(name => /^reference(?:-|$)/.test(name)).sort()) {
  for (const name of readdirSync(new URL(`${track}/`, references)).filter(name => /^executions?-/u.test(name)).sort()) {
    const source = new URL(`${track}/${name}/server-frames.jsonl`, references);
    if (!existsSync(source)) continue;
    const frames = readFileSync(source, 'utf8').trim().split('\n').map(line => JSON.parse(line));
    if (!frames.some(({ frame }) => frame.result?.items?.length || frame.change?.type === 'executions.changed')) continue;
    const steps = [draw];
    const sessions = new Map(), previous = new Map(), records = new Map();
    let lastCatalog = '';
    const putCatalog = () => {
      const catalog = Array.from(records.values());
      const current = JSON.stringify(catalog);
      if (current !== lastCatalog) { steps.push(['records', catalog]); lastCatalog = current; }
    };
    for (const { frame, connection } of frames) {
      const response = frame.result;
      if (Array.isArray(response?.items)) {
        records.clear();
        for (const row of response.items) records.set(row.id, row);
        putCatalog();
      } else if (response?.id && response?.session?.id && response?.state && records.has(response.id)) {
        records.set(response.id, response); putCatalog();
      }
      let action, session;
      if (response?.snapshot) {
        const snapshot = protocol.parseOperationResult('attach', response).snapshot;
        session = snapshot.session;
        action = { type: 'snapshot', snapshot };
      } else if (frame.session && (frame.rev || frame.stream)) {
        session = frame.session;
        action = { type: 'update', update: protocol.parseServerEnvelope(frame) };
      } else continue;
      const id = `${connection}:${session}`;
      if (action.type !== 'snapshot' && !sessions.has(id)) continue;
      const state = reduceSession(sessions.get(id) ?? createSessionState(session), action);
      sessions.set(id, state);
      const row = Array.from(records.values()).find(row => row.session?.id === session);
      if (!row || !state.snapshot) continue;
      const { snapshot } = state;
      const tools = snapshot.tools.filter(tool => tool.state === 'running');
      const activity = tools.length ? `using ${tools.map(tool => tool.name).join(', ')}…`
        : snapshot.activeStreams.filter(stream => stream.kind === 'assistant').map(stream => stream.text).join('').split(/\r?\n/u).find(line => line.trim()) ?? 'thinking…';
      const value = { ...projectTuiTranscript(snapshot, snapshot.history.entries, settings, [], []), agentId: row.id };
      const serialized = JSON.stringify([activity, value]);
      if (previous.get(id) !== serialized) {
        steps.push(['activity', row.id, activity], project(row.id, value));
        previous.set(id, serialized);
      }
    }
    scripts.push({ name: `${track}/${name}`, records: [], steps: [...steps, down, up, esc] });
  }
}

async function run(script, themeName, width) {
  const writes = [], events = [], listeners = new Set(), replies = [];
  const keys = createClientKeybindings();
  setKeybindings(keys);
  setCapabilities({ images: null, hyperlinks: false, trueColor: false });
  const theme = bundledClientThemes().get(themeName);
  setThemeInstance(theme);
  const terminal = {
    columns: width, rows: 16,
    start(input, resize) { this.input = input; this.resize = resize; }, stop() {},
    write(text) { writes.push(text); },
    hideCursor() { this.write('\x1b[?25l'); }, showCursor() { this.write('\x1b[?25h'); },
  };
  let now = epoch, closed = false, disposed = false, status, view, handle;
  let records = new Map(script.records.map(row => [row.id, row]));
  const metadata = new Map();
  const hostRow = id => records.has(id) ? { ...records.get(id), ...metadata.get(id) } : undefined;
  const publish = () => { for (const listener of listeners) listener(); };
  const control = (kind, id, value) => {
    events.push([kind, id, value]);
    return new Promise(resolve => replies.push(error => resolve(error ? { ok: false, error: { message: error } } : { ok: true, value: hostRow(id) })));
  };
  const host = { listLocalSubagents: () => Array.from(records.values(), row => hostRow(row.id)), getLocalSubagent: hostRow,
    subscribe(listener) { listeners.add(listener); return () => listeners.delete(listener); }, toolPresentation: terminalToolPresentation,
    getStatus: () => status, selectAgent: id => events.push(['select', id ?? null]), cancel: (id, reason) => control('cancel', id, reason), steer: (id, text) => control('steer', id, text) };
  const tui = new TuiAltScreen(terminal, false, undefined, { wheelScrollLines: 1 });
  Date.now = () => now;
  Object.defineProperty(performance, 'now', { configurable: true, value: () => now - epoch });
  try {
    tui.start();
    if (script.kind === 'rail') {
      view = new AgentRailEditor(tui, { borderColor: text => theme.fg('border', text), selectList: clientSelectListTheme(() => theme) },
        keys, host, () => theme, id => events.push(['open', id]), () => script.inEditor);
      view.setPaddingX(1);
      tui.addChild(view);
      if (!script.inEditor) tui.addChild({ render: width => view.renderRail(width), invalidate() {} });
      tui.setFocus(view);
    } else {
      view = new AgentNavigator(tui, host, theme, keys, () => { events.push(['close']); closed = true; }, script.initial);
      handle = tui.showOverlay(view, AGENT_NAVIGATOR_OVERLAY_OPTIONS);
    }
    const frames = [];
    for (const [op, a, b, c] of script.steps) {
      const meta = id => {
        const value = metadata.get(id) ?? {};
        metadata.set(id, value);
        return value;
      };
      switch (op) {
        case 'draw': break;
        case 'key': now += 1; terminal.input(a); break;
        case 'records': {
          records = new Map(a.map(row => [row.id, row]));
          for (const id of metadata.keys()) if (!records.has(id)) metadata.delete(id);
          publish();
          break;
        }
        case 'activity': meta(a).activity = b ?? undefined; publish(); break;
        case 'transcript': Object.assign(meta(a), { projection: b ?? undefined, transcriptStatus: c ?? undefined }); publish(); break;
        case 'status': status = a ?? undefined; publish(); break;
        case 'reply': {
          const reply = replies.shift();
          if (!reply) throw new Error(`${script.name} has no pending control`);
          reply(a);
          break;
        }
        case 'size': terminal.columns = a ?? terminal.columns; terminal.rows = b; terminal.resize(); break;
        case 'time': now += a; break;
        case 'text': view.setText(a); break;
        default: throw new Error(`Unknown step ${op}`);
      }
      await Promise.resolve();
      if (closed && !disposed) { handle.hide(); view.dispose(); disposed = true; }
      tui.renderNow();
      const lines = disposed ? [] : view.render(terminal.columns);
      const rail = script.kind === 'rail' ? view.renderRail(terminal.columns) : [];
      frames.push({ lines, rail, writes: writes.splice(0) });
    }
    if (!disposed) view.dispose?.();
    disposed = true;
    tui.stop({ preserveScreen: true });
    return { theme: themeName, width, frames, result: events };
  } finally {
    if (!disposed) { view?.dispose?.(); tui.stop({ preserveScreen: true }); }
    Date.now = originalNow;
    if (performanceNow) Object.defineProperty(performance, 'now', performanceNow);
    else delete performance.now;
  }
}

const output = [];
for (const script of scripts) {
  const strings = new Map();
  const encode = value => {
    if (!strings.has(value)) strings.set(value, strings.size);
    return strings.get(value);
  };
  const runs = [];
  for (const theme of ['felan-dark', 'felan-light']) for (const width of [40, 80, 120]) {
    const runResult = await run(script, theme, width);
    for (const frame of runResult.frames) for (const kind of ['lines', 'rail', 'writes']) frame[kind] = frame[kind].map(encode);
    runs.push(runResult);
  }
  output.push({ ...script, epoch, strings: [...strings.keys()], runs });
}
writeFileSync(new URL('navigator.jsonl', here), output.map(row => JSON.stringify(row)).join('\n') + '\n');
console.log(`Recorded ${output.length} scripts, ${output.reduce((n, row) => n + row.runs.length, 0)} runs and ${output.reduce((n, row) => n + row.runs.reduce((m, run) => m + run.frames.length, 0), 0)} steps.`);

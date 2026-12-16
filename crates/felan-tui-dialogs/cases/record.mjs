import { readFileSync, writeFileSync } from 'node:fs';
import { syncBuiltinESMExports } from 'node:module';
import os from 'node:os';
import { cases, inputs, now } from './scenarios.mjs';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4');
if (!process.env.FELAN_AGENT_DIR?.startsWith('/tmp/') || !process.env.HOME?.startsWith('/tmp/')) {
  throw new Error('Run with a temporary home and agent directory');
}
const dist = new URL('../../../original/apps/felan/dist/', import.meta.url);
const pi = new URL('../node_modules/@earendil-works/pi-tui/dist/index.js', dist);
if (JSON.parse(readFileSync(new URL('../package.json', pi), 'utf8')).version !== '1.10.0') {
  throw new Error('Use the Felan build linked to pi-tui 1.10.0');
}
const { TuiMainScreen: TUI, Text, setCapabilities, setKeybindings } = await import(pi);
const load = name => import(new URL(`tui/${name}.js`, dist));
const { TuiDialogs } = await load('dialogs');
const { bundledClientThemes } = await load('theme');
const { createClientKeybindings, parseClientKeybindings, CLIENT_KEYBINDING_LABELS } = await load('keybindings');
const { CommandHelp, commandHelp } = await load('command-help');
const { ThemePicker } = await load('theme-picker');
const { createSetupUi } = await load('setup-ui');
const { pickSession } = await load('session-navigator');
const { TreeNavigator } = await load('tree-navigator');
setCapabilities({ images: null, trueColor: false, hyperlinks: false });

const original = {
  Date, setTimeout, clearTimeout, setInterval, clearInterval,
};
const timers = new Map(), intervals = new Map();
const baseDate = Date;
class FixtureDate extends Date {
  constructor(...args) { if (args.length) super(...args); else super(now); }
  static now() { return now; }
}
function startTimers() {
  globalThis.Date = FixtureDate;
  globalThis.setTimeout = (fn, delay, ...args) => { const id = {}; timers.set(id, [delay, () => fn(...args)]); return id; };
  globalThis.clearTimeout = id => timers.delete(id);
  globalThis.setInterval = (fn, _delay, ...args) => { const id = {}; intervals.set(id, () => fn(...args)); return id; };
  globalThis.clearInterval = id => intervals.delete(id);
}
const microtasks = async () => { for (let i = 0; i < 12; i++) await Promise.resolve(); };
const writeRows = (name, rows) => writeFileSync(new URL(name, import.meta.url), rows.map(row => JSON.stringify(row)).join('\n') + '\n');
const writeJson = (name, value) => writeFileSync(new URL(name, import.meta.url), JSON.stringify(value) + '\n');

function pageSource() {
  let next, fail;
  const pages = { [Symbol.asyncIterator]() { return this; }, next() { return new Promise((resolve, reject) => { next = resolve; fail = reject; }); } };
  return {
    pages,
    page: rows => next({ value: rows, done: false }),
    finish: failure => failure ? fail(Error('page failed')) : next({ done: true }),
  };
}

async function record(scenario, width, themeName) {
  const { kind, options, steps } = scenario;
  const keys = createClientKeybindings(options.bindings);
  setKeybindings(keys);
  const themes = bundledClientThemes();
  let colors = themes.get(themeName);
  const theme = () => colors;
  let current, completed = false, value, posted, mount, pages, clipboard, addons;
  let events = [];
  const preview = value => {
    events.push(['preview', value ?? null]);
    const name = value?.includes('/') ? value.split('/')[themeName.endsWith('light') ? 0 : 1] : value;
    colors = themes.get(name) ?? themes.get(themeName);
  };
  const terminal = { columns: width, rows: 32, start(input) { this.input = input; }, stop() {}, write() {}, hideCursor() {}, showCursor() {} };
  const tui = new TUI(terminal);
  // Render once per recorded step rather than scheduling an unrelated terminal redraw.
  tui.requestRender = () => {};
  tui.requestImmediateRender = () => {};
  const showOverlay = tui.showOverlay.bind(tui);
  tui.showOverlay = (component, options) => {
    current = { component, width: Math.floor(width * Number(options.width.replace('%', '')) / 100) };
    const handle = showOverlay(component, options);
    const hide = handle.hide.bind(handle);
    handle.hide = () => { hide(); current = undefined; };
    return handle;
  };
  const dialogs = new TuiDialogs(tui, theme, component => {
    current = { component, width };
    tui.addChild(component);
    tui.setFocus(component);
    return () => { current = undefined; tui.removeChild(component); tui.setFocus(null); };
  }, () => options.height ?? 22);
  dialogs.subscribe(() => events.push(['secret', dialogs.secretInputActive]));
  const abort = new AbortController();
  if (options.abortBefore) abort.abort();
  const completion = result => { completed = true; value = result; };
  const dialogOptions = { ...options, signal: abort.signal };
  if (options.secondary) dialogOptions.secondary = { key: 'app.tools.inspect', label: 'inspect', select: value => events.push(['secondary', value]) };
  const leaf = done => {
    let keys = '';
    if (options.finishImmediately) done('early');
    return {
      render: width => new Text(`Custom: ${keys}`, 1, 0).render(width),
      invalidate() {}, handleInput(data) { if (data === '\r') done(keys); else keys += data; },
      dispose() { events.push(['disposed']); },
    };
  };
  function setting(entry) {
    let change;
    if (entry.change === 'defer') change = value => new Promise((resolve, reject) => { posted = [resolve, () => reject(Error('\x1b[31mSave failed\x1b[0m'))]; events.push(['change', entry.id, value]); });
    else if (entry.change) change = async value => {
      events.push(['change', entry.id, value]);
      if (entry.change === 'reject') throw Error('Rejected size');
      return entry.change === 'trim' ? value.trim() : value;
    };
    return { ...entry, ...(change ? { change } : {}), ...(entry.children ? { children: entry.children.map(setting) } : {}), ...(entry.preview ? { preview } : {}) };
  }
  const setup = createSetupUi(tui, dialogs, theme, keys);
  const snapshot = () => {
    const homedir = os.homedir;
    if (kind === 'session') {
      os.homedir = () => inputs.fixtureHome;
      syncBuiltinESMExports();
    }
    try {
      const lines = current?.component.render(current.width).map(line => line.isWellFormed() ? line : { utf16: line.split('').map(unit => unit.charCodeAt(0)), terminalUtf8: Buffer.from(line, 'utf8').toString('utf8') }) ?? null;
      return { lines, completed, value: value ?? null, events: events.splice(0), secret: dialogs.secretInputActive, overlay: tui.hasOverlay() };
    } finally {
      if (kind === 'session') {
        os.homedir = homedir;
        syncBuiltinESMExports();
      }
    }
  };
  function open() {
    switch (kind) {
      case 'select': return dialogs.select('Choose a \x1b[31mcolor\x1b[0m', options.choices === 'empty' ? [] : inputs[options.choices ?? 'colors'], dialogOptions);
      case 'confirm': return dialogs.confirm('Confirm?', 'The choice changes the setup.', dialogOptions);
      case 'input': return dialogs.input('Your \x1b[31mname\x1b[0m', options.initial ?? '', dialogOptions);
      case 'editor': return dialogs.editor('Edit instructions', options.initial ?? '', dialogOptions);
      case 'custom': return dialogs.custom(done => {
        if (options.factoryError) throw Error('Factory failed.');
        if (options.deferred) return new Promise((resolve, reject) => {
          mount = ready => ready === false ? reject(Error('Factory failed.')) : resolve(leaf(done));
        });
        return leaf(done);
      }, {
        signal: abort.signal, overlay: options.overlay, overlayOptions: options.overlay ? () => ({ width: '75%', anchor: 'bottom-center' }) : undefined,
        onHandle: () => events.push(['handle']),
      });
      case 'help': return dialogs.custom(done => new CommandHelp(commandHelp(keys, inputs.commands), () => tui.requestRender(), done));
      case 'theme': return dialogs.custom(done => new ThemePicker(inputs.themeNames, options.current, theme, preview, done, () => done(undefined), () => tui.requestRender()));
      case 'settings': return dialogs.settings(inputs.settings.map(setting));
      case 'providers': return setup.providers('Provider', inputs.providers, options.initialSearch, abort.signal);
      case 'login': return setup.login(inputs.jobs[options.job], 'Provider', abort.signal);
      case 'dependencies': {
        addons = setup.dependencies({ providers: [], credentials: [], dependencies: options.choices === 'empty' ? [] : inputs.deps,
          ...(options.policy ? { dependencyInstalls: options.policy } : {}) }, options.selected, abort.signal);
        return addons.result;
      }
      case 'progress': return setup.progress(inputs.jobs[options.job], abort.signal);
      case 'session': {
        pages = options.pages ? pageSource() : undefined;
        const first = inputs.sessionData[options.list];
        const cwd = options.list === 'real' ? first[0].cwd : '/fixture/home/project';
        return pickSession(dialogs, { first, more: pages?.pages ?? [] }, cwd, options.current, theme, options.manage ?? true);
      }
      case 'tree': return dialogs.custom(done => new TreeNavigator(inputs.treeData[options.tree], done, theme, options.selected,
        text => new Promise((resolve, reject) => { clipboard = [() => resolve(), () => reject(Error('unavailable'))]; events.push(['copy', text]); }),
        () => tui.requestRender(), () => dialogs.viewportHeight(), options.view));
      default: throw Error(kind);
    }
  }
  tui.start();
  try {
    const promise = open().then(completion, error => completion({ error: error.message }));
    await microtasks();
    const expected = [snapshot()];
    for (const [step, arg] of steps) {
      switch (step) {
        case 'key': terminal.input(arg); break;
        case 'abort': abort.abort(); break;
        case 'timeout': for (const [id, [delay, fire]] of timers) if (delay === arg) { timers.delete(id); fire(); } break;
        case 'dispose': dialogs.dispose(); break;
        case 'mount': mount(arg); break;
        case 'save': posted[arg ? 0 : 1](); break;
        case 'clipboard': clipboard[arg ? 0 : 1](); break;
        case 'refresh': addons.update({ providers: [], credentials: [], dependencies: [inputs.deps[2], inputs.deps[1],
          { ...inputs.deps[0], installing: true }] }); break;
        case 'tick': for (const fire of intervals.values()) fire(); break;
        case 'page': pages.page(inputs.sessionData.page); break;
        case 'finishPages': pages.finish(arg); pages = undefined; break;
        default: throw Error(step);
      }
      await microtasks();
      expected.push(snapshot());
    }
    dialogs.dispose();
    await promise;
    return { case: scenario.name, width, theme: themeName, expected };
  } finally {
    pages?.finish(false);
    tui.stop();
    if (intervals.size) throw Error(`Unreleased loader in ${scenario.name}`);
    timers.clear();
  }
}

function bindings(raw) {
  try {
    const input = parseClientKeybindings(raw);
    const keys = createClientKeybindings(input);
    keys.reload();
    const resolved = Object.entries(keys.getEffectiveConfig());
    return { raw, expected: { parsed: Object.entries(input), resolved, conflicts: keys.getConflicts(),
      definitions: resolved.map(([action]) => [action, keys.getDefinition(action), CLIENT_KEYBINDING_LABELS[action] ?? null]),
    } };
  } catch (error) { return { raw, expected: { error: error.message } }; }
}
const all = Object.keys(createClientKeybindings().getEffectiveConfig());
const bindingCases = [
  {}, inputs.alternate, Object.fromEntries(all.map((action, i) => [action, [i % 2 ? 'alt+r' : 'ctrl+g', 'f8']])),
  { 'app.model.select': 'ctrl+ctrl+a' }, { 'app.model.select': 'CTRL+a' }, { 'app.exit': 'PageUp' }, { 'app.exit': 'A' },
  { 'app.exit': 'ctrl++', 'unknown.key': 'super+alt+shift+ctrl+f11' }, { 'app.exit': ['a', 'a'] },
  { 'a key': 'a' }, { 'app.exit': '' }, { 'app.exit': 'x\n' }, { 'app.exit': 'é'.repeat(65) }, { 'app.exit': false },
  Object.fromEntries(Array.from({ length: 257 }, (_, i) => [`action.${i}`, 'a'])), null, [],
  { constructor: 'a', prototype: 'b' }, { 'app.exit': Array.from({ length: 17 }, (_, i) => `f${i}`) },
  Object.fromEntries(Array.from({ length: 256 }, (_, i) => [`action.${i}`, ['a'.repeat(128), 'b'.repeat(128)]])),
];

const setupOnly = process.argv.includes('--setup');
const isSetup = scenario => ['dependencies', 'progress', 'login', 'providers'].includes(scenario.kind);
const retained = setupOnly ? readFileSync(new URL('recordings.jsonl', import.meta.url), 'utf8').trimEnd().split('\n')
  .map(JSON.parse).filter(row => !/^(?:checklist|add-ons|progress|login|providers)-/.test(row.case)) : [];
const allRows = [];
startTimers();
try {
  for (const scenario of cases.filter(scenario => !setupOnly || isSetup(scenario))) for (const width of [40, 80, 120]) for (const theme of ['felan-dark', 'felan-light']) {
    allRows.push(await record(scenario, width, theme));
  }
} finally { Object.assign(globalThis, original); }
writeJson('inputs.json', { ...inputs, cases, now, darwin: process.platform === 'darwin' });
const ordered = new Map(cases.map(({ name }, index) => [name, index]));
writeRows('recordings.jsonl', [...retained, ...allRows].sort((a, b) => ordered.get(a.case) - ordered.get(b.case)));
if (!setupOnly) writeRows('bindings.jsonl', bindingCases.map(bindings));
console.log(`Recorded ${allRows.length} UI runs and ${setupOnly ? 0 : bindingCases.length} binding cases at ${new baseDate(now).toISOString()}.`);

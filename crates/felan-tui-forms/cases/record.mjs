import { createRequire } from 'node:module';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { mock } from 'node:test';
import { pathToFileURL } from 'node:url';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4');

const here = new URL('./', import.meta.url);
const root = new URL('../../../', here);
const dist = new URL('original/apps/felan/dist/', root);
const pi = new URL('../node_modules/@earendil-works/pi-coding-agent/dist/index.js', dist);
const requirePi = createRequire(pathToFileURL(realpathSync(pi)));
const chalk = (await import(pathToFileURL(requirePi.resolve('chalk')))).default;
chalk.level = 1;
const { setThemeInstance } = await import(new URL('modes/interactive/theme/theme.js', pi));
const { TuiMainScreen, setCapabilities, setKeybindings } = await import(new URL('../node_modules/@earendil-works/pi-tui/dist/index.js', dist));
const load = path => import(new URL(`${path}.js`, dist));
const { TuiDialogs } = await load('tui/dialogs');
const { createPresentationUi } = await load('tui/presentation-ui');
const { bundledClientThemes } = await load('tui/theme');
const { createClientKeybindings } = await load('tui/keybindings');
const { createTuiAskUserPresenter, presentAskUserForm } = await load('tui/renderers/ask-user');
const { renderSingleSelectRows } = await load('tui/renderers/ask-user/single-select-layout');
const { normalizeAskUserShortcut } = await load('tui/ask-user-preferences');
const { createGenericTuiDriver } = await load('tui/generic-ui');
const { FELAN_VERSION } = await load('version');
const { ASK_USER_FORM_HINT, askUserActions, askUserFields } = await import(new URL('original/packages/ext-ask-user/dist/form.js', root));

setCapabilities({ trueColor: false, hyperlinks: false, images: null });
const keys = createClientKeybindings();
setKeybindings(keys);
const themes = bundledClientThemes();
const widths = [40, 80, 120];
const [dark, light] = ['felan-dark', 'felan-light'];
const [enter, esc, ctrlC, tab, shiftTab, up, down, left, right, pageUp, pageDown] = ['\r', '\x1b', '\x03', '\t', '\x1b[Z', '\x1b[A', '\x1b[B', '\x1b[D', '\x1b[C', '\x1b[5~', '\x1b[6~'];
const paste = text => `\x1b[200~${text}\x1b[201~`;
const tick = () => new Promise(resolve => setImmediate(resolve));
const rows = [];
const option = (title, description) => ({ title, ...(description === undefined ? {} : { description }) });
const question = (id, header, text, settings = {}) => ({ id, header, question: text, options: [], allowMultiple: false, allowFreeform: true, allowComment: false, ...settings });
const long = 'This description describes the differences in the two defaults. It wraps in the narrow list and in the wide preview.';
const single = question('q1', 'Mode', 'Which reporting mode should we use?', {
  options: [option('Alpha report', long), option('Beta report', 'A different report for the staging environment.'), option('Gamma report', 'Requires an approval before rollout.')],
  context: '## Caveats\n\nUse **staging** first. Then open [the notes](https://example.test/notes).\n\n- Review the result\n- Compare exports\n- Ask before publishing',
  allowComment: true,
});
const multiple = question('q2', 'Targets', 'Which targets need a follow-up?', { options: single.options, allowComment: true, allowMultiple: true });
const free = question('q3', 'Notes', 'What notes should we keep?');
const last = question('q4', 'Priority', 'Which priority applies?', { options: [option('Low'), option('High')], allowFreeform: false });
const form = questions => ({ hint: { ...ASK_USER_FORM_HINT, data: { questions } }, title: 'Answer questions', fallback: 'Answer the questions or cancel.', input: { fields: askUserFields(questions) }, actions: askUserActions });

function recordedForm(path) {
  const lines = readFileSync(new URL(`migration/session-cases/${path}/server-frames.jsonl`, root), 'utf8').trimEnd().split('\n');
  return lines.map(line => JSON.parse(line).frame.change?.interaction?.request?.form).find(form => form?.hint?.id === ASK_USER_FORM_HINT.id);
}

async function run(spec) {
  const { width = 80, theme: name = dark, height = 24, script } = spec;
  const theme = themes.get(name);
  setThemeInstance(theme);
  const terminal = { columns: width + 2, rows: height, write() {}, hideCursor() {}, showCursor() {} };
  const tui = new TuiMainScreen(terminal);
  tui.requestRender = () => {};
  tui.requestImmediateRender = () => {};
  let active;
  const custom = new WeakSet();
  const showOverlay = tui.showOverlay.bind(tui);
  let overlay = null;
  tui.showOverlay = (component, options) => {
    overlay = options;
    const handle = showOverlay(component, options);
    active = { component, handle };
    const hide = handle.hide.bind(handle);
    handle.hide = () => { if (active?.component === component) active = undefined; hide(); };
    return handle;
  };
  const dialogs = new TuiDialogs(tui, () => theme, component => {
    active = { component };
    tui.addChild(component);
    tui.setFocus(component);
    return () => { if (active?.component === component) active = undefined; tui.removeChild(component); tui.setFocus(null); };
  });
  const calls = [];
  const notices = [];
  const progress = [];
  const ui = createPresentationUi(tui, dialogs, theme, keys, (message, level) => notices.push({ message, level }));
  const mountCustom = ui.custom;
  ui.custom = (factory, options) => {
    if (spec.customUnavailable) return Promise.resolve(undefined);
    return mountCustom((...args) => {
      const component = factory(...args);
      custom.add(component);
      return component;
    }, options);
  };
  for (const kind of ['select', 'input', 'editor']) {
    const original = ui[kind];
    ui[kind] = async (title, arg, options) => {
      const call = {
        kind, title,
        ...(kind === 'select' ? { labels: arg } : kind === 'input' ? { placeholder: arg, initialValue: options?.initialValue } : { initialValue: arg }),
      };
      calls.push(call);
      const result = await original(title, arg, options);
      call.result = result ?? null;
      return result;
    };
  }
  const abort = new AbortController();
  const context = { ui, signal: abort.signal, reportProgress: answers => progress.push(answers) };
  const driver = createGenericTuiDriver(ui);
  const renders = [];
  const hostRenders = [];
  const capture = () => {
    if (!active) renders.push(null);
    else if (custom.has(active.component)) renders.push(active.handle?.isHidden() ? [] : active.component.render(width));
    else {
      hostRenders.push({ step: renders.length, lines: active.component.render(width) });
      renders.push(null);
    }
  };
  const timed = script.includes('timeout');
  if (timed) mock.timers.enable({ apis: ['setTimeout'] });
  try {
    let complete = false;
    const pending = ({
      ask: () => createTuiAskUserPresenter(spec.config).present(spec.request, context),
      form: () => presentAskUserForm(spec.form, context, spec.config),
      choose: () => driver.choose(spec.message, spec.choices, abort.signal),
      decide: () => driver.decide(spec.title, spec.message, spec.choices, abort.signal),
      display: () => driver.display(spec.message, abort.signal),
      fields: () => driver.fields(spec.message, spec.input, abort.signal),
    })[spec.kind]().then(value => {
      complete = true;
      return { value: value ?? null };
    }, error => {
      complete = true;
      return { error: error.message };
    });
    await tick();
    capture();
    for (const key of script) {
      if (complete) throw new Error(`${spec.name} finished before ${JSON.stringify(key)}: ${JSON.stringify(await pending)}`);
      if (key === 'timeout') mock.timers.tick(spec.request.timeout);
      else if (key === 'abort') abort.abort();
      else if (key.click) {
        const [x, y] = key.click;
        active.component.handleMouse({ type: 'click', button: 'left', x, y, screenX: x, screenY: y, width, height: active.component.render(width).length, shift: false, alt: false, ctrl: false, clickCount: 1 });
      } else tui.handleTerminalInput(key);
      await tick();
      capture();
    }
    if (!complete) throw new Error(`${spec.name} needs more keys`);
    rows.push({ ...spec, theme: name, width, height, version: FELAN_VERSION, overlay, renders, ...(hostRenders.length ? { hostRenders } : {}), calls, notices, progress, result: await pending });
  } finally {
    dialogs.dispose();
    if (timed) mock.timers.reset();
  }
}

async function recordDecisions() {
  const unique = [{ id: 'no', label: 'No' }, { id: 'yes', label: 'Yes' }];
  const repeated = [{ id: 'first', label: 'Same' }, { id: 'second', label: 'Same' }];
  for (const width of widths) {
    for (const [name, title, message, choices, script] of [
      ['move', 'Restart?', 'Work stops.', unique, [down, up, down, enter]],
      ['filter', 'Restart?', 'Work stops.', unique, ['y', enter]],
      ['repeated', 'Pick', '', repeated, [down, enter]],
      ['empty', 'Pick', '', unique, [esc]],
      ['multiline', 'Continue?', 'The fixture is running.\n\nReview the local settings before you continue.', unique, [esc]],
    ]) {
      await run({ name: `generic-decide-${name}-${width}`, kind: 'decide', title, message, choices, width, script });
    }
  }
  const { createBrowserAuthorizationPresentation } = await load('providers/ui/extension-ui');
  let chromeForm;
  const browser = createBrowserAuthorizationPresentation({ openBrowserSetup: async () => {}, port: {
    canPresent: () => true,
    subscribeClients: () => () => {},
    async request(value) {
      chromeForm = value.form;
      return { state: 'answered', answer: { kind: 'form', actionId: 'once', outcome: 'submit', values: {} } };
    },
  } })();
  await browser.consent('https://example.com', 'Check the dashboard.', new AbortController().signal);
  await run({ name: 'generic-form-chrome-consent', kind: 'form', form: chromeForm, width: 120, script: [enter] });
}

if (process.argv[2] === '--decisions') {
  await recordDecisions();
  writeFileSync(new URL('decisions.jsonl', here), rows.map(row => JSON.stringify(row)).join('\n') + '\n');
  console.log(`Recorded ${rows.length} decision scripts and ${rows.reduce((n, row) => n + row.renders.length, 0)} render checkpoints.`);
  process.exit(0);
}

const ask = (name, questions, script, settings = {}) => run({ name, kind: 'ask', request: { questions, ...settings.request }, script, ...Object.fromEntries(Object.entries(settings).filter(([key]) => key !== 'request')) });
for (const width of widths) {
  for (const theme of [dark, light]) {
    for (const displayMode of ['inline', 'overlay']) {
      for (const singleSelectLayout of ['auto', 'list']) {
        const script = ['g', '\x7f', 'z', esc, '\x05', '\x05', '2', enter];
        await ask(`single-${width}-${theme}-${displayMode}-${singleSelectLayout}`, [single], script, { width, theme, config: { displayMode, singleSelectLayout } });
      }
    }
  }
}
for (const [source, width, displayMode] of [['reference/s04', 40, 'inline'], ['reference-k4/execution-steer', 120, 'overlay']]) {
  await run({ name: `recorded-form/${source}`, kind: 'form', source, form: recordedForm(source), width, config: { displayMode }, script: [enter, 'b', 'l', left, 'u', right, 'e', enter] });
}
await ask('multi-select', [multiple], ['2', up, ' ', down, enter], { width: 40 });
await ask('comment-toggle-and-draft', [single], ['\x07', '\x07', '\x07', enter, paste('More context'), esc, enter, 'x', enter], { width: 120 });
await ask('multi-select-comment', [multiple], ['2', '1', '\x07', enter, paste('Observed on staging.'), enter], { width: 80, theme: light, config: { displayMode: 'overlay' } });
await ask('overlay-custom-toggle', [single], ['\x1bp', 'x', '\x1bp', '\x1bp', '\x1bp', '\x19', enter, 'n', enter], { config: { displayMode: 'overlay', overlayToggleKey: ' ALT+P ', commentToggleKey: 'ctrl+y' } });
await ask('disabled-request-shortcuts', [single], ['\x1bo', '\x07', enter], { request: { displayMode: 'overlay', overlayToggleKey: null, commentToggleKey: 'off' } });
await ask('compact-overlay', [single], [down, enter], { height: 8, width: 40, config: { displayMode: 'overlay' } });
await ask('freeform-edit-and-paste', [free], [enter, 'a', 'b', left, paste('first\nsecond'), '\x7f', '\x1b[F', '!', enter], { width: 40, theme: light });
await ask('freeform-draft', [free], [enter, 'x', esc, enter, 'y', enter]);
await ask('freeform-editor-click', [free], [enter, 'a', 'b', 'c', { click: [1, 9] }, 'Z', enter]);
await ask('wizard-four-questions', [single, multiple, free, last], [right, left, enter, '1', '2', enter, enter, paste('A note'), enter, '2', enter, shiftTab, enter, enter]);
await ask('wizard-reviewed-with-skips', [single, multiple, free, last], [enter, tab, tab, tab, enter], { width: 120, theme: light, config: { displayMode: 'overlay' } });
await ask('wizard-review-all-skipped', [single, multiple, free, last], [left, enter], { width: 40, height: 13, config: { displayMode: 'overlay' } });
await ask('overlay-timeout-while-hidden', [single], ['\x1bo', 'timeout'], { request: { timeout: 12, displayMode: 'overlay' } });
await ask('abort-editing', [free], [enter, 'abort']);
await ask('blank-freeform', [free], [enter, ' ', enter]);
for (const [key, name] of [[esc, 'escape'], [ctrlC, 'ctrl-c']]) {
  await ask(`${name}-single`, [single], [key]);
  await ask(`${name}-filter`, [single], name === 'escape' ? ['a', key, key] : ['a', key]);
  await ask(`${name}-multi`, [multiple], [key]);
  await ask(`${name}-freeform`, [free], name === 'escape' ? [enter, 'a', key, key] : [enter, 'a', key]);
  await ask(`${name}-comment`, [single], name === 'escape' ? ['\x07', enter, 'a', key, key] : ['\x07', enter, 'a', key]);
  await ask(`${name}-wizard-question`, [single, multiple, free, last], [enter, key]);
  await ask(`${name}-wizard-review`, [single, multiple, free, last], [left, key]);
}
await run({ name: 'answer-fails-ask-codec', kind: 'form', form: form([{ ...last, options: [option(' Low ')] }]), script: [enter] });
await ask('fallback-single-custom', [single], [up, enter, 'x', enter], { customUnavailable: true });
await ask('fallback-single-comment', [single], [down, enter, 'x', enter], { customUnavailable: true });
await ask('fallback-multi-comment', [multiple], [paste('Alpha report, Beta report'), enter, 'x', enter], { customUnavailable: true });
await ask('fallback-freeform', [free], ['x', enter], { customUnavailable: true });
await ask('fallback-wizard-partial', [single, multiple, free, last], [esc, esc, 'x', enter, esc], { customUnavailable: true });
const markdown = '# Review changes\n\nRead **the details** and [the notes](https://example.test/notes).\n\n' + Array.from({ length: 25 }, (_, i) => `- Item ${i + 1} needs an answer.`).join('\n');
await run({ name: 'generic-display-scroll', kind: 'display', message: markdown, width: 40, height: 11, script: [down, pageDown, up, pageUp, ctrlC, enter] });
await run({ name: 'generic-choose', kind: 'choose', message: markdown, choices: [{ id: 'apply', label: 'Apply' }, { id: 'reject', label: 'Reject' }], theme: light, width: 120, script: [enter, down, enter] });
await run({ name: 'generic-choose-dismiss', kind: 'choose', message: '## Pick one', choices: [{ id: 'apply', label: 'Apply' }], script: [esc] });
await run({ name: 'generic-display-abort', kind: 'display', message: 'Review **now**', script: ['abort'] });
const genericOptions = [{ id: 'a', label: 'Alpha' }, { id: 'b', label: 'Beta' }];
const fields = [
  { id: 'skip', kind: 'string', label: 'Skip', required: false },
  { id: 'single', kind: 'enum', label: 'Mode', required: true, options: genericOptions },
  { id: 'yes', kind: 'boolean', label: 'Apply', required: true },
  { id: 'multi', kind: 'multi_select', label: 'Multiple', required: true, options: genericOptions, maxSelections: 1 },
  { id: 'label', kind: 'string', label: 'Label', required: false, placeholder: 'Type a label' },
  { id: 'notes', kind: 'string', label: 'Notes', required: true, multiline: true },
  { id: 'count', kind: 'number', label: 'Count', required: true },
];
const changeMulti = [down, enter, enter, down, enter, down, down, enter];
await run({ name: 'generic-fields-all-kinds', kind: 'fields', message: '\x1b[31mForm\x1b[39m', input: { fields, defaults: { single: 'b', yes: false, multi: ['a'], label: 'base', notes: 'lease' } }, script: [down, enter, down, enter, down, enter, ...changeMulti, enter, '!', enter, '!', enter, '0', 'x', 'f', enter] });
await run({ name: 'generic-required-number', kind: 'fields', message: 'Form', input: { fields: [fields.at(-1)] }, script: [' ', enter] });
await run({ name: 'generic-fields-cancel', kind: 'fields', message: 'Form', input: { fields: [fields[4]] }, script: [enter, esc] });

const genericForm = { title: 'Numeric input', fallback: 'Enter the count.', input: { fields: [fields.at(-1)] }, actions: [{ id: 'apply', label: 'Apply', target: 'element', outcome: 'submit' }] };
await run({ name: 'generic-form-answer', kind: 'form', form: genericForm, script: [enter, enter, '7', enter] });
await run({ name: 'generic-form-invalid-number', kind: 'form', form: genericForm, script: [enter, enter, 'n', 'a', 'n', enter] });

const shortcuts = [undefined, null, '', 'Off', 'disabled', ' none ', ' Alt+P ', 'CTRL++A', '+', 'ctrl+', 'two words', '♥', 'a', 'ctrl+[', 'ctrl+\\', '\ufeffAlt+?'];
const preferences = shortcuts.map(value => ({ value, expected: normalizeAskUserShortcut(value) }));
const layouts = [
  { options: single.options, selectedIndex: 1, width: 40, allowFreeform: true, allowComment: true },
  { options: single.options, selectedIndex: 0, width: 19, allowFreeform: false, maxRows: 2 },
  { options: single.options, selectedIndex: 2, width: 41, allowFreeform: true, maxRows: 5 },
  { options: single.options, selectedIndex: 3, width: 24, allowFreeform: true, allowComment: true, commentEnabled: true, hideDescriptions: true, maxRows: 6 },
  { options: [option('空間   Zéro\tαλεπού', 'Short 日本語。'), option('🦉🦉🦉🦉🦉 🧪')], selectedIndex: 1, width: 15, allowFreeform: false },
].map(params => ({ params, expected: renderSingleSelectRows(params) }));
writeFileSync(new URL('forms.jsonl', here), rows.map(row => JSON.stringify(row)).join('\n') + '\n');
writeFileSync(new URL('layout.json', here), JSON.stringify({ preferences, layouts }) + '\n');
console.log(`Recorded ${rows.length} scripts, ${rows.reduce((n, row) => n + row.renders.length, 0)} render checkpoints, ${preferences.length} shortcuts and ${layouts.length} row layouts.`);

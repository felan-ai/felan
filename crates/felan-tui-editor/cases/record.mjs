import { execFileSync } from 'node:child_process';
import { chmodSync, copyFileSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

if (process.versions.node.split('.')[0] !== '22') throw new Error('Use Node 22 to record pi-tui.');
const dist = new URL('../../../original/node_modules/.pnpm/@earendil-works+pi-tui@1.10.0/node_modules/@earendil-works/pi-tui/dist/', import.meta.url);
const load = (file) => import(new URL(file, dist));
const { Editor, wordWrapLine } = await load('components/editor.js');
const { Input } = await load('components/input.js');
const { SettingsList } = await load('components/settings-list.js');
const { CombinedAutocompleteProvider } = await load('autocomplete.js');
const { getKeybindings } = await load('keybindings.js');
const fixture = JSON.parse(readFileSync(new URL('fixture.json', import.meta.url)));
const temp = mkdtempSync(join(tmpdir(), 'felan-u4-'));
const root = join(temp, 'files');
const home = join(root, 'home');
const fd = join(temp, 'fd');
const oldHome = process.env.HOME;
const hadHome = Object.hasOwn(process.env, 'HOME');
const oldPath = process.env.PATH;
process.env.HOME = home;
process.env.PATH = `${process.execPath.slice(0, process.execPath.lastIndexOf('/'))}:${oldPath}`;

const identity = (s) => s;
const selectTheme = Object.fromEntries(['selectedPrefix', 'selectedText', 'description', 'scrollInfo', 'noMatch'].map((key) => [key, identity]));
const editorTheme = { borderColor: identity, selectList: selectTheme };
const settingsTheme = { cursor: '> ', label: identity, value: identity, description: identity, hint: identity };
const commands = fixture.commands.map(([name, description, argumentHint]) => ({ name, description: description ?? undefined, argumentHint: argumentHint ?? undefined, ...(name === 'theme' && { getArgumentCompletions: (prefix) => ['dark', 'day', 'light'].filter((s) => s.startsWith(prefix)).map((s) => ({ value: s, label: s })) }) }));
const widths = [20, 40, 80, 120];
const key = (data) => ['key', data];
const keys = (...data) => data.map(key);
const paste = (text) => key(`\x1b[200~${text}\x1b[201~`);
const up = '\x1b[A', down = '\x1b[B', left = '\x1b[D', right = '\x1b[C';
const wordLeft = '\x1bb', wordRight = '\x1bf', pageUp = '\x1b[5~', pageDown = '\x1b[6~';
const homeKey = '\x01', end = '\x05', backspace = '\x7f', del = '\x1b[3~';
const shiftBackspace = '\x1b[127;2u', shiftDelete = '\x1b[3;2~';
const killStart = '\x15', killEnd = '\x0b', killWord = '\x17', killNextWord = '\x1bd';
const undo = '\x1f', yank = '\x19', pop = '\x1by', esc = '\x1b', enter = '\r', tab = '\t';
const mouse = (type, x, y, width = 20, wheelDelta = null) => ['mouse', type, x, y, width, wheelDelta];
const cases = [];
const editor = (name, steps, options = {}) => cases.push({ kind: 'editor', name, steps, ...options });
const input = (name, steps, options = {}) => cases.push({ kind: 'input', name, steps, ...options });

editor('characters-and-edits', [
  ['focus', true], ...keys('a','s','c','i','i',' ','汉','字','👩‍💻','e','\u0301','é','\x1b[97u','\x1b[32;2u', left,left,right,homeKey,end,wordLeft,wordRight,backspace,undo,wordLeft,del,undo,killWord,yank,undo,killNextWord,yank,undo,killStart,undo,killEnd,undo,killStart,right,killEnd,yank,pop,undo,'\x03','\x1b[127;2u','\x1b[3;2~'), ['focus', false],
]);
editor('wrapping-sticky-column-jumps-and-scroll', [
  ['interactionWidth', 20], ['text', 'abcdefghijklmnopqrst αβ 你好 世界宽文本 測試 一二三四五六七八九十\na\ntext with spaces and wide 👨‍👩‍👧‍👦 characters\nD e f g\nzero\none\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine'],
  ...keys(pageUp,pageUp,homeKey,wordRight,wordRight,down,down,right,down,up,up,pageDown,pageDown,homeKey,end),
  mouse('click', 5, 3), ...keys('\x1d','e','\x1b\x1d','a','\x1d','\x1d','\x1d',left,'\x1b[93;7u','o',up,up,down), ['interactionWidth', 40], ...keys(pageUp,pageDown),
], { rows: 15, paddingX: 2 });
editor('paste-markers-history-and-submit', [
  ['history',' newer α '], ['history','older??\nline'], ['history','newer α'], ...keys(up,up,down,down), ['text','prefix'], ...keys(homeKey,up,down), ['insert','\r\nnext\tline'], key(undo),
  paste('./src/main.ts'), key(undo), key('\x1b[200~abc'), key('def\r\n\tghi\x1b[97;5u'), key('\x1b[201~x'), key(undo), key(undo),
  paste('a\n'.repeat(12)), key(left), key(right), key(backspace), key(undo), key(enter),
  paste('👩‍💻'.repeat(260)), key(left), key(del), key(undo), key(end), key(enter),
  ...keys('continued','\\',enter,'more','\x1b[13;2~','new line','\n','\x1b\r','ctrl+j same newline'), ['disable',true], key(enter), ['disable',false], key(enter),
]);
editor('paste-renumbering', [paste('a'.repeat(1001)), paste('b'.repeat(1002)), paste('c'.repeat(1003)), ...keys(left,left,backspace,undo,left,del,undo,enter)]);
editor('jump-overlapping-text', [['text', 'aaaa emoji 🏕️🏕️🏕️'], ...keys(homeKey,'\x1d','aa','\x1d','aa',end,'\x1b[93;7u','🏕️🏕️','\x1b[93;7u','🏕️🏕️')]);
editor('dedicated-history-overrides', [['history', 'one'], ['history', 'two'], ...keys('draft', '\x10', '\x10', '\x0e', '\x0e', undo)], { customHistory: true });
editor('submit-binding-override', [...keys('flag', '\\', enter, 'new', enter, 'yes', '\x1b[13;2~')], { customSubmit: true });
editor('slash-menu', [
  ...keys('/',down,up,pageDown,pageUp,'h',down,tab,'d',down,tab,esc,enter),
  ...keys('/','s','k','i','l','l',esc,homeKey,tab,enter),
  key(enter), ...keys('/','t','h','e','m','e',tab,'d'), mouse('click', 5, 4), ...keys(undo,esc,enter),
  ...keys('/','h',enter,'/','q',tab,'\x03',esc,enter),
], { provider: 'files', maxVisible: 3 });
editor('path-menu-with-and-without-fd', [
  ...keys('open',' ',tab,down,pageDown,pageUp,tab,backspace,esc), ['text','look s'], key(tab), key(tab),
  ['text','open ./src/ma'], ...keys(tab,down,enter,undo), ['text','open "space dir/so'], key(tab),
  ['text','open ~/notes/'], key(tab), ['text','dir=(@src/'], key(tab),
  ['text','tell me '], ...keys('@','s','r','c','/','m',down,tab), ['text','show @"space dir/so'], key(tab),
  ['text','open @./src/'], ...keys(tab,down,esc), ['text','open @src/nes'], key(tab),
], { provider: 'files' });
editor('missing-fd', [['text','show @src/ma'], key(tab), ['text','open src/mai'], key(tab)], { provider: 'missing' });
editor('delayed-autocomplete-order', [
  key('/'), key('h'), ['resolve','old'], ['resolve','help'], key(esc),
  ['text','abc '], key('@'), ['timer'], key('m'), ['saveTimer'], key('a'), ['fireOld'], ['timer'], ['resolve','ignored'], ['resolve','main'], key(tab),
  ['text','/'], key(tab), key(homeKey), ['resolve','stale'],
  ['text','/'], key(tab), key(esc), ['resolve','cancelled'],
], { provider: 'delayed' });
input('input-editing-and-scroll', [
  ['focus',true], ...keys('a','b','c',' ','e','\u0301',' ','你','好','💪🏾','👩‍❤️‍💋‍👨',left,left,right,wordLeft,wordRight,homeKey,end,killStart,undo,homeKey,killEnd,yank,undo,wordRight,killWord,killNextWord,yank,backspace,del,undo,pop,esc,enter,'\n','\x1b[97u'),
  ['text','👩‍💻'.repeat(10)+' long multiword ASCII ' + '123456789 '.repeat(15)], ...keys(end,left,left,left,homeKey,wordRight), mouse('press',4,0), ['focus',false],
  paste('a\r\nb\tc'), key(undo), key('\x1b[200~broken\x1b[20'), key('1~x'), key(undo),
], { prompt: 'Q: ', placeholder: 'Type a prompt 👋' });
for (const add of [editor, input]) {
  add('shifted-delete-defaults', [['text', 'abcd'], ...keys(end, left, shiftBackspace, shiftDelete)]);
  add('shifted-delete-overrides', [['text', 'abcd'], ...keys(end, left, shiftBackspace, shiftDelete, backspace, del, '\x1b[127;6u', '\x1b[3;6~')], { customDelete: true });
}
input('input-prefill-and-undo', [...keys('b', 'c'), ['text', 'pré🙂'], ...keys('d', 'e', undo, undo, undo)]);
input('input-same-value-resets-edit', [...keys('x'), ['text', 'x'], ...keys('y', undo, undo), ['text', 'typed'], key(homeKey), ['text', 'typed'], key('!')]);
input('input-prefill-breaks-kill-and-yank', [['text', 'first'], key(killStart), ['text', 'second'], ...keys(killStart, yank), ['text', 'second'], ...keys(pop, undo)]);
input('input-modify-other-keys', [...keys('\x1b[27;1;97~', '\x1b[27;2;69~', '\x1b[27;1;128578~', '\x1b[27;1;159~', '\x1b[27;5;97~', undo)]);
input('input-yank-pop', [...keys('aaa',' ','bbb',killStart,'ccc',killStart,yank,pop,pop,undo,undo,undo,enter,'\x03')]);
cases.push({ kind: 'settings', name: 'settings-search-and-submenus', steps: [key(' '), key(down), key(enter), key('x'), key(enter), key(down), key(enter), key('r'), key('d'), key('s'), key('x'), key(backspace), key(backspace), key(backspace), key(backspace), key(pageDown), key(pageUp), mouse('press',2,2), mouse('click',2,2), mouse('wheel',3,2,20,1), key(up), key(enter), key(esc), key(esc)] });

for (const kind of ['editor','input']) {
  const alphabet = ['a','b','漢','字','猫','́','z','👨‍👩‍👦','🚀',' ','.','/','?','ab',left,right,backspace,del,killWord,killNextWord,wordLeft,wordRight,killStart,killEnd,homeKey,end,yank,pop,undo, ...(kind === 'editor' ? [up,down,pageUp,pageDown,'\x1b[13;2~','\x1d','\x1b\x1d',enter] : [])];
  let rng = 0xa682ca31;
  const steps = [];
  for (let i = 0; i < (kind === 'editor' ? 1000 : 650); i++) {
    rng ^= rng << 13;
    rng ^= rng >>> 17;
    rng ^= rng << 5;
    steps.push(key(alphabet[(rng >>> 0) % alphabet.length]));
  }
  (kind === 'editor' ? editor : input)(`random-${kind}`, steps);
}

function settings(callbacks) {
  function submenu(value, done) {
    const child = new Input({ prompt: `Value (${value}): ` });
    child.onSubmit = (v) => done(v || undefined, v === 'x' ? { navigateTo: 'size' } : undefined);
    child.onEscape = () => done();
    return child;
  }
  return new SettingsList([
    { id: 'wrap', label: 'Line wrapping', description: 'Wrap long lines and preserve the cursor while typing.', currentValue: 'no', values: ['no','yes'] },
    { id: 'theme', label: 'Theme', description: 'Choose a theme.', currentValue: 'default', submenu },
    { id: 'size', label: 'Font size', currentValue: '12', submenu },
    { id: 'read', label: 'Read only', description: 'Read without editing.', currentValue: 'no', values: ['no','yes'] },
  ], 2, settingsTheme, (...args) => callbacks.push(['change',...args]), () => callbacks.push(['cancel']), { enableSearch: true });
}

async function replay(scenario) {
  const callbacks = [];
  const inputOptions = { prompt: scenario.prompt, placeholder: scenario.placeholder };
  const host = { terminal: { rows: scenario.rows ?? 24 }, requestRender() { callbacks.push(['render']); } };
  const delayed = [];
  let component;
  if (scenario.kind === 'editor') {
    component = new Editor(host, editorTheme, { paddingX: scenario.paddingX, autocompleteMaxVisible: scenario.maxVisible });
    component.onChange = (text) => callbacks.push(['change',text]);
    component.onSubmit = (text) => callbacks.push(['submit',text]);
    if (scenario.provider === 'delayed') {
      const combined = new CombinedAutocompleteProvider(commands, root, fd);
      component.setAutocompleteProvider({
        getSuggestions(lines, line, col, { signal }) {
          const before = lines[line].slice(0,col);
          callbacks.push(['requested', before]);
          signal.addEventListener('abort', () => callbacks.push(['aborted',before]), { once: true });
          return new Promise((resolve) => delayed.push((value) => resolve({ items: [{ label: value, value }], prefix: before.slice(before.lastIndexOf(' ') + 1) })));
        },
        applyCompletion: combined.applyCompletion.bind(combined),
      });
    } else if (scenario.provider) {
      component.setAutocompleteProvider(new CombinedAutocompleteProvider(commands, root, scenario.provider === 'missing' ? join(temp,'no-fd') : fd));
    }
  } else if (scenario.kind === 'input') {
    component = new Input(inputOptions);
    component.onSubmit = (text) => callbacks.push(['submit',text]);
    component.onEscape = () => callbacks.push(['cancel']);
  } else {
    component = settings(callbacks);
  }
  const timers = new Map();
  const originalSetTimeout = globalThis.setTimeout;
  const originalClearTimeout = globalThis.clearTimeout;
  let serial = 0;
  let oldTimer;
  const runTimers = () => {
    const pending = [...timers.values()];
    timers.clear();
    pending.forEach((f) => f());
  };
  // The recorder advances only the editor's debounce timer. It never waits on wall time.
  globalThis.setTimeout = (fn, delay) => {
    if (delay !== 20) throw new Error(`unexpected timer ${delay}`);
    timers.set(++serial, fn);
    return serial;
  };
  globalThis.clearTimeout = (id) => { timers.delete(id); };
  let interactionWidth = null;
  const output = [];
  const kb = getKeybindings();
  if (scenario.customHistory) kb.setUserBindings({ 'tui.editor.historyPrevious': 'ctrl+p', 'tui.editor.historyNext': 'ctrl+n' });
  if (scenario.customDelete) kb.setUserBindings({ 'tui.editor.deleteCharBackward': 'ctrl+shift+backspace', 'tui.editor.deleteCharForward': 'ctrl+shift+delete' });
  if (scenario.customSubmit) kb.setUserBindings({ 'tui.input.newLine': ['enter','ctrl+j'], 'tui.input.submit': 'shift+enter' });
  try {
    for (const [action, ...args] of scenario.steps) {
      let mouseResult = null;
      switch (action) {
        case 'key': component.handleInput(args[0]); break;
        case 'text': if (scenario.kind === 'editor') component.setText(args[0]); else component.setValue(args[0]); break;
        case 'focus': component.focused = args[0]; break;
        case 'history': component.addToHistory(args[0]); break;
        case 'insert': component.insertTextAtCursor(args[0]); break;
        case 'interactionWidth': interactionWidth = args[0]; component.render(interactionWidth); break;
        case 'disable': component.disableSubmit = args[0]; break;
        case 'timer': runTimers(); break;
        case 'saveTimer': oldTimer = serial; break;
        case 'fireOld': if (timers.has(oldTimer)) throw new Error('old timer was not cancelled'); break;
        case 'resolve': {
          const resolve = delayed.shift();
          if (!resolve) throw new Error(`Nothing to resolve in ${scenario.name} at ${output.length}`);
          resolve(args[0]); break;
        }
        case 'mouse': {
          const [type,x,y,width,wheelDelta] = args;
          mouseResult = component.handleMouse({ type, button: 'left', x, y, screenX: x, screenY: y, width, height: 20, wheelDelta }) ?? null;
          break;
        }
        default: throw new Error(action);
      }
      if (scenario.provider === 'delayed') {
        for (let i = 0; i < 12; i++) await Promise.resolve();
      } else {
        runTimers();
        await component.autocompleteRequestTask;
      }
      const kind = scenario.kind;
      const value = kind === 'editor' ? component.getText() : kind === 'input' ? component.getValue() : component.searchInput.getValue();
      const cursor = kind === 'editor' ? component.getCursor() : kind === 'input' ? component.cursor : component.searchInput.cursor;
      const frames = widths.map((width) => component.render(width));
      if (interactionWidth !== null) component.render(interactionWidth);
      output.push({ value, cursor, frames, callbacks: callbacks.splice(0), mouse: mouseResult });
    }
    if (oldTimer !== undefined && timers.has(oldTimer)) throw new Error('old timer was not cancelled');
  } finally {
    kb.setUserBindings({});
    globalThis.setTimeout = originalSetTimeout;
    globalThis.clearTimeout = originalClearTimeout;
  }
  return { ...scenario, output };
}

async function recordCompletions() {
  const normal = new CombinedAutocompleteProvider(commands, root, fd);
  const missing = new CombinedAutocompleteProvider(commands, root, join(temp, 'no-fd'));
  const disabled = new CombinedAutocompleteProvider(commands, root, null);
  const queries = [
    ['', true], ['', false], ['whitespace ', false], ['open .', false], ['open ./src/../do', false],
    ['open s', true], ['open sr', false], ['open ./src/ma', false], ['open \"space dir/so', true],
    ['open \"space dir/so\" tail', true, 18], ['open ~/n', false], ['open ~/notes/', false], ['open (./src/ma', true],
    ['open 你好，./src/ma', true], ['/', false], ['  /h', false], ['/skill', false], ['/mer', false],
    ['/theme d', false], ['/theme z', false], ['/nope x', false], ['/help', true],
    ['see @', false], ['see @src', false], ['see @src/', false], ['see @src/n', false],
    ['see @src/nested/m', false], ['see @src/../ma', false], ['see @./src/ma', false],
    ['see @no-such/path', false], ['see @\"space dir/so', false], ['see @~/notes/s', false],
    ['see @src/ma', false, null, 'missing'], ['open ./src/ma', false, null, 'missing'],
    ['see @src/ma', false, null, 'disabled'],
    ['see @docs/-config', false], ['see @docs/config', false],
  ];
  const rows = [];
  for (const [text, force, stop, mode = 'normal'] of queries) {
    const provider = mode === 'missing' ? missing : mode === 'disabled' ? disabled : normal;
    const lines = ['prefix line', text, 'suffix line'];
    const cursor = { line: 1, col: stop ?? text.length };
    const options = { signal: new AbortController().signal, force };
    const suggestions = await provider.getSuggestions(lines, cursor.line, cursor.col, options);
    const output = {
      shouldTrigger: provider.shouldTriggerFileCompletion(lines, cursor.line, cursor.col),
      suggestions,
      applied: suggestions?.items.map((item) => provider.applyCompletion(lines, cursor.line, cursor.col, item, suggestions.prefix)) ?? [],
    };
    rows.push({ lines, cursor, mode, force, output });
  }
  return rows;
}

try {
  for (const [dir, entries] of Object.entries(fixture.directories)) {
    mkdirSync(join(root,dir), { recursive: true });
    for (const [name, directory] of entries) {
      const path = join(root,dir,name);
      if (directory) mkdirSync(path, { recursive: true });
      else writeFileSync(path, '');
    }
  }
  copyFileSync(new URL('fd.mjs', import.meta.url), fd);
  chmodSync(fd, 0o700);
  execFileSync(fd, ['--base-directory', root, '--exclude', '.git/**', '--', 'main'], { stdio: 'ignore' });
  const rows = [];
  for (const scenario of cases) rows.push(await replay(scenario));
  writeFileSync(new URL('editor.jsonl', import.meta.url), rows.map((row) => JSON.stringify(row)).join('\n') + '\n');
  const wrapCases = ['one two three    four five six', '汉字测试、中文㍿'.repeat(7), 'some 👩‍💻 emoji before a\u0301 end', 'unbroken'.repeat(10), ''].flatMap((text) => widths.map((width) => ({ text, width, output: wordWrapLine(text, width) })));
  writeFileSync(new URL('wrap.jsonl', import.meta.url), wrapCases.map((row) => JSON.stringify(row)).join('\n') + '\n');
  const completions = await recordCompletions();
  writeFileSync(new URL('completion.jsonl', import.meta.url), completions.map((row) => JSON.stringify(row)).join('\n') + '\n');
  console.log(`Recorded ${rows.length} scripts, ${rows.reduce((n,row) => n + row.steps.length, 0)} steps, ${wrapCases.length} wrap cases, and ${completions.length} completion cases.`);
} finally {
  if (hadHome) process.env.HOME = oldHome;
  else delete process.env.HOME;
  process.env.PATH = oldPath;
  rmSync(temp, { recursive: true, force: true });
}

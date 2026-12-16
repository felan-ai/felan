import { copyFileSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

const dist = new URL('../../../original/apps/felan/dist/', import.meta.url);
const pi = new URL('../node_modules/@earendil-works/pi-coding-agent/dist/index.js', dist);
const piTui = new URL('../node_modules/@earendil-works/pi-tui/dist/index.js', dist);
const piTheme = new URL('modes/interactive/theme/', pi);
const requirePi = createRequire(pathToFileURL(realpathSync(pi)));
const chalk = (await import(pathToFileURL(requirePi.resolve('chalk')))).default;
const { setCapabilities } = await import(piTui);
const { formatKeyText } = await import(new URL('modes/interactive/components/keybinding-hints.js', pi));
const { THEME_TOKENS } = await import(new URL('theme-tokens.js', piTheme));
const {
  bundledClientThemes, parseClientTheme, systemClientTheme, themedClientTerminal, themeSetting, themeName,
} = await import(new URL('tui/theme.js', dist));
const { Markdown } = await import(piTui);
const { clientMarkdownTheme } = await import(new URL('tui/theme.js', dist));

for (const name of ['felan-dark', 'felan-light', 'dark', 'light']) {
  const base = name.startsWith('felan-') ? new URL('themes/', dist) : piTheme;
  copyFileSync(new URL(`${name}.json`, base), new URL(`../themes/${name}.json`, import.meta.url));
}
const source = readFileSync(new URL('system-theme.js', piTheme), 'utf8');
const data = Function(source.slice(source.indexOf('const FAMILIES'), source.indexOf('/** OKLab lightness')) +
  'return { FAMILIES, TOKEN_FAMILIES, TOKEN_SLOTS, LEVELS, PANELS, RULES, SOLVE_ORDER, READABLE_FLOOR, FOREGROUND_LEVEL, FOREGROUND_TOKENS, TEXT_MINIMUM_WCAG_CONTRAST };')();
writeFileSync(new URL('../themes/system.json', import.meta.url), JSON.stringify(data) + '\n');

const rows = [];
const demos = [
  '', 'wide 表❄️𠄢', 'one\r\ntwo\nthree', 'x\x1b[22mY\x1b[23mZ\x1b[24mU\x1b[27mV\x1b[29mW',
];
const writes = [
  '', 'normal', '\x1b[m=\x1b[000;39;49m', '\x1b[38;2;0;39;49;39;48;5;49;49m',
  '\x1b[58;5;100;0;00039;00049m\x1b[38;2;1m', '\x1b[H\n\x1b[?25l\x1b[4:3m',
];
const color = hex => Object.fromEntries([...hex.matchAll(/../g)].map(([n], i) => [['r', 'g', 'b'][i], parseInt(n, 16)]));
const palettes = [
  {}, { background: color('1a1b26'), foreground: color('c0caf5') },
  { background: color('fafafa'), foreground: color('111111') }, { background: color('777777') },
  { background: color('303446'), foreground: color('c6d0f5'), palette: ['51576d', 'e78284', 'a6d189', 'e5c890', '8caaee', 'f4b8e4', '81c8be', 'b5bfe2', '626880', 'e78284', 'a6d189', 'e5c890', '8caaee', 'f4b8e4', '81c8be', 'a5adce'].map(color) },
];
function probe(name, theme, options, input = {}) {
  const terminal = themedClientTerminal({ write: text => output = text }, () => theme);
  let output;
  const expected = {
    name: theme.name, appearance: theme.appearance,
    fg: Object.entries(THEME_TOKENS).filter(([, token]) => token.slot === 'foreground').map(([key]) => [key, theme.getFgAnsi(key), theme.fg(key, '表')]),
    bg: Object.entries(THEME_TOKENS).filter(([, token]) => token.slot === 'background').map(([key]) => [key, theme.getBgAnsi(key), theme.bg(key, '表')]),
    attributes: demos.map(text => ['bold', 'italic', 'underline', 'strikethrough', 'inverse'].map(method => theme[method](text))),
    writes: writes.map(text => { terminal.write(text); return output; }),
  };
  rows.push({ name, options, input, demos, writes, expected });
  const markdown = '# Long heading 表❄️ with words and **bold**\n\nSome `inline code`, _emphasis_, ~~strike~~, and [link](https://example.test).\n\n> Quoted line\n\n- Item one\n- Item two\n\n```text\nfunction foo() {}\n```\n\n---';
  for (const width of [40, 80, 120]) {
    rows.push({ name: `${name}/markdown/${width}`, options, input, width, markdown,
      expected: new Markdown(markdown, 1, 0, clientMarkdownTheme(() => theme)).render(width) });
  }
}
const dark = JSON.parse(readFileSync(new URL('themes/felan-dark.json', dist), 'utf8'));
const clone = edit => { const object = structuredClone(dark); edit(object); return JSON.stringify(object); };
for (const mode of ['256color', 'truecolor']) {
  for (const attributes of [false, true]) {
    chalk.level = Number(attributes);
    setCapabilities({ trueColor: mode === 'truecolor', hyperlinks: false });
    const options = { mode, attributes };
    for (const [name, theme] of bundledClientThemes()) {
      if (name !== 'system') probe(name, theme, options, { bundled: name });
    }
    for (const [index, colors] of palettes.entries()) {
      for (const appearance of ['light', 'dark']) {
        probe(`system/${index}/${appearance}`, systemClientTheme(colors, appearance), options, { colors, appearance });
      }
    }
    const raw = clone(t => {
      delete t.colors.scrollbarThumb;
      delete t.colors.thinkingMax;
      delete t.colors.searchMatchBg;
      delete t.colors.searchMatchText;
      t.vars.bg = '';
      t.colors.dim = 'oklch(0.7 0.1 80)';
      t.colors.accent = 'okhsl(80 50% 70%)';
      t.colors.text = '';
      t.colors.toolTitle = 11;
      t.dim = ['dim', 'text'];
    });
    probe('custom', parseClientTheme(raw), options, { raw });
  }
}
const inputErrors = [
  ['too-big', ' '.repeat(128 * 1024 + 1)], ['not-object', '[]'], ['name', clone(t => { t.name = 'a/b'; })],
  ['name-mismatch', JSON.stringify(dark), 'other'], ['unsafe', '{"__proto__":{}}'],
  ['bad-appearance', clone(t => { t.appearance = 1; })], ['bad-dim', clone(t => { t.dim = ['bad']; })],
  ['cycle', clone(t => { t.vars.brand = 'x'; t.vars.x = 'brand'; })], ['unknown-token', clone(t => { t.colors.xyz = ''; })],
  ['missing-token', clone(t => { delete t.colors.border; })], ['bad-color', clone(t => { t.colors.text = 256; })],
  ['invalid-color-syntax', clone(t => { t.colors.text = 'blue'; })], ['unsafe-var', clone(t => { t.vars.constructor = 10; })],
];
for (const [name, raw, expectedName] of inputErrors) {
  try { parseClientTheme(raw, expectedName); throw new Error('unexpected success'); }
  catch (error) { rows.push({ name: `invalid/${name}`, ...(name === 'too-big' ? { spaces: raw.length } : { raw }), expectedName, error: error.message }); }
}
for (const value of ['felan-dark', 'felan-light/felan-dark', 'a/a/a', ' a', 'a/', '.', 'x\\y', 'x\0', '\ufeffx', '𠄢'.repeat(33)]) {
  for (const fn of [themeName, themeSetting]) {
    try { rows.push({ name: fn.name, value, expected: fn(value) }); }
    catch (error) { rows.push({ name: fn.name, value, error: error.message }); }
  }
}
for (const raw of ['alt+x/shift+Alt+y', 'alt+/', 'CTRL+ALT+z', '']) {
  rows.push({ name: 'keys', raw, darwin: process.platform === 'darwin', expected: formatKeyText(raw) });
}
writeFileSync(new URL('theme.jsonl', import.meta.url), rows.map(row => JSON.stringify(row)).join('\n') + '\n');
console.log(`Recorded ${rows.length} theme cases.`);

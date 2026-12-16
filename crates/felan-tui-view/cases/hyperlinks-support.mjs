import { realpathSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4');

const app = new URL('../../../original/apps/felan/', import.meta.url);
const pi = new URL('node_modules/@earendil-works/pi-coding-agent/dist/index.js', app);
const requirePi = createRequire(realpathSync(fileURLToPath(pi)));
(await import(pathToFileURL(requirePi.resolve('chalk')))).default.level = 1;

export const load = path => import(new URL(`dist/${path}.js`, app));
const { setCapabilities: setPiCapabilities, setKeybindings } = await import(new URL('node_modules/@earendil-works/pi-tui/dist/index.js', app));
const { bundledClientThemes, clientMarkdownTheme } = await load('tui/theme');
const { createClientKeybindings } = await load('tui/keybindings');
const { setThemeInstance } = await import(new URL('node_modules/@earendil-works/pi-coding-agent/dist/modes/interactive/theme/theme.js', app));

export function setCapabilities(hyperlinks) {
  setPiCapabilities({ hyperlinks, images: null, trueColor: false });
}

setCapabilities(true);
export const theme = bundledClientThemes().get('felan-dark');
setThemeInstance(theme);
export const markdownTheme = clientMarkdownTheme(() => theme);
export const keys = createClientKeybindings();
setKeybindings(keys);
export const tui = { terminal: { rows: 40 }, requestRender() {} };
export const markdown = [
  '[Read the guide](https://example.test/guide)',
  '<https://example.test/auto>',
  '[Email the team](mailto:team@example.test)',
  '[https://example.test/equal](https://example.test/equal)',
  '- [List link](https://example.test/list)',
  '| Document |\n| --- |\n| [Table link](https://example.test/table) |',
].join('\n\n');

export function renderLinks(component, hyperlinks, width) {
  setCapabilities(hyperlinks);
  component.invalidate?.();
  const lines = component.render(width);
  if (lines.some(line => line.includes('\x1b]8;')) !== hyperlinks) {
    throw new Error(`Missing or unexpected OSC 8 at width ${width}`);
  }
  return lines;
}

export function writeCases(url, cases) {
  writeFileSync(process.argv[2] ?? url, cases.map(row => JSON.stringify(row)).join('\n') + '\n');
  console.log(`Recorded ${cases.length} cases in ${process.argv[2] ?? url.pathname}`);
}

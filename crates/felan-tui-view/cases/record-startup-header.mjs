import { createRequire } from 'node:module';
import { realpathSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const here = new URL('./', import.meta.url);
const dist = new URL('../../../original/apps/felan/dist/', here);
const pi = new URL('../node_modules/@earendil-works/pi-coding-agent/dist/index.js', dist);
const requirePi = createRequire(pathToFileURL(realpathSync(pi)));
const chalk = (await import(pathToFileURL(requirePi.resolve('chalk')))).default;
chalk.level = 1;
const { setCapabilities } = await import(new URL('../node_modules/@earendil-works/pi-tui/dist/index.js', dist));
const { createClientKeybindings } = await import(new URL('tui/keybindings.js', dist));
const { startupHeader, startupPrompts } = await import(new URL('tui/startup-header.js', dist));
const { bundledClientThemes } = await import(new URL('tui/theme.js', dist));
const { FELAN_VERSION } = await import(new URL('version.js', dist));
const keys = createClientKeybindings();
const rows = [];
for (const mode of ['256color', 'truecolor']) {
  setCapabilities({ trueColor: mode === 'truecolor', hyperlinks: false, images: null });
  for (const name of ['felan-dark', 'felan-light']) {
    const theme = bundledClientThemes().get(name);
    for (const quiet of [false, 'header', true]) {
      for (const expanded of [false, true]) {
        rows.push({ kind: 'header', mode, theme: name, quiet, expanded, version: FELAN_VERSION, expected: startupHeader(theme, keys, expanded, quiet) });
      }
      for (const width of [0, 1, 7, 20, 40, 80]) {
        rows.push({ kind: 'prompts', mode, theme: name, quiet, width, expected: startupPrompts(theme, width, quiet) });
      }
    }
  }
}
writeFileSync(new URL('startup-header.json', here), JSON.stringify(rows, null, 2) + '\n');
console.log(`Recorded ${rows.length} startup cases`);

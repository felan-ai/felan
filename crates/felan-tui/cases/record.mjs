import { mkdtemp, mkdir, writeFile, readFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { ClientPreferencesStore } from '../../../original/apps/felan/dist/tui/preferences-store.js';
import { remoteHistoryInput, remoteCompletions } from '../../../original/apps/felan/dist/tui/remote.js';

if (process.versions.node !== '22.23.4') throw new Error('Use Node 22.23.4.');
if (!process.env.HOME?.startsWith('/tmp/') || !process.env.FELAN_AGENT_DIR?.startsWith('/tmp/')) {
  throw new Error('Run with a temporary home and agent directory.');
}
const root = await mkdtemp(join(tmpdir(), 'felan-preferences-'));
const cases = [];
try {
  for (const [name, legacy, stored, patch, keybindingsFile] of [
    ['defaults', undefined, undefined, undefined],
    ['legacy-display', { theme: 'felan-light', editorPaddingX: 2, terminal: { showImages: false }, felanTui: { toolDisplay: 'full', keybindings: { 'app.interrupt': 'alt+c' } } }],
    ['legacy-invalid-display', { editorPaddingX: 4, hideThinkingBlock: true, terminal: { showImages: 'yes' } }],
    ['local-over-legacy', { theme: 'felan-light', editorPaddingX: 2 }, { theme: 'felan-dark', quietStartup: 'header' }],
    ['preserve-unknown-key', undefined, { futureField: { a: 10, c: 'x' } }, { outputPad: 16, fullscreenWheelScrollLines: 5 }],
    ['local-presentation', undefined, { presentation: { askUser: { displayMode: 'overlay' } } }],
    ['legacy-presentation', { extensionConfig: { 'context-view': { displayMode: 'overlay' }, askUser: { singleSelectLayout: 'list' } } }],
    ['legacy-keybindings-trailing-comma', { felanTui: { keybindings: { 'app.model.select': 'f6' } } }, undefined, undefined, '{"app.exit":"ctrl+x",}'],
    ['legacy-keybindings-array', undefined, undefined, undefined, '["ctrl+x"]'],
    ['legacy-keybindings-null', undefined, undefined, undefined, 'null'],
    ['legacy-keybindings-string', undefined, undefined, undefined, '"ctrl+x"'],
    ['legacy-keybindings-with-bom', undefined, undefined, undefined, '\uFEFF{"app.model.select":"f6"}'],
    ['legacy-keybindings-inline-null', { felanTui: { keybindings: null } }, undefined, undefined, '{"app.model.select":"f6"}'],
    ['legacy-keybindings-inline-array', { felanTui: { keybindings: [] } }, undefined, undefined, '{"app.model.select":"f6"}'],
    ['legacy-keybindings-invalid-entry', { felanTui: { keybindings: { 'app.exit': 'ctrl+x' } } }, undefined, undefined, '{"app.model.select":"f6","app.interrupt":false}'],
    ['local-keybindings-skip-legacy-file', undefined, { keybindings: { 'app.model.select': 'f6' } }, undefined, '[]'],
  ]) {
    const path = join(root, name);
    await mkdir(join(path, 'tui'), { recursive: true, mode: 0o700 });
    if (legacy !== undefined) await writeFile(join(path, 'settings.json'), JSON.stringify(legacy), { mode: 0o600 });
    if (stored !== undefined) await writeFile(join(path, 'tui', 'settings.json'), JSON.stringify(stored), { mode: 0o600 });
    if (keybindingsFile !== undefined) await writeFile(join(path, 'keybindings.json'), keybindingsFile, { mode: 0o600 });
    const store = new ClientPreferencesStore(path);
    await store.load();
    const values = store.values;
    const warnings = store.warnings;
    let persisted;
    if (patch !== undefined) {
      await store.update(patch);
      persisted = await readFile(join(path, 'tui', 'settings.json'), 'utf8');
    }
    cases.push({ name, legacy, stored, patch, keybindingsFile, values, warnings, persisted });
  }
  const remote = {
    history: ['', '   /remote login\nsecret  ', '/remote login', '/remote logins', '/remote  login URL', '/remote\uFEFFlogin x', '/remote share all'].map(input => [input, remoteHistoryInput(input)]),
    completions: ['', 's', 'share o', 'off', 'Open'].map(prefix => [prefix, remoteCompletions(prefix)]),
  };
  const recording = new URL('./application.json', import.meta.url);
  await writeFile(process.argv[2] ?? recording, JSON.stringify({ cases, remote }, null, 2) + '\n');
  console.log(`Recorded ${cases.length + remote.history.length + remote.completions.length} cases.`);
} finally {
  await rm(root, { recursive: true, force: true });
}

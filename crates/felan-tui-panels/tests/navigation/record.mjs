import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4');
const app = new URL('../../../../original/apps/felan/', import.meta.url);
const load = path => import(new URL(`dist/${path}.js`, app));
const { bundledClientThemes } = await load('tui/theme');
const { TasksOverlay } = await load('tui/renderers/tasks/tasks-overlay');
const { ProcessViewPanel } = await load('tui/renderers/processes/process-view');
const { SavingsPanel } = await load('tui/renderers/savings/panel');
const { readSavingsDashboard } = await load('savings/data');
const { setCapabilities } = await import(new URL('node_modules/@earendil-works/pi-tui/dist/index.js', app));
const pi = new URL('node_modules/@earendil-works/pi-coding-agent/dist/index.js', app);
const requirePi = createRequire(pathToFileURL(realpathSync(pi)));
(await import(pathToFileURL(requirePi.resolve('chalk')))).default.level = 1;
setCapabilities({ trueColor: true, hyperlinks: false });

const themeName = 'felan-dark';
const theme = bundledClientThemes().get(themeName);
const inputs = new Map(readFileSync(new URL('../../cases/panels.jsonl', import.meta.url), 'utf8').trim().split('\n')
  .map(line => JSON.parse(line)).map(row => [row.name, row.input]));
const input = name => inputs.get(`${name}/${themeName}/80`);
const tasks = input('tasks/list');
const taskDetails = input('tasks/detail');
const processes = input('process/view');
const processDetails = input('process/document');
const savings = input('savings/long');
const out = [];
const noop = () => {};
const up = '\x1b[A', down = '\x1b[B', end = '\x1b[F', back = '\x7f';
const enter = '\r', tab = '\t', escape = '\x1b';

function mount(panel, source, navigation, choose, done) {
  switch (panel) {
    case 'tasks': {
      const component = new TasksOverlay(undefined, theme, () => choose('close'), noop, undefined, 'inline',
        { initial: navigation }, { source, action: choose });
      return [component, () => component.snapshotNavigation()];
    }
    case 'process': {
      const component = new ProcessViewPanel(undefined, theme, noop, noop, navigation,
        { source, action: choose, dismiss: () => choose('close') });
      return [component, () => component.navigation];
    }
    case 'savings': {
      const dashboard = readSavingsDashboard(source.data);
      const state = navigation ?? { tab: dashboard.initialTab, range: dashboard.initialRange, scroll: {}, selected: 0 };
      const component = new SavingsPanel(source, dashboard, state, theme, () => 18, noop, done);
      return [component, () => state];
    }
    default: throw new Error(`Unknown panel ${panel}`);
  }
}

function remount(name, panel, source, keys, previous, previousKeys) {
  const width = 80;
  const input = { ...source, revision: source.revision + 1 };
  const [before, snapshot] = mount(panel, previous, undefined, noop, noop);
  before.render(width);
  for (const key of previousKeys) {
    before.handleInput(key);
    before.render(width);
  }
  before.dispose?.();
  const results = [];
  const [after] = mount(panel, input, snapshot(), (id, item) => results.push([id ?? null, item ?? null]),
    value => results.push(value ?? null));
  const frames = [after.render(width)];
  for (const key of keys) {
    after.handleInput(key);
    frames.push(after.render(width));
  }
  after.dispose?.();
  const pool = [...new Set(frames.flat())];
  out.push({ name: `${panel}/${name}/${themeName}/${width}`, panel, theme: themeName, width, input, keys,
    settings: { seedNavigation: { input: previous, keys: previousKeys } },
    expected: { pool, frames: frames.map(frame => frame.map(line => pool.indexOf(line))), results } });
}

const [first, second, third, ...rest] = tasks.items;
remount('remount-reordered', 'tasks', { ...tasks, items: [second, ...rest, third, first] }, [enter], tasks, [down, down, 'r']);
remount('remount-missing', 'tasks', { ...tasks, items: [third, ...rest] }, [enter], tasks, [down, 'r']);
remount('remount-content-offset', 'tasks', taskDetails, [up, back], taskDetails, [down, down, 'r']);
remount('remount-reordered', 'process', { ...processes, items: [...processes.items].reverse() }, [enter], processes, [down, 'r']);
remount('remount-missing', 'process', { ...processes, items: processes.items.slice(2) }, [enter], processes, [down, 'r']);
remount('remount-new-scope', 'process', { ...processes, actions: processes.actions.filter(action => action.id !== 'recent') }, [enter], processes, [down, 'h']);
remount('remount-output-offset', 'process', processDetails, [up, back], processDetails, [down, down, 'r']);
const dashboard = readSavingsDashboard(savings.data);
const savingsWithRange = initialRange => ({ ...savings, data: { dashboard: JSON.stringify({ ...dashboard, initialTab: 'overview', initialRange }) } });
const earlierSavings = savingsWithRange('90d');
const refreshedSavings = savingsWithRange('30d');
remount('remount-session-selection', 'savings', refreshedSavings, [up, enter], earlierSavings, [tab, tab, 'r', end, up, 'R']);
remount('remount-session-detail', 'savings', refreshedSavings, [escape], earlierSavings, [tab, tab, 'r', end, up, enter, 'R']);

const target = process.argv[2] ?? new URL('frames.jsonl', import.meta.url);
writeFileSync(target, `${out.map(row => JSON.stringify(row)).join('\n')}\n`);
console.log(`Recorded ${out.length} navigation cases and ${out.reduce((n, row) => n + row.expected.frames.length, 0)} frames.`);

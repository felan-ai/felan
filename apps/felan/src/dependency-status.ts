import type { Theme } from '@earendil-works/pi-coding-agent';
import type { SetupStart, SetupStatus } from '@felan-ai/session-protocol';
import {
  Key,
  Loader,
  matchesKey,
  stripTerminalSequences,
  truncateToWidth,
  visibleWidth,
  wrapTextWithAnsi,
  type Component,
  type KeybindingsManager,
  type TUI,
} from '@earendil-works/pi-tui';

type Dependency = SetupStatus['dependencies'][number];
export type DependencyChoice = Extract<SetupStart, { kind: 'dependencies' }>['choices'][number];

const INLINE_CONTROL_CHARACTERS = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/gu;
const FELAN_INSTALL_FRAMES = ['⠐◉ ', '⠈◉ ', ' ◉⠁', ' ◉⠂', ' ◉⠄', '⠠◉ '];
const FELAN_INSTALL_INTERVAL_MS = 120;

export class DependencyInstallProgressLoader extends Loader {
  constructor(tui: TUI, theme: Theme, message: string) {
    super(
      tui,
      (text) => theme.fg('accent', text),
      (text) => theme.fg('muted', text),
      message,
      {
        frames: FELAN_INSTALL_FRAMES.map((frame) => theme.fg('accent', frame)),
        intervalMs: FELAN_INSTALL_INTERVAL_MS,
      },
    );
  }

  dispose(): void {
    this.stop();
  }
}

function status(row: Dependency, policy: SetupStatus['dependencyInstalls']): { glyph: string; color: 'muted' | 'accent' | 'success' | 'warning'; text: string } {
  const pending = (text: string) => ({ glyph: '○', color: 'muted' as const, text });
  const ready = (text: string) => ({ glyph: '✓', color: 'success' as const, text });
  const warning = (text: string) => ({ glyph: '!', color: 'warning' as const, text });
  if (!row.enabled) return { glyph: '–', color: 'muted', text: 'turned off' };
  if (row.installing) return { glyph: '…', color: 'accent', text: 'installing…' };
  if (row.available && row.source === 'managed') return ready('installed by Felan');
  if (row.available && row.source === 'path') return ready('found on PATH');
  if (row.available && !row.installable) return ready('nothing to install');
  if (row.available) return ready('ready');
  if (row.failure !== undefined) return warning(row.failure);
  if (policy === 'deny' && row.timing) return pending('not installed; installs are turned off for this host');
  if (!row.installable) return pending(row.reason ? `unavailable: ${row.reason}` : 'unavailable');
  if (policy === 'ask') return pending('asks before installing');
  if (policy === 'allow' && row.timing === 'first-use') return pending('installs on first use');
  if (policy === 'allow' && row.timing === 'start') return pending('installs when Felan starts');
  return pending('not installed');
}

const actions = [
  { key: 'i', label: 'install now', action: 'install', valid: (row: Dependency) => row.installable && !row.available && !row.installing },
  { key: 'r', label: 'retry', action: 'install', valid: (row: Dependency) => row.failure !== undefined && row.installable },
  { key: 'd', label: 'turn off', action: 'disable', valid: (row: Dependency) => row.enabled },
  { key: 'e', label: 'turn on', action: 'enable', valid: (row: Dependency) => !row.enabled },
] as const;

export class DependencyStatusView implements Component {
  private selectedIndex = 0;
  private offset = 0;

  constructor(private catalog: SetupStatus, selectedId: string | undefined, private readonly theme: () => Theme,
    private readonly keys: Pick<KeybindingsManager, 'matches'>,
    private readonly viewportHeight: () => number, private readonly requestRender: () => void,
    private readonly done: (choice: DependencyChoice | undefined) => void) {
    this.select(selectedId);
  }

  update(catalog: SetupStatus): void {
    const selectedId = this.catalog.dependencies[this.selectedIndex]?.id;
    this.catalog = catalog; this.select(selectedId); this.requestRender();
  }

  invalidate(): void {}

  render(width: number): string[] {
    if (width <= 0) return [];
    const theme = this.theme(); const { dependencies, dependencyInstalls } = this.catalog;
    const selected = dependencies[this.selectedIndex];
    const shortcuts = selected ? actions.filter(action => action.valid(selected)).map(action => `${action.key} ${action.label}`) : [];
    const footer = wrapTextWithAnsi(theme.fg('muted', [...shortcuts, ...(dependencies.length > 1 ? ['↑↓ move'] : []), 'Esc close'].join(' · ')), width);
    const title = theme.fg('accent', theme.bold('Add-ons'));
    if (!selected) return [title, theme.fg('muted', 'No add-ons are available.'), ...footer].map(line => truncateToWidth(line, width, '…'));

    const rows = dependencies.map(row => ({ purpose: inlineText(row.purpose ?? row.label), name: inlineText(`${row.label}${row.version ? ` ${row.version}` : ''}`),
      state: status(row, dependencyInstalls) }));
    const columnSpace = Math.max(0, width - 8);
    const purposeWidth = rows.reduce((max, row) => Math.max(max, Math.min(visibleWidth(row.purpose), Math.floor(columnSpace * 0.4))), 0);
    const nameWidth = rows.reduce((max, row) => Math.max(max, Math.min(visibleWidth(row.name), Math.floor(columnSpace * 0.3))), 0);
    const count = Math.max(1, this.viewportHeight() - footer.length - 1);
    this.offset = Math.max(0, Math.min(this.offset, this.selectedIndex, rows.length - count), this.selectedIndex - count + 1);
    const lines = rows.slice(this.offset, this.offset + count).map(({ purpose, name, state }, index) => {
      const active = this.offset + index === this.selectedIndex;
      const pointer = active ? theme.fg('accent', '→') : ' ';
      const text = theme.fg(active ? 'accent' : 'text', truncateToWidth(purpose, purposeWidth, '…', true));
      return `${pointer} ${theme.fg(state.color, state.glyph)} ${text}  ${truncateToWidth(name, nameWidth, '…', true)}  ${theme.fg('muted', inlineText(state.text))}`;
    });
    return [title, ...lines, ...footer].map(line => truncateToWidth(line, width, '…'));
  }

  handleInput(data: string): void {
    if (this.keys.matches(data, 'tui.select.cancel') || matchesKey(data, Key.escape)) { this.done(undefined); return; }
    const { dependencies } = this.catalog; const row = dependencies[this.selectedIndex];
    if (!row) return;
    const step = this.keys.matches(data, 'tui.select.up') || matchesKey(data, Key.up) ? -1
      : this.keys.matches(data, 'tui.select.down') || matchesKey(data, Key.down) ? 1 : 0;
    if (step) {
      this.selectedIndex = (this.selectedIndex + dependencies.length + step) % dependencies.length;
      this.requestRender(); return;
    }
    const action = actions.find(action => matchesKey(data, action.key) && action.valid(row));
    if (action) this.done({ id: row.id, action: action.action });
  }

  private select(id?: string): void {
    const index = this.catalog.dependencies.findIndex(row => row.id === id);
    this.selectedIndex = index < 0 ? 0 : index;
  }
}

function inlineText(value: string): string {
  return stripTerminalSequences(value)
    .replace(INLINE_CONTROL_CHARACTERS, ' ')
    .replace(/\s+/gu, ' ')
    .trim();
}

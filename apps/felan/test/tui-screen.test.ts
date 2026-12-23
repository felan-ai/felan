import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { initTheme } from '@earendil-works/pi-coding-agent';
import { TuiAltScreen, setKeybindings, stripTerminalSequences, Text, type ProgramStatus, type Terminal } from '@earendil-works/pi-tui';
import { afterEach, expect, it, vi } from 'vitest';
import { SessionClient } from '../src/client/client.js';
import { TuiSessionController } from '../src/tui/controller.js';
import { createClientKeybindings } from '../src/tui/keybindings.js';
import { DaemonTuiScreen } from '../src/tui/screen.js';
import { createGenericTuiDriver } from '../src/tui/generic-ui.js';
import { createPresentationUi } from '../src/tui/presentation-ui.js';
import { defaultClientTheme } from '../src/tui/theme.js';
import { FakeTransport, snapshot } from './client-fixtures.js';
import { OWN_DEVICE, type AttachmentState } from '../src/client/sessions.js';
import type { Message } from '@felan-ai/session-protocol';

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); vi.restoreAllMocks(); vi.useRealTimers(); });

function fixture() {
  initTheme('dark', false); setKeybindings(createClientKeybindings());
  const directory = mkdtempSync(join(tmpdir(), 'tui-screen-'));
  cleanups.push(() => rm(directory, { recursive: true, force: true }));
  const transport = new FakeTransport();
  const client = new SessionClient({ target: { kind: 'isolated', directory, namespaceId: 'screen-test' },
    kind: 'tui', clientVersion: 'fixture', connector: transport.connector, retries: 0 });
  const controller = new TuiSessionController(client);
  const terminal = new TestTerminal(); const tui = new TuiAltScreen(terminal);
  let release!: () => void;
  const waiting = new Promise<void>(resolve => { release = resolve; });
  const preferences = vi.fn(async () => { await waiting; return false; });
  const login = vi.fn(async () => false);
  const screen = new DaemonTuiScreen(controller, tui, { cwd: '/unused', exit: vi.fn(), preferences, login });
  const submit = vi.spyOn(screen, 'submit');
  tui.setLayoutRoot(screen.component); screen.focus(); tui.start();
  cleanups.push(async () => { release(); await screen.dispose(); tui.stop(); await controller.dispose(); });
  terminal.input('/settings'); terminal.input('\r');
  expect(preferences).toHaveBeenCalledOnce();
  const first = submit.mock.results[0]!.value as Promise<void>;
  return { terminal, screen, submit, login, release, first, transport, controller, tui };
}

it('retains an explicit submission while the previous local action settles', async () => {
  const f = fixture();
  f.terminal.input('\x03'); f.terminal.input('/login'); f.terminal.input('\r');
  expect(f.login).not.toHaveBeenCalled(); expect(f.submit).toHaveBeenCalledTimes(1);
  f.release(); await f.first;
  await vi.waitFor(() => expect(f.login).toHaveBeenCalledOnce());
  expect(f.submit).toHaveBeenCalledTimes(2);
  expect(f.screen.editor.getExpandedText()).toBe('');
  expect(f.transport.requests).toHaveLength(0);
});

const storedAttachment: NonNullable<AttachmentState['stored']> = {
  host: { name: '\x1b[31mBuild laptop\x1b[0m\n upstairs', kind: 'workstation', status: 'offline' }, readOnly: 'offline',
  partial: true, unavailable: ['cwd', 'catalog', 'branch', 'policy', 'model'], unreadable: { newer: true, invalid: true },
};

it.each(['/agents child', '/processes', '/context', '/prompt-history'])('keeps the editor draft when %s is refused on a stored session', async command => {
  const f = fixture(); f.release(); await f.first;
  vi.spyOn(f.controller, 'stored', 'get').mockReturnValue(storedAttachment);
  f.screen.editor.setText(command);
  f.terminal.input('\r'); await f.submit.mock.results.at(-1)!.value;
  expect(f.controller.notice).toBe(OWN_DEVICE);
  expect(f.screen.editor.getExpandedText()).toBe(command);
  expect(f.transport.requests).toEqual([]);
});

it('shows the chosen host while opening a stored session, without a local daemon warning', () => {
  const f = fixture();
  f.controller.openingStored = 'Cloud worker'; f.controller.setNotice('');
  f.tui.renderNow(true);
  const text = stripTerminalSequences(f.tui.getScreenLines().join('\n'));
  expect(text.match(/Connecting to Cloud worker…/gu)).toHaveLength(1);
  expect(text).not.toContain('Daemon disconnected');
  expect(text).not.toContain('No session attached');
});

it('shows stored history and host status once and keeps the viewport on the old text after /history prepends', async () => {
  const f = fixture(); f.release(); await f.first;
  const read = () => { f.tui.renderNow(true); return f.tui.getScreenLines().map(stripTerminalSequences); };
  const message = (id: string): Message => ({ id, role: 'user', timestamp: 1, content: [{ type: 'text', text: id }] });
  const retained = Array.from({ length: 25 }, (_, index) => message(`Retained message ${index}`));
  const initial = snapshot();
  initial.history = { ...initial.history, cursor: 'stored:25', entries: retained };
  const history = vi.spyOn(f.controller, 'history', 'get').mockReturnValue(retained);
  const older = vi.spyOn(f.controller, 'hasOlderHistory', 'get').mockReturnValue(true);
  vi.spyOn(f.controller, 'snapshot', 'get').mockReturnValue(initial);
  const stored = vi.spyOn(f.controller, 'stored', 'get').mockReturnValue(storedAttachment);
  f.controller.setNotice(''); read(); f.screen.scroll.scrollToStart();
  const first = read().join('\n').replace(/\s+/gu, ' ');
  const hint = 'Older messages are available. Use /history to load them.';
  expect(first.indexOf(hint)).toBeGreaterThanOrEqual(0);
  expect(first.indexOf(hint)).toBeLessThan(first.indexOf('Retained message 0'));
  expect(first.match(/Host: Build laptop upstairs/gu)).toHaveLength(1);
  expect(first).toContain('Read-only: the host is offline.');
  expect(first).toContain('Some session data is missing.');
  expect(first).toContain('Some content needs a newer Felan.');
  expect(first).toContain('Some content could not be read.');
  expect(first).not.toContain('! bash');

  f.screen.scroll.scrollTo(20, { disableFollow: true });
  const before = read().slice(0, 5);
  expect(before.join('\n')).toContain('Retained message');
  vi.spyOn(f.controller, 'loadHistory').mockImplementation(async () => {
    history.mockReturnValue([...Array.from({ length: 8 }, (_, index) => message(`Older message ${index}`)), ...retained, message('Appended reply')]);
    older.mockReturnValue(false); f.controller.setNotice('');
  });
  await f.screen.submit('/history');
  expect(read().slice(0, 5)).toEqual(before);
  expect(f.screen.scroll.isFollowingEnd).toBe(false);
  f.screen.scroll.scrollToStart();
  expect(read().join('\n')).not.toContain(hint);
  expect(read().join('\n')).toContain('Older message 0');
  stored.mockReturnValue(undefined); f.controller.setNotice('');
  expect(read().join('\n')).not.toContain('Build laptop');
});

it('completes a later-line file path through the editor Tab and selection keys', async () => {
  const cwd = await mkdtemp(join(tmpdir(), 'tui-editor-autocomplete-'));
  await writeFile(join(cwd, 'example.ts'), 'export {};\n');
  const transport = new FakeTransport();
  const client = new SessionClient({ target: { kind: 'isolated', directory: cwd, namespaceId: 'autocomplete-screen-test' },
    kind: 'tui', clientVersion: 'fixture', connector: transport.connector, retries: 0 });
  const controller = new TuiSessionController(client);
  vi.spyOn(controller, 'snapshot', 'get').mockReturnValue({ ...snapshot(), cwd });
  const terminal = new TestTerminal(); const tui = new TuiAltScreen(terminal);
  const screen = new DaemonTuiScreen(controller, tui, { cwd, exit: vi.fn() });
  tui.setLayoutRoot(screen.component); screen.focus(); tui.start();
  cleanups.push(async () => { await screen.dispose(); tui.stop(); await controller.dispose(); await rm(cwd, { recursive: true, force: true }); });

  screen.editor.setText('Review this file:\nexa'); terminal.input('\t');
  await vi.waitFor(() => {
    tui.renderNow(true);
    expect(stripTerminalSequences(tui.getScreenLines().join('\n'))).toContain('example.ts');
  });
  expect(screen.editor.getExpandedText()).toBe('Review this file:\nexample.ts');
  terminal.input('\x1b');
  expect(tui.hasOverlay()).toBe(false);
});

it.each(['edit', 'clear'] as const)('does not submit stale input after a queued command is %sed', async change => {
  const f = fixture();
  f.terminal.input('\x03'); f.terminal.input('/login'); f.terminal.input('\r');
  f.terminal.input(change === 'edit' ? ' changed' : '\x03');
  f.release(); await f.first;
  expect(f.login).not.toHaveBeenCalled(); expect(f.submit).toHaveBeenCalledTimes(1);
  expect(f.screen.editor.getExpandedText()).toBe(change === 'edit' ? ' changed' : '');
  expect(f.transport.requests).toHaveLength(0);
});

it('shows notices and notifications once as transcript lines instead of pinning them', () => {
  const f = fixture(); const state = snapshot();
  state.presentation.push({ id: 'warning', kind: 'notification', level: 'warning', text: 'Memory processing disabled' });
  vi.spyOn(f.controller, 'snapshot', 'get').mockReturnValue(state);
  const render = () => { f.tui.renderNow(true); return stripTerminalSequences(f.tui.getScreenLines().join('\n')); };
  const count = (text: string) => render().split(text).length - 1;
  f.controller.setNotice(''); f.controller.setNotice('Model: first');
  expect(render()).toContain('Warning: Memory processing disabled'); expect(render()).toContain('Model: first');
  f.controller.setNotice('Model: second'); f.controller.setNotice('');
  expect(render()).not.toContain('Model: first'); expect(count('Model: second')).toBe(1);
  expect(count('Memory processing disabled')).toBe(1);
  state.presentation[0] = { id: 'warning', kind: 'notification', level: 'warning', text: 'A new warning' };
  f.controller.setNotice('');
  expect(count('Memory processing disabled')).toBe(1); expect(count('Warning: A new warning')).toBe(1);
  expect(f.screen.transcript.render(100).map(stripTerminalSequences).join('\n')).toContain('Warning: A new warning');
  state.presentation.length = 0; f.controller.setNotice('');
  state.presentation.push({ id: 'warning', kind: 'notification', level: 'warning', text: 'A new warning' });
  f.controller.setNotice('');
  expect(count('Warning: A new warning')).toBe(1);
});

it('omits the no-session warning while startup creates the first session, and shows it once startup has ended without one', () => {
  const f = fixture();
  vi.spyOn(f.controller.client, 'status', 'get').mockReturnValue('ready');
  vi.spyOn(f.controller, 'snapshot', 'get').mockReturnValue(undefined as never);
  const starting = vi.spyOn(f.controller, 'starting', 'get').mockReturnValue(true);
  const render = () => { f.tui.renderNow(true); return stripTerminalSequences(f.tui.getScreenLines().join('\n')); };
  f.controller.setNotice('');
  expect(render()).not.toContain('No session attached');
  starting.mockReturnValue(false);
  f.controller.setNotice('');
  expect(render()).toContain('No session attached. Use /new or /sessions.');
});

it('uses the activity slot for reconnecting and retains the editor while the session snapshot stays visible', () => {
  const f = fixture();
  const state = { status: 'live', snapshot: { ...snapshot(), run: { state: 'running' as const } } } as const;
  vi.spyOn(f.controller, 'state', 'get').mockReturnValue(state as never);
  const connection = vi.spyOn(f.controller.client, 'status', 'get').mockReturnValue('ready');
  const retry = vi.spyOn(f.controller.client, 'reconnection', 'get').mockReturnValue(undefined);
  f.controller.setNotice('');
  const render = () => { f.tui.renderNow(true); return stripTerminalSequences(f.tui.getScreenLines().join('\n')); };
  expect(render()).toContain('Working');
  f.screen.editor.setText('draft');
  connection.mockReturnValue('disconnected');
  retry.mockReturnValue({ attempt: 1, retryAt: Date.now() + 1_000 });
  f.controller.setNotice('');
  expect(render()).toContain('Reconnecting…');
  expect(render()).not.toContain('Daemon disconnected');
  expect(f.screen.editor.getExpandedText()).toBe('draft');
  retry.mockReturnValue(undefined);
  f.controller.setNotice('');
  expect(render()).toContain('Use /reconnect to retry');
  expect(render()).not.toContain('Reconnecting…');
  connection.mockReturnValue('ready');
  f.controller.setNotice('');
  expect(render()).toContain('Working');
  expect(render()).not.toContain('Reconnecting…');
});

it('places the active subagent rail below the status footer while retaining keyboard navigation', () => {
  const f = fixture();
  f.screen.setFooter(new Text('Status footer'));
  f.screen.setExecutions([{ id: 'child', session: 'child', parent: 'session', root: 'session', label: 'general',
    state: 'running', kind: 'child', createdAt: new Date().toISOString(), description: 'Subagent task' }]);
  const lines = stripTerminalSequences(f.screen.component.render(100).join('\n'));
  expect(lines).toContain('general');
  expect(lines.indexOf('Status footer')).toBeLessThan(lines.indexOf('general'));
  f.terminal.input('\x1b[B');
  expect(f.screen.editor.isRailFocused()).toBe(true);
  f.terminal.input('\x1b[A');
  expect(f.screen.editor.isRailFocused()).toBe(false);
});

class TestTerminal implements Terminal {
  columns = 100; rows = 24; kittyProtocolActive = false;
  input: (data: string) => void = () => {};
  start(input: (data: string) => void): void { this.input = input; }
  stop(): void {}
  async drainInput(): Promise<void> {}
  write(_data: string): void {}
  moveBy(_lines: number): void {}
  hideCursor(): void {}
  showCursor(): void {}
  clearLine(): void {}
  clearFromCursor(): void {}
  clearScreen(): void {}
  setTitle(_title: string): void {}
  setProgress(_active: boolean): void {}
  setProgramStatus(_status: ProgramStatus): void {}
}

it('pages the generic reader on the alternate screen without scrolling the transcript', async () => {
  const f = fixture(); f.release(); await f.first;
  f.controller.setNotice(Array.from({ length: 60 }, (_, index) => `Transcript ${index}`).join('\n'));
  const ui = createPresentationUi(f.tui, f.screen.dialogs, defaultClientTheme(), createClientKeybindings(), vi.fn());
  const driver = createGenericTuiDriver(ui);
  const pending = driver.display(Array.from({ length: 60 }, (_, index) => `Reader line ${index + 1}`).join('  \n'), new AbortController().signal);
  f.tui.renderNow(true);
  expect(f.tui.hasOverlay()).toBe(false);
  const reader = f.tui.getFocusedComponent()!;
  const text = () => stripTerminalSequences(reader.render(100).join('\n'));
  const initial = text(); const scrollTop = f.screen.scroll.scrollTop;
  expect(initial).toContain('Reader line 1'); expect(initial).not.toContain('Reader line 60');
  f.terminal.input('\x1b[6~'); f.tui.renderNow(true);
  expect(text()).not.toBe(initial);
  expect(text()).toContain('Reader line 19');
  expect(f.screen.scroll.scrollTop).toBe(scrollTop);
  f.terminal.input('\x1b[5~'); f.tui.renderNow(true);
  expect(text()).toBe(initial);
  expect(f.screen.scroll.scrollTop).toBe(scrollTop);
  for (let page = 0; page < 4; page++) f.terminal.input('\x1b[6~');
  expect(text()).toContain('Reader line 60');
  f.terminal.input('\r'); await pending;
});

import { mkdir, mkdtemp, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { backgroundAnsi, parseColor, setKittyProtocolActive, stripTerminalSequences, TuiAltScreen, visibleWidth, type Terminal } from '@earendil-works/pi-tui';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { bundledClientThemes, defaultClientTheme, systemClientTheme } from '../../src/tui/theme.js';
import type { VoiceCommand, VoiceEngineHandle, VoiceStatus } from '@felan-ai/voice-app/client';
import { runVoiceTerminal } from '../../src/voice/terminal/index.js';
import { renderVoice } from '../../src/voice/terminal/view.js';

const ready: VoiceStatus = {
  phase: 'off', mode: 'idle', micMuted: true,
  settings: { provider: 'openai-codex', model: 'gpt-live-1.1-codex', key: 'f8', updates: 'immediate' },
  sessions: [], captions: [],
};
const theme = defaultClientTheme();
const render = (status: VoiceStatus, width: number, rows: number, kitty = true) => renderVoice(status, width, rows, kitty, theme);
const plain = (screen: string[]) => screen.map(stripTerminalSequences);

describe('voice terminal view', () => {
  it.each([
    ['off', 'idle', '○', 'Voice ready', 'dim', 'text', 'border', 'F8 hold to talk · double-tap F8 call', 'F8 press to talk · double-tap F8 call'],
    ['connecting', 'call', '◌', 'Connecting…', 'muted', 'muted', 'dim', ''],
    ['listening', 'idle', '○', 'Voice ready', 'dim', 'text', 'border', 'F8 hold to talk · double-tap F8 call', 'F8 press to talk · double-tap F8 call'],
    ['listening', 'push-to-talk', '◉', 'Listening', 'accent', 'accent', 'accent', 'release F8 send', 'F8 mute'],
    ['listening', 'call', '◉', 'In a call · listening', 'accent', 'accent', 'accent', 'double-tap F8 end call'],
    ['speaking', 'push-to-talk', '◉', 'Felan is speaking', 'mdLink', 'mdLink', 'mdLink', 'F8 interrupt'],
    ['speaking', 'call', '◉', 'In a call · Felan is speaking', 'mdLink', 'mdLink', 'mdLink', 'talk to interrupt · double-tap F8 end call'],
  ] as const)('renders %s/%s with the right glyph, phrase, rules and hints', (phase, mode, glyph, phrase, glyphColor, color, ruleColor, kittyHints, legacyHints) => {
    const status = { ...ready, phase, mode };
    for (const [kitty, hints] of [[true, kittyHints], [false, legacyHints ?? kittyHints]] as const) {
      const rule = theme.fg(ruleColor, '─'.repeat(90));
      const foot = render(status, 90, 12, kitty).slice(-4);
      const controls = hints ? `${hints} · q quit` : 'q quit';
      expect(foot.slice(0, 3)).toEqual([rule, ` ${theme.fg(glyphColor, glyph)} ${theme.fg(color, phrase)}`, rule]);
      expect(plain(foot).at(-1)).toBe(` ${controls}`);
      expect(plain(render(status, 90, 11, kitty)).at(-1)).toBe(` ${glyph} ${phrase}  ${controls}`);
    }
  });

  it('renders the themed 80×22 reference screen', () => {
    const screen = render({ ...ready, phase: 'listening', mode: 'call', focus: 'auth', notice: 'Updates waiting.', sessions: [
      { session: 'auth', title: 'auth-flow', state: 'working', detail: 'Checking Safari' },
      { session: 'billing', title: 'billing', state: 'waiting', detail: 'Keep the cache?' },
      { session: 'memory', title: 'memory', state: 'idle' },
    ], captions: [
      { id: '1', speaker: 'user', text: 'Have auth check Safari too.', final: true },
      { id: '2', speaker: 'action', text: 'Steered auth-flow.', final: true },
      { id: '3', speaker: 'felan', text: 'On it. I asked auth-flow to check Safari too.', final: true },
    ] }, 80, 22);
    const blankUser = ' '.repeat(80);
    const rule = '─'.repeat(80);
    expect(plain(screen)).toEqual([
      '', ' ◉  Felan Voice', '    GPT-Live via Codex login · audio → OpenAI', '',
      ' Sessions  1 needs you · 1 working · 1 idle', ' ● billing    needs you  Keep the cache?',
      ' ● auth-flow  working    Checking Safari', ' ○ memory     idle', '',
      blankUser, ' Have auth check Safari too.'.padEnd(80), blankUser, '', ' → Steered auth-flow.', '',
      ' On it. I asked auth-flow to check Safari too.', '', ' Updates waiting.',
      rule, ' ◉ In a call · listening', rule, ' double-tap F8 end call · q quit',
    ]);
    expect(screen[1]).toBe(theme.fg('accent', ' ◉  Felan Voice'));
    expect(screen[5]).toContain(theme.fg('warning', '●'));
    expect(screen[5]).toContain(theme.fg('warning', 'needs you'));
    expect(screen[6]).toContain(theme.fg('accent', 'auth-flow'));
    for (const row of screen.slice(9, 12)) {
      expect(row.startsWith(theme.getBgAnsi('userMessageBg'))).toBe(true);
      expect(visibleWidth(row)).toBe(80);
    }
    expect(screen[10]).toContain(theme.fg('userMessageText', 'Have auth check Safari too.'));
    expect(screen[18]).toBe(theme.fg('accent', rule));
    expect(screen[20]).toBe(theme.fg('accent', rule));
    expect(screen[21]).toBe(` ${theme.fg('muted', 'double-tap F8')} ${theme.fg('dim', 'end call')}`
      + `${theme.fg('muted', ' · ')}${theme.fg('muted', 'q')} ${theme.fg('dim', 'quit')}`);
  });

  it('uses the right Option label and hold hints even without Kitty', () => {
    const status = { ...ready, settings: { ...ready.settings!, key: 'right-option' } };
    expect(plain(render(status, 90, 12, false)).at(-1)).toBe(' right ⌥ hold to talk · double-tap right ⌥ call · q quit');
    expect(plain(render({ ...status, phase: 'listening', mode: 'push-to-talk' }, 90, 12, false)).at(-1)).toBe(' release right ⌥ send · q quit');
  });

  it('keeps state order stable, aligns visible titles, and counts all sessions', () => {
    const sessions: VoiceStatus['sessions'] = [
      { session: 'idle1', title: 'Idle A', state: 'idle' },
      { session: 'work1', title: 'Work A', state: 'working' },
      { session: 'idle2', title: 'Idle B', state: 'idle' },
      { session: 'wait1', title: '等待', state: 'waiting', detail: 'A slow query or a long question' },
      { session: 'wait2', title: 'Waiting on a long response', state: 'waiting' },
      { session: 'work2', title: 'Work B', state: 'working' },
      { session: 'idle3', title: 'Idle C', state: 'idle' },
      { session: 'idle4', title: 'A hidden title must not be used for layout', state: 'idle' },
    ];
    const status = { ...ready, focus: 'work2', sessions };
    const screen = render(status, 60, 30);
    expect(plain(screen.slice(4, 12))).toEqual([
      ' Sessions  2 needs you · 2 working · 4 idle',
      ' ● 等待                   needs you  A slow query or a long…',
      ' ● Waiting on a long re…  needs you',
      ' ● Work A                 working',
      ' ● Work B                 working',
      ' ○ Idle A                 idle',
      '   +3 more', '',
    ]);
    expect(screen[8]).toContain(theme.fg('accent', 'Work B'));
    expect(plain(render({ ...status, sessions: sessions.slice(0, 1) }, 65, 12))[1]).toBe(' Sessions  1 idle');
    expect(plain(render(status, 60, 5)).slice(1, 3)).toEqual([' Sessions  2 needs you · 2 working · 4 idle', '   +8 more']);
  });

  it('wraps and clips the oldest lines first without inserting gaps between consecutive actions', () => {
    const status: VoiceStatus = { ...ready, captions: [
      { id: '1', speaker: 'user', text: 'An old caption that has already scrolled away', final: true },
      { id: '2', speaker: 'action', text: 'Action one.', final: true },
      { id: '3', speaker: 'action', text: 'Action two.', final: true },
      { id: '4', speaker: 'felan', text: 'Now check Safari too.', final: false },
    ] };
    expect(plain(render(status, 17, 8)).slice(3, -1)).toEqual([' → Action two.', '', ' Now check Safari', ' too.']);
    expect(plain(render(status, 17, 9)).slice(3, -1)).toEqual([' → Action one.', ' → Action two.', '', ' Now check Safari', ' too.']);
  });

  it('colors every wrapped row of a user caption independently', () => {
    const status: VoiceStatus = { ...ready, captions: [{ id: '1', speaker: 'user', text: 'Auth check Safari too.', final: false }] };
    const screen = render(status, 13, 11);
    const blankUser = theme.bg('userMessageBg', ' '.repeat(13));
    expect(screen.slice(-5, -1)).toEqual([
      blankUser,
      theme.bg('userMessageBg', ` ${theme.fg('userMessageText', 'Auth check')}  `),
      theme.bg('userMessageBg', ` ${theme.fg('userMessageText', 'Safari too.')} `),
      blankUser,
    ]);
  });

  it('drops hints from the front and preserves q quit when it fits', () => {
    expect(plain(render(ready, 44, 12)).at(-1)).toBe(' double-tap F8 call · q quit');
    expect(plain(render(ready, 44, 11)).at(-1)).toBe(' ○ Voice ready  double-tap F8 call · q quit');
    expect(plain(render(ready, 27, 1)).at(-1)).toBe(' ○ Voice ready  q quit');
    expect(plain(render(ready, 6, 1))).toEqual(['q quit']);
    expect(plain(render(ready, 1, 1))).toEqual(['…']);
    const status: VoiceStatus = { ...ready, phase: 'listening', mode: 'push-to-talk', settings: { ...ready.settings!, provider: 'unlisted', model: 'model', key: 'f9' } };
    expect(plain(render(status, 80, 1, false))).toEqual([' ◉ Listening  F9 mute · q quit']);
    expect(plain(render(status, 80, 5, false))[0]).toBe(' ◉ Felan Voice · model · audio → unlisted');
    expect(plain(render({ ...ready, settings: undefined }, 80, 18)).slice(0, 4)).toEqual(['', ' ◉  Felan Voice', '', ' No sessions yet.']);
  });

  it('keeps every line within the viewport, including tiny widths and wrapped wide graphemes', () => {
    const status: VoiceStatus = { ...ready, error: 'A voice error', notice: 'A notice',
      sessions: [{ session: 'focus', title: 'A long session title 🐈', state: 'waiting', detail: 'A long detail' }],
      captions: [
        { id: '1', speaker: 'action', text: 'A very long action caption', final: true },
        { id: '2', speaker: 'felan', text: 'A very long caption 🐈', final: true },
        { id: '3', speaker: 'user', text: '🐈 🐈 界', final: false },
      ],
    };
    for (const width of [1, 2, 3, 5, 6, 27, 80]) for (const rows of [1, 2, 3, 4, 8, 11, 12, 17, 18, 22]) {
      const screen = render(status, width, rows, false);
      expect(screen, `${width}×${rows}`).toHaveLength(rows);
      expect(Math.max(...screen.map(visibleWidth)), `${width}×${rows}`).toBeLessThanOrEqual(width);
    }
    expect(render(status, 0, 18)).toEqual([]);
    expect(render(status, 80, 0)).toEqual([]);
    expect(render(status, -1, -1)).toEqual([]);
  });

  it('sanitizes caption, notice and session data before adding styles', () => {
    const clean: VoiceStatus = { ...ready, error: 'Audio failed', notice: 'Updates waiting',
      sessions: [{ session: 'billing', title: 'Billing cycle', state: 'waiting', detail: 'Keep the cache?' }],
      captions: [{ id: '1', speaker: 'user', text: 'Check the cache', final: false }],
    };
    const untrusted: VoiceStatus = { ...clean, error: 'Audio\tfailed\x07', notice: '\x1b]8;;https://example.test\x07Updates\nwaiting\x1b]8;;\x07',
      sessions: [{ ...clean.sessions[0]!, title: ' Billing\x1b[2J\n cycle ', detail: 'Keep the\x1b_Gf=100;payload\x1b\\ cache?' }],
      captions: [{ ...clean.captions[0]!, text: '\x1b[31mCheck\n the\tcache\x1b[0m' }],
    };
    const screen = render(untrusted, 60, 18);
    expect(screen).toEqual(render(clean, 60, 18));
    expect(screen.slice(-6, -4)).toEqual([theme.fg('error', ' Audio failed'), theme.fg('warning', ' Updates waiting')]);
    expect(plain(render(untrusted, 60, 3))).toEqual([' ◉ Felan Voice · GPT-Live via Codex login · audio → OpenAI', ' Audio failed',
      ' ○ Voice ready  double-tap F8 call · q quit']);
  });
});

class TestTerminal implements Terminal {
  columns = 100; rows = 24;
  written: string[] = [];
  input: (data: string) => void = () => {};
  constructor(readonly kittyProtocolActive: boolean) {}
  start(input: (data: string) => void): void { this.input = input; setKittyProtocolActive(this.kittyProtocolActive); }
  stop = vi.fn();
  async drainInput(): Promise<void> {}
  write(data: string): void { this.written.push(data); }
  moveBy(): void {}
  hideCursor(): void {}
  showCursor(): void {}
  clearLine(): void {}
  clearFromCursor(): void {}
  clearScreen(): void {}
  setTitle(): void {}
  setProgress(): void {}
  setProgramStatus(): void {}
}

async function fixture(kitty: boolean, initial = ready, agentDir = process.env.FELAN_AGENT_DIR!, colorReplies: string[] = []) {
  let status = initial;
  const listeners = new Set<(status: VoiceStatus) => void>();
  const handle = {
    status: () => status,
    dispatch: vi.fn<(command: VoiceCommand) => void>(),
    close: vi.fn(async () => {}),
    onStatus(listener: (current: VoiceStatus) => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    onLevel: () => () => {},
  } satisfies VoiceEngineHandle;
  const terminal = new TestTerminal(kitty);
  const controller = new AbortController();
  const started = Promise.withResolvers<void>();
  const start = vi.fn(started.resolve);
  const running = runVoiceTerminal(handle, controller.signal, start, { agentDir, terminal });
  await Promise.race([started.promise, running.then(() => { throw new Error('Voice terminal stopped before start.'); })]);
  for (const reply of [...colorReplies, '\x1b[?1;2c']) terminal.input(reply);
  return { terminal, running, handle, controller, start, listeners, update(change: Partial<VoiceStatus>) {
    status = { ...status, ...change };
    for (const listener of listeners) listener(status);
  } };
}

const roots: string[] = [];
async function savedTheme(contents: string) {
  const path = await mkdtemp(join(tmpdir(), 'felan-voice-theme-'));
  roots.push(path);
  const root = await realpath(path);
  await mkdir(join(root, 'tui'));
  await writeFile(join(root, 'tui', 'settings.json'), contents);
  return root;
}

afterEach(async () => {
  setKittyProtocolActive(false);
  vi.unstubAllEnvs();
  for (const root of roots.splice(0)) await rm(root, { recursive: true, force: true });
});

it('uses the saved TUI theme and redraws its canvas when terminal appearance changes', async () => {
  vi.stubEnv('COLORFGBG', '0;0');
  const root = await savedTheme('{"theme":"felan-light/felan-dark"}');
  const f = await fixture(false, ready, root);
  const themes = bundledClientThemes();
  try {
    const darkCanvas = theme.getFgAnsi('text') + backgroundAnsi(parseColor('#1a1b26'), theme.getColorMode());
    expect(f.terminal.written.some(output => output.startsWith(darkCanvas) && output.includes('\x1b[?2031h'))).toBe(true);
    f.terminal.input('\x1b[?997;2n');
    const light = themes.get('felan-light')!;
    const lightCanvas = light.getFgAnsi('text') + backgroundAnsi(parseColor('#fcfcfc'), light.getColorMode());
    await vi.waitFor(() => expect(f.terminal.written.some(output => output.startsWith(lightCanvas)
      && output.includes(light.fg('accent', ' ◉  Felan Voice')))).toBe(true), { timeout: 10_000 });
  } finally { f.controller.abort(); await f.running; }
  expect(f.terminal.written.join('')).toContain('\x1b[?2031l');
  expect(f.terminal.written).toContain('\x1b[0m');
});

it('applies terminal color replies to the system theme', async () => {
  vi.stubEnv('COLORFGBG', '0;0');
  const root = await savedTheme('{"theme":"system"}');
  const f = await fixture(false, ready, root, ['\x1b]10;rgb:c7/d9/d4\x07', '\x1b]11;rgb:24/26/2c\x07']);
  try {
    const system = systemClientTheme({ foreground: { r: 0xc7, g: 0xd9, b: 0xd4 }, background: { r: 0x24, g: 0x26, b: 0x2c } }, 'dark');
    expect(f.terminal.written.join('')).toContain('\x1b]11;?');
    await vi.waitFor(() => expect(f.terminal.written.some(output => output.startsWith(system.getFgAnsi('text') + system.getBgAnsi('customMessageBg'))
      && output.includes(system.getFgAnsi('accent') + ' ◉  Felan Voice'))).toBe(true), { timeout: 10_000 });
  } finally { f.controller.abort(); await f.running; }
});

it('falls back to felan-dark when TUI theme loading fails', async () => {
  const f = await fixture(false, ready, await savedTheme('{'));
  try {
    await vi.waitFor(() => expect(f.terminal.written.join('')).toContain(theme.fg('accent', ' ◉  Felan Voice')), { timeout: 10_000 });
  } finally { f.controller.abort(); await f.running; }
});

it('renders queued updates through pi-tui and forwards a kitty press and release but not repeats', async () => {
  const f = await fixture(true, { ...ready, settings: { ...ready.settings!, key: 'ctrl+f8' } });
  try {
    expect(f.start).toHaveBeenCalledOnce();
    f.terminal.input('\x1b[19;5:1~');
    f.terminal.input('\x1b[19;5:2~');
    f.terminal.input('\x1b[20;5:3~');
    f.update({ phase: 'speaking', mode: 'call', settings: { ...ready.settings!, key: 'f9' } });
    f.terminal.input('\x1b[19;1:3~');
    expect(f.handle.dispatch.mock.calls.flat()).toEqual([{ type: 'window', focused: true }, { type: 'key', action: 'down' }, { type: 'key', action: 'up' }]);
    await vi.waitFor(() => expect(stripTerminalSequences(f.terminal.written.join(''))).toContain('In a call · Felan is speaking'), { timeout: 10_000 });
  } finally { f.controller.abort(); await f.running; }
});

it('forwards a legacy F8 press as tap and ignores reported releases or repeats', async () => {
  const f = await fixture(false);
  f.terminal.input('\x1b[19~');
  f.terminal.input('\x1b[19;1:2~');
  f.terminal.input('\x1b[19;1:3~');
  f.terminal.input('q');
  await f.running;
  expect(f.handle.dispatch.mock.calls.flat()).toEqual([{ type: 'window', focused: true }, { type: 'key', action: 'tap' }, { type: 'window', focused: false }]);
  expect(f.terminal.stop).toHaveBeenCalledOnce();
});

it.each([['q', 'q'], ['Esc', '\x1b'], ['Ctrl+C', '\x03']])('%s exits without asking the engine to end a call', async (_label, input) => {
  const f = await fixture(false, { ...ready, phase: 'listening', mode: 'call' });
  f.terminal.input(input);
  await f.running;
  expect(f.handle.dispatch.mock.calls.flat()).toEqual([{ type: 'window', focused: true }, { type: 'window', focused: false }]);
  expect(f.handle.close).not.toHaveBeenCalled();
  expect(f.terminal.stop).toHaveBeenCalledOnce();
  expect(f.listeners.size).toBe(0);
});

it('releases a held microphone key on exit before relinquishing the terminal', async () => {
  const f = await fixture(true);
  f.terminal.input('\x1b[19;1:1~');
  f.terminal.input('q');
  await f.running;
  expect(f.handle.dispatch.mock.calls.flat()).toEqual([{ type: 'window', focused: true }, { type: 'key', action: 'down' }, { type: 'key', action: 'up' }, { type: 'window', focused: false }]);
  expect(f.handle.dispatch).toHaveBeenCalledBefore(f.terminal.stop);
});

it('reports window focus without passing the sequences to the view or matching keys for Right Option', async () => {
  const focus = vi.spyOn(TuiAltScreen.prototype, 'setFocus');
  const f = await fixture(true, { ...ready, settings: { ...ready.settings!, key: 'right-option' } });
  try {
    const view = focus.mock.calls.at(-1)![0] as { handleInput(data: string): void };
    const input = vi.spyOn(view, 'handleInput');
    expect(f.terminal.written).toContain('\x1b[?1004h');
    for (const data of ['\x1b[O', '\x1b[I', '\x1b[19~', 'é']) f.terminal.input(data);
    expect(input.mock.calls.flat()).toEqual(['\x1b[19~', 'é']);
  } finally { focus.mockRestore(); f.controller.abort(); await f.running; }
  expect(f.terminal.written).toContain('\x1b[?1004l');
  expect(f.handle.dispatch.mock.calls.flat()).toEqual([
    { type: 'window', focused: true }, { type: 'window', focused: false }, { type: 'window', focused: true }, { type: 'window', focused: false },
  ]);
});

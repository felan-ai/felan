import { isKeyRelease, isKeyRepeat, matchesKey, parseKey, ProcessTerminal, TuiAltScreen, type Component, type KeyId, type Terminal, type TerminalColors } from '@earendil-works/pi-tui';
import { ClientThemes } from '../../tui/theme-config.js';
import { themedClientTerminal } from '../../tui/theme.js';
import { defaultVoiceKey, type VoiceEngineHandle } from '@felan-ai/voice-app/client';
import { DISABLE_FOCUS_REPORTING, ENABLE_FOCUS_REPORTING, observeTerminalFocus, terminalFocus } from '../terminal-focus.js';
import { renderVoice } from './view.js';

function keyIdentity(data: string): string | undefined {
  return parseKey(data)?.replace(/^(?:(?:ctrl|shift|alt|super)\+)*/u, '');
}

export async function runVoiceTerminal(engine: VoiceEngineHandle, signal: AbortSignal, start: () => void,
  options: { agentDir: string; terminal?: Terminal }): Promise<void> {
  if (signal.aborted) return;
  if (!options.terminal && !(process.stdin.isTTY && process.stdout.isTTY)) throw new Error('Felan Voice requires an interactive terminal.');
  const themes = new ClientThemes(options.agentDir);
  let theme = themes.theme;
  const loaded = await themes.load().then(() => true, () => false);
  if (signal.aborted) return;
  if (loaded) theme = themes.theme;
  let quitting = false;
  let reportingFocus = false;
  const rawTerminal = options.terminal ?? new ProcessTerminal();
  const terminal = themedClientTerminal(observeTerminalFocus(rawTerminal, focused => {
    if (reportingFocus && !quitting) engine.dispatch({ type: 'window', focused });
  }), () => theme);
  const tui = new TuiAltScreen(terminal, false, undefined, { mouse: false });
  let resolve!: () => void;
  const finished = new Promise<void>(done => { resolve = done; });
  let unsubscribeColors: (() => void) | undefined;
  const refreshTheme = () => {
    if (loaded) theme = themes.theme;
    tui.requestRender(true);
  };
  let held: { key: KeyId; identity: string | undefined } | undefined;
  const quit = () => { quitting = true; resolve(); };
  const release = () => {
    if (!held) return;
    held = undefined;
    engine.dispatch({ type: 'key', action: 'up' });
  };
  const screen: Component = {
    wantsKeyRelease: true,
    invalidate() {},
    render: width => renderVoice(engine.status(), width, terminal.rows, terminal.kittyProtocolActive, theme),
    handleInput(data) {
      if (quitting || isKeyRepeat(data)) return;
      if (isKeyRelease(data)) {
        if (held && (matchesKey(data, held.key) || held.identity !== undefined && keyIdentity(data) === held.identity)) release();
        return;
      }
      if (matchesKey(data, 'q') || matchesKey(data, 'escape') || matchesKey(data, 'ctrl+c')) { quit(); return; }
      const key = engine.status().settings?.key || defaultVoiceKey();
      if (held || key === 'right-option' || !matchesKey(data, key as KeyId)) return;
      if (terminal.kittyProtocolActive) {
        held = { key: key as KeyId, identity: keyIdentity(data) };
        engine.dispatch({ type: 'key', action: 'down' });
      } else engine.dispatch({ type: 'key', action: 'tap' });
    },
  };
  tui.addInputListener(data => terminalFocus(data) !== undefined ? { consume: true } : undefined);
  tui.addChild(screen);
  tui.setFocus(screen);
  const unsubscribe = engine.onStatus(() => tui.requestRender());
  signal.addEventListener('abort', quit, { once: true });
  try {
    if (signal.aborted) return;
    tui.start();
    reportingFocus = true;
    engine.dispatch({ type: 'window', focused: true });
    rawTerminal.write(ENABLE_FOCUS_REPORTING);
    if (typeof tui.onTerminalColorSchemeChange === 'function') {
      unsubscribeColors = tui.onTerminalColorSchemeChange(value => {
        if (quitting) return;
        themes.setAppearance(value);
        refreshTheme();
      });
      tui.setTerminalColorSchemeNotifications(true);
    }
    const applyTerminalColors = (colors: TerminalColors) => {
      if (quitting) return;
      themes.setTerminalColors(colors);
      refreshTheme();
    };
    void tui.queryTerminalColors({ timeoutMs: 1000, onLateReply: applyTerminalColors }).then(applyTerminalColors).catch(() => {});
    start();
    await finished;
  } finally {
    quitting = true;
    unsubscribeColors?.();
    unsubscribe();
    signal.removeEventListener('abort', quit);
    try { release(); } finally {
      try {
        if (reportingFocus) {
          rawTerminal.write(DISABLE_FOCUS_REPORTING);
          engine.dispatch({ type: 'window', focused: false });
        }
      } finally { tui.stop(); }
    }
  }
}

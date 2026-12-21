import type { Theme, ThemeColor } from '@earendil-works/pi-coding-agent';
import { stripTerminalSequences, truncateToWidth, visibleWidth, wrapTextWithAnsi } from '@earendil-works/pi-tui';
import { uiText } from '../../client/ui.js';
import { defaultVoiceKey, voiceKeyLabel, type VoiceSettings, type VoiceStatus } from '@felan-ai/voice-app/client';

const sessionState = {
  waiting: { glyph: '●', color: 'warning', label: 'needs you' },
  working: { glyph: '●', color: 'accent', label: 'working' },
  idle: { glyph: '○', color: 'dim', label: 'idle' },
} as const;
const sessionOrder = ['waiting', 'working', 'idle'] as const;

const line = (value: string) => uiText(stripTerminalSequences(value)).replace(/\s+/gu, ' ').trim();
const fit = (text: string, width: number) => truncateToWidth(text, width, '…');
const fitPlain = (text: string, width: number) => stripTerminalSequences(fit(text, width));

function subtitle(settings: VoiceSettings): string {
  const model = /^gpt-live(?:-|$)/u.test(settings.model) ? 'GPT-Live' : line(settings.model);
  if (settings.provider === 'openai-codex') return `${model} via Codex login · audio → OpenAI`;
  if (settings.provider === 'openai') return `${model} via OpenAI API key · audio → OpenAI`;
  return `${model} · audio → ${line(settings.provider)}`;
}

function header(status: VoiceStatus, width: number, rows: number, theme: Theme): string[] {
  const destination = status.settings && subtitle(status.settings);
  if (rows < 18) {
    return [fit(theme.fg('accent', ' ◉ Felan Voice') + (destination ? theme.fg('dim', ` · ${destination}`) : ''), width)];
  }
  return ['', theme.fg('accent', fitPlain(' ◉  Felan Voice', width)),
    ...(destination ? [theme.fg('dim', fitPlain(`    ${destination}`, width))] : []), ''];
}

type Hint = readonly [key: string, label: string];

function phasePresentation(status: VoiceStatus, kitty: boolean): {
  glyph: string; phrase: string; color: ThemeColor; glyphColor?: ThemeColor; rule?: ThemeColor; hints: Hint[];
} {
  const keyName = line(status.settings?.key ?? '') || defaultVoiceKey();
  const key = voiceKeyLabel(keyName);
  const canHold = kitty || keyName === 'right-option';
  const doubleTap = `double-tap ${key}`;
  if (status.phase === 'connecting') return { glyph: '◌', phrase: 'Connecting…', color: 'muted', rule: 'dim', hints: [] };
  if (status.phase === 'speaking') return status.mode === 'call'
    ? { glyph: '◉', phrase: 'In a call · Felan is speaking', color: 'mdLink', hints: [['talk', 'to interrupt'], [doubleTap, 'end call']] }
    : { glyph: '◉', phrase: 'Felan is speaking', color: 'mdLink', hints: [[key, 'interrupt']] };
  if (status.phase === 'listening' && status.mode === 'push-to-talk') {
    return { glyph: '◉', phrase: 'Listening', color: 'accent', hints: [canHold ? [`release ${key}`, 'send'] : [key, 'mute']] };
  }
  if (status.phase === 'listening' && status.mode === 'call') {
    return { glyph: '◉', phrase: 'In a call · listening', color: 'accent', hints: [[doubleTap, 'end call']] };
  }
  return { glyph: '○', phrase: 'Voice ready', color: 'text', glyphColor: 'dim', rule: 'border',
    hints: [[key, canHold ? 'hold to talk' : 'press to talk'], [doubleTap, 'call']] };
}

function footer(status: VoiceStatus, width: number, rows: number, kitty: boolean, theme: Theme): string[] {
  const phase = phasePresentation(status, kitty);
  const message = ` ${theme.fg(phase.glyphColor ?? phase.color, phase.glyph)} ${theme.fg(phase.color, phase.phrase)}`;
  const compact = rows < 12;
  const prefix = compact ? `${message}  ` : ' ';
  const hint = ([key, label]: Hint) => `${theme.fg('muted', key)} ${theme.fg('dim', label)}`;
  const quit = hint(['q', 'quit']);
  const hints = [...phase.hints.map(hint), quit];
  const divider = theme.fg('muted', ' · ');
  while (hints.length > 1 && visibleWidth(prefix + hints.join(divider)) > width) hints.shift();
  let controls = prefix + hints.join(divider);
  if (visibleWidth(controls) > width) {
    const clipped = compact ? fit(message, width - visibleWidth(quit) - 2) : '';
    controls = clipped ? `${clipped}  ${quit}` : width > visibleWidth(quit) ? ` ${quit}` : fit(quit, width);
  }
  if (compact) return [controls];
  const rule = theme.fg(phase.rule ?? phase.color, '─'.repeat(width));
  return [rule, fit(message, width), rule, controls];
}

function sessions(status: VoiceStatus, width: number, rows: number, theme: Theme): string[] {
  if (rows <= 0) return [];
  if (!status.sessions.length) return [theme.fg('dim', fitPlain(' No sessions yet.', width)), ''].slice(0, rows);

  const groups = sessionOrder.map(state => ({ state, items: status.sessions.filter(session => session.state === state) }));
  const counts = groups.flatMap(({ state, items }) => items.length ? [`${items.length} ${sessionState[state].label}`] : []);
  const label = fit(` ${theme.fg('muted', 'Sessions')}  ${theme.fg('dim', counts.join(' · '))}`, width);
  const slots = Math.min(6, Math.max(1, Math.floor(rows / 3)), rows - 1);
  if (!slots) return [label];
  const shown = groups.flatMap(group => group.items).slice(0, slots - (status.sessions.length > slots ? 1 : 0))
    .map(session => ({ ...session, title: line(session.title) }));
  const titleWidth = Math.max(6, Math.min(28, Math.floor(width * 0.35), Math.max(...shown.map(session => visibleWidth(session.title)))));
  const items = shown.map(session => {
    const { glyph, color, label } = sessionState[session.state];
    const title = fitPlain(session.title, titleWidth);
    const state = ` ${theme.fg(color, glyph)} ${theme.fg(session.session === status.focus ? 'accent' : 'text', title)}`
      + `${' '.repeat(titleWidth - visibleWidth(title) + 2)}${theme.fg(color, label)}`;
    const gap = ' '.repeat(9 - label.length + 2);
    const detail = session.detail && fitPlain(line(session.detail), width - visibleWidth(state) - gap.length);
    return detail ? `${state}${gap}${theme.fg('dim', detail)}` : fit(state, width);
  });
  const hidden = status.sessions.length - shown.length;
  if (hidden) items.push(theme.fg('dim', fitPlain(`   +${hidden} more`, width)));
  return [label, ...items, ''].slice(0, rows);
}

function conversation(status: VoiceStatus, width: number, rows: number, theme: Theme): string[] {
  const visible: string[] = [];
  for (let i = status.captions.length - 1; i >= 0 && visible.length < rows; i--) {
    const caption = status.captions[i]!;
    const user = caption.speaker === 'user';
    const action = caption.speaker === 'action';
    const textWidth = width - (user ? 2 : action ? 3 : 1);
    const wrapped = wrapTextWithAnsi(line(caption.text), Math.max(1, textWidth));
    const lines = wrapped.map(text => {
      const content = fitPlain(text, textWidth);
      if (user) {
        return theme.bg('userMessageBg', ` ${theme.fg('userMessageText', content)}${' '.repeat(width - 1 - visibleWidth(content))}`);
      }
      if (action) return theme.fg('dim', ' → '.slice(0, width)) + theme.fg('muted', content);
      return ` ${theme.fg('text', content)}`;
    });
    if (user) {
      const pad = theme.bg('userMessageBg', ' '.repeat(width));
      lines.unshift(pad);
      lines.push(pad);
    }
    if (!action || status.captions[i - 1]?.speaker !== 'action') lines.unshift('');
    visible.unshift(...lines.slice(-(rows - visible.length)));
  }
  return [...Array<string>(rows - visible.length).fill(''), ...visible];
}

export function renderVoice(status: VoiceStatus, width: number, rows: number, kitty: boolean, theme: Theme): string[] {
  if (width <= 0 || rows <= 0) return [];
  const foot = footer(status, width, rows, kitty, theme);
  if (rows === 1) return foot;
  const head = header(status, width, rows, theme);
  const available = rows - head.length - foot.length;
  const notices = ([['error', status.error], ['warning', status.notice]] as const).flatMap(([color, text]) => {
    const message = text && line(text);
    return message ? [theme.fg(color, fitPlain(` ${message}`, width))] : [];
  }).slice(0, available);
  if (notices.length && available > notices.length) notices.unshift('');
  const bodyRows = available - notices.length;
  const list = sessions(status, width, bodyRows, theme);
  return [...head, ...list, ...conversation(status, width, bodyRows - list.length, theme), ...notices, ...foot];
}

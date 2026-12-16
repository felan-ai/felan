import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { stripTerminalSequences, TuiAltScreen, type Terminal } from '@earendil-works/pi-tui';
import type { Operation, OperationParams, VoiceConfig, VoiceModel } from '@felan-ai/session-protocol';
import { afterEach, expect, it, vi } from 'vitest';
import { identityFor } from '../../daemon/src/daemon/target.js';
import { SessionClient } from '../src/client/client.js';
import { submitTuiInput, tuiCommands } from '../src/tui/commands.js';
import { TuiSessionController } from '../src/tui/controller.js';
import type { TuiDialogHost } from '../src/tui/dialogs.js';
import { runDaemonTerminal } from '../src/tui/run.js';
import { TerminalVoice } from '../src/tui/voice.js';
import type { VoiceCommand, VoiceStatus } from '../src/voice/contracts.js';
import type { ensureVoiceEngine, RemoteVoiceEngine } from '../src/voice/control/index.js';
import { FakeTransport, snapshot } from './client-fixtures.js';

const model: VoiceModel = { provider: 'openai-codex', id: 'gpt-live-1.1-codex', label: 'GPT-Live', login: 'Codex · ChatGPT login',
  billing: 'plan', available: true, voices: ['cove', 'ash'], defaultVoice: 'cove' };
const modelId = `${model.provider}/${model.id}`;
const reason = 'Sign in to OpenAI Codex with /login to use GPT-Live.';
const config = { model: modelId, key: 'f8' };
const openBrowser = vi.fn(async () => undefined);
const platform = process.platform;

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  Object.defineProperty(process, 'platform', { value: platform });
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

function engineFixture(initial: Partial<VoiceStatus> = {}) {
  let status: VoiceStatus = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [], ...initial };
  const listeners = new Set<(status: VoiceStatus) => void>();
  const lost = Promise.withResolvers<void>();
  const engine = {
    lost: lost.promise,
    build: 'test',
    status: () => status,
    onStatus: (listener: (status: VoiceStatus) => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    dispatch: vi.fn((_command: VoiceCommand) => {}),
    close: vi.fn(async () => {}),
  } satisfies RemoteVoiceEngine;
  const update = (next: Partial<VoiceStatus>) => {
    status = { ...status, ...next };
    for (const listener of listeners) listener(status);
  };
  return { engine, update, lose() { update({ phase: 'off', mode: 'idle', error: 'The voice engine stopped.' }); lost.resolve(); } };
}

function fixture(options: { config?: VoiceConfig; model?: VoiceModel; supported?: boolean; connected?: Partial<VoiceStatus>; args?: string[] } = {}) {
  const modelOps: Operation[] = options.supported === false ? [] : ['host.voice.models'];
  let saved = options.config;
  const request = vi.fn(async (op: Operation, params: OperationParams<Operation>, _options: object) => {
    if (op === 'config.set') saved = (params as OperationParams<'config.set'>).values.voice;
    return { outcome: 'accepted', result: op === 'host.voice.models' ? { models: [options.model ?? model] }
      : op === 'config.get' ? { writable: true, values: saved ? { voice: saved } : {} } : {} };
  });
  const controller = new TuiSessionController({ status: 'ready', capabilities: { operations: ['config.get', 'config.set', ...modelOps] },
    subscribe: () => () => {}, request, readAttachment: () => undefined, close() {} } as unknown as ConstructorParameters<typeof TuiSessionController>[0]);
  const session = vi.spyOn(controller, 'sessionId', 'get').mockReturnValue('session');
  const { engine, update, lose } = engineFixture(options.connected);
  const connect = vi.fn(async () => options.connected ? engine : undefined);
  const ensure = vi.fn(async (_options: Parameters<typeof ensureVoiceEngine>[0]): Promise<RemoteVoiceEngine> => engine);
  const voice = new TerminalVoice(controller, '/fixture', () => {}, { connect, ensure, ...options.args ? { args: options.args } : {} });
  const dialogs = { input: vi.fn<TuiDialogHost['input']>(async () => undefined), select: vi.fn<TuiDialogHost['select']>(async () => undefined),
    confirm: vi.fn<TuiDialogHost['confirm']>(async () => false) };
  const submit = (text: string) => submitTuiInput(controller, dialogs, text, { cwd: '/fixture', exit() {}, openBrowser, voice });
  const select = (...values: (string | undefined)[]) => { for (const value of values) dialogs.select.mockResolvedValueOnce(value); };
  const saves = () => request.mock.calls.filter(([op]) => op === 'config.set');
  cleanups.push(async () => { await voice.close(); await controller.dispose(); });
  return { controller, session, engine, update, lose, connect, ensure, voice, dialogs, submit, select, saves, request };
}

it('advertises /voice and completes setup and stop', async () => {
  const f = fixture();
  const command = tuiCommands(f.controller).find(command => command.name === 'voice');
  expect(await command?.getArgumentCompletions?.('s')).toEqual([{ value: 'setup', label: 'setup' }, { value: 'stop', label: 'stop' }]);
  expect(await command?.getArgumentCompletions?.('st')).toEqual([{ value: 'stop', label: 'stop' }]);
});

it('saves setup globally without starting voice, using provider defaults', async () => {
  Object.defineProperty(process, 'platform', { value: 'linux' });
  const f = fixture();
  f.select(modelId, '', '', 'f8', 'immediate');
  expect(await f.submit('/voice setup')).toBe(true);
  expect(f.dialogs.select.mock.calls[0]?.slice(0, 2)).toEqual(['Voice setup', [{ value: modelId,
    label: 'GPT-Live · gpt-live-1.1-codex — Codex · ChatGPT login · signed in · plan usage' }]]);
  expect(f.dialogs.select.mock.calls[1]?.[1]).toEqual([{ value: '', label: 'Provider default' }, { value: 'cove', label: 'cove' }, { value: 'ash', label: 'ash' }]);
  expect(f.dialogs.select.mock.calls[2]?.[2]).toEqual({ initialValue: '' });
  expect(f.dialogs.select.mock.calls[3]?.[1].map(item => item.label)).toEqual(['F8 (default)', 'F9', 'F10', 'F12', 'Custom…']);
  expect(f.dialogs.select.mock.calls[4]).toEqual(['Session updates', [
    { value: 'immediate', label: 'Speak right away (default)' },
    { value: 'after-you-speak', label: 'Wait until I next speak' },
  ], { initialValue: 'immediate' }]);
  expect(f.saves()).toEqual([['config.set', { scope: 'global', values: { voice: { ...config, updates: 'immediate' } } }, {}]]);
  expect(f.ensure).not.toHaveBeenCalled();
});

it('offers Right Option first on macOS, accepts its custom spelling, and saves it without starting voice', async () => {
  Object.defineProperty(process, 'platform', { value: 'darwin' });
  const f = fixture({ connected: {} });
  f.select(modelId, '', '', 'custom', 'immediate');
  f.dialogs.input.mockResolvedValueOnce(' Right-Option ');
  expect(await f.submit('/voice setup')).toBe(true);
  expect(f.dialogs.select.mock.calls[3]).toEqual(['Voice key (felan voice)', [
    { value: 'right-option', label: 'Right Option (⌥)' }, { value: 'f8', label: 'F8' }, { value: 'f9', label: 'F9' },
    { value: 'f10', label: 'F10' }, { value: 'f12', label: 'F12' }, { value: 'custom', label: 'Custom…' },
  ], { initialValue: 'right-option' }]);
  expect(f.saves()[0]?.[1]).toMatchObject({ values: { voice: { key: 'right-option' } } });
  expect(f.ensure).not.toHaveBeenCalled();
});

it('rejects Right Option as a custom key outside macOS', async () => {
  Object.defineProperty(process, 'platform', { value: 'linux' });
  const f = fixture();
  f.select(modelId, '', '', 'custom', 'immediate');
  f.dialogs.input.mockResolvedValueOnce('right-option').mockResolvedValueOnce('f9');
  expect(await f.submit('/voice setup')).toBe(true);
  expect(f.dialogs.input).toHaveBeenCalledTimes(2);
  expect(f.saves()[0]?.[1]).toMatchObject({ values: { voice: { key: 'f9' } } });
});

it('keeps setup open on an unavailable login and never asks for credentials', async () => {
  const f = fixture({ model: { ...model, available: false, reason } });
  f.select(modelId, undefined);
  expect(await f.submit('/voice setup')).toBe(false);
  expect(f.dialogs.select).toHaveBeenCalledTimes(2);
  expect(f.dialogs.select.mock.calls[1]?.[1]).toEqual([{ value: modelId, label: expect.stringContaining('not signed in'), description: reason }]);
  expect(f.controller.notice).toBe(reason);
  expect(f.dialogs.input).not.toHaveBeenCalled();
  expect(f.saves()).toHaveLength(0);
});

it.each([
  ['model', [undefined]], ['voice', [modelId, undefined]], ['language', [modelId, 'ash', undefined]], ['key', [modelId, 'ash', 'bg', undefined]],
  ['custom', [modelId, 'ash', 'bg', 'custom']], ['session updates', [modelId, 'ash', 'bg', 'f8', undefined]],
] as const)('cancels setup at the %s step before saving', async (_step, steps) => {
  const f = fixture();
  f.select(...steps);
  expect(await f.submit('/voice setup')).toBe(false);
  expect(f.saves()).toHaveLength(0);
});

it('explains that setup requires a daemon with voice support', async () => {
  const f = fixture({ supported: false });
  expect(await f.submit('/voice setup')).toBe(false);
  expect(f.controller.notice).toBe('This Felan daemon has no voice support. Update Felan.');
  expect(f.request).not.toHaveBeenCalled();
});

it('starts the first /voice with an available model without setup', async () => {
  const f = fixture();
  expect(await f.submit('/voice')).toBe(true);
  expect(f.dialogs.select).not.toHaveBeenCalled();
  expect(f.saves()).toHaveLength(0);
  expect(f.ensure).toHaveBeenCalledOnce();
  expect(f.engine.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'session' }, { type: 'call.start' }]);
});

it('explains why /voice cannot start when no model is available', async () => {
  const f = fixture({ model: { ...model, available: false, reason } });
  expect(await f.submit('/voice')).toBe(false);
  expect(f.controller.notice).toBe(reason);
  expect(f.dialogs.select).not.toHaveBeenCalled();
  expect(f.ensure).not.toHaveBeenCalled();
});

it('focuses and starts /voice with a saved model without opening setup', async () => {
  const f = fixture({ config });
  expect(await f.submit('/voice')).toBe(true);
  expect(f.dialogs.select).not.toHaveBeenCalled();
  expect(f.ensure).toHaveBeenCalledExactlyOnceWith({ agentDir: '/fixture' });
  expect(f.engine.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'session' }, { type: 'call.start' }]);
});

it('requires confirmation to change the model or voice during a call', async () => {
  const f = fixture({ config, connected: { mode: 'call', phase: 'listening' } });
  f.select(modelId, 'ash', '', 'f9', 'immediate');
  expect(await f.submit('/voice setup')).toBe(false);
  expect(f.dialogs.confirm).toHaveBeenCalledExactlyOnceWith('Save voice settings?', 'Changes apply to the next call.');
  expect(f.saves()).toHaveLength(0);
  f.select(modelId, 'ash', '', 'f9', 'immediate');
  f.dialogs.confirm.mockResolvedValueOnce(true);
  expect(await f.submit('/voice setup')).toBe(true);
  expect(f.saves()).toHaveLength(1);
  expect(f.controller.notice).toBe('Voice settings saved for the next call.');
  expect(f.engine.dispatch).not.toHaveBeenCalled();
});

it('offers Auto and the languages, and asks before changing the language during a call', async () => {
  const f = fixture({ config, connected: { mode: 'call', phase: 'listening' } });
  f.select(modelId, '', 'bg', 'f8', 'immediate');
  f.dialogs.confirm.mockResolvedValueOnce(true);
  expect(await f.submit('/voice setup')).toBe(true);
  expect(f.dialogs.confirm).toHaveBeenCalledOnce();
  expect(f.saves()).toEqual([['config.set', { scope: 'global', values: { voice: { ...config, language: 'bg', updates: 'immediate' } } }, {}]]);
  const languageStep = f.dialogs.select.mock.calls[2]!;
  expect(languageStep[0]).toBe('Language');
  expect(languageStep[1][0]).toEqual({ value: '', label: 'Auto (match the language I speak)' });
  expect(languageStep[1]).toContainEqual({ value: 'bg', label: 'Bulgarian' });
});

it('saves an update-only change during a call without confirmation and preselects it on reopening', async () => {
  const f = fixture({ config, connected: { mode: 'call', phase: 'listening' } });
  f.select(modelId, '', '', 'f8', 'after-you-speak');
  expect(await f.submit('/voice setup')).toBe(true);
  expect(f.dialogs.confirm).not.toHaveBeenCalled();
  expect(f.saves()).toEqual([['config.set', { scope: 'global', values: { voice: { ...config, updates: 'after-you-speak' } } }, {}]]);
  expect(f.controller.notice).toBe('Voice settings saved.');
  expect(f.engine.dispatch).not.toHaveBeenCalled();

  f.select(modelId, '', '', 'f8', undefined);
  expect(await f.submit('/voice setup')).toBe(false);
  expect(f.dialogs.select).toHaveBeenLastCalledWith('Session updates', expect.any(Array), { initialValue: 'after-you-speak' });
  expect(f.saves()).toHaveLength(1);
});

it('stops an existing call without spawning and reports when there is no call', async () => {
  const f = fixture({ connected: { phase: 'speaking', mode: 'call' } });
  expect(await f.submit('/voice stop')).toBe(true);
  expect(f.engine.dispatch.mock.calls.flat()).toEqual([{ type: 'call.end' }]);
  f.update({ phase: 'off', mode: 'idle' });
  expect(await f.submit('/voice stop')).toBe(false);
  expect(f.controller.notice).toBe('No voice call is running.');
  expect(f.ensure).not.toHaveBeenCalled();
});

it('drops a lost engine and starts a new one with the daemon arguments on the next /voice', async () => {
  const f = fixture({ config, connected: { phase: 'listening', mode: 'call' }, args: ['--daemon-runtime', '/runtime'] });
  expect(await f.submit('/voice')).toBe(true);
  expect(f.voice.statusText).toBe('voice · listening');
  const notice = vi.spyOn(f.controller, 'setNotice');
  f.lose();
  await vi.waitFor(() => expect(f.voice.statusText).toBe(''), { timeout: 5000 });
  expect(notice).toHaveBeenCalledWith('The voice engine stopped.');
  expect(f.ensure).toHaveBeenCalledOnce();
  expect(await f.submit('/voice')).toBe(true);
  expect(f.ensure).toHaveBeenLastCalledWith({ agentDir: '/fixture', args: ['--daemon-runtime', '/runtime'] });
  expect(f.ensure).toHaveBeenCalledTimes(2);
});

it('re-prompts for an invalid custom key and saves the new key', async () => {
  const f = fixture({ config, connected: {} });
  f.select(modelId, '', '', 'custom', 'immediate');
  f.dialogs.input.mockResolvedValueOnce('ctrl+ctrl+f8').mockResolvedValueOnce(' Ctrl+X ');
  expect(await f.submit('/voice setup')).toBe(true);
  expect(f.dialogs.input).toHaveBeenCalledTimes(2);
  expect(f.saves()).toEqual([['config.set', { scope: 'global', values: { voice: { ...config, key: 'ctrl+x', updates: 'immediate' } } }, {}]]);
  expect(f.ensure).not.toHaveBeenCalled();
});

it('hands focus to another TUI session and reports each status error once while present', async () => {
  const f = fixture({ connected: { phase: 'connecting', mode: 'call' } });
  expect(await f.submit('/voice')).toBe(true);
  expect(f.voice.statusText).toBe('voice · connecting');
  f.session.mockReturnValue('second');
  const notice = vi.spyOn(f.controller, 'setNotice');
  f.update({ phase: 'listening', error: 'Audio failed' });
  expect(f.voice.statusText).toBe('voice · listening');
  expect(f.engine.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'session' }, { type: 'call.start' }, { type: 'focus', session: 'second' }]);
  f.update({ mode: 'push-to-talk' });
  expect(f.voice.statusText).toBe('voice · push to talk');
  f.update({ phase: 'speaking' });
  expect(f.voice.statusText).toBe('voice · speaking');
  f.update({ phase: 'off' });
  expect(f.voice.statusText).toBe('');
  f.update({ notice: 'Session updates waiting. Start voice to hear them.' });
  expect(f.voice.statusText).toBe('');
  f.update({ notice: 'Right Option needs Accessibility access for your terminal app: System Settings → Privacy & Security → Accessibility.' });
  expect(f.voice.statusText).toBe('Right Option needs Accessibility access for your terminal app: System Settings → Privacy & Security → Accessibility.');
  expect(notice).toHaveBeenCalledExactlyOnceWith('Audio failed');
});

it.each(['right-option', 'f8'])('ignores a saved %s voice key and only connects on /voice', async key => {
  const cwd = await mkdtemp(join(tmpdir(), 'tui-voice-'));
  cleanups.push(() => rm(cwd, { force: true, recursive: true }));
  const transport = new FakeTransport();
  const client = new SessionClient({ target: { kind: 'isolated', directory: cwd, namespaceId: 'voice-test' }, kind: 'tui', clientVersion: 'fixture',
    connector: transport.connector, retries: 0 });
  // Fake macOS only after the client resolves its real daemon target, which needs the host platform's paths.
  Object.defineProperty(process, 'platform', { value: 'darwin' });
  transport.onSend = request => {
    switch (request.op) {
      case 'hello': transport.reply(request, { attachmentId: 'client', principal: 'principal', protocol: 1, daemonVersion: 'fixture',
        identity: identityFor(client.target, 'instance'), operations: ['attach', 'detach', 'sessions.create', 'host.voice.models', 'config.get'], interactionKinds: [] }); break;
      case 'sessions.create': transport.reply(request, { sessionId: 'session' }); break;
      case 'attach': transport.reply(request, { attachmentId: 'binding', snapshot: snapshot() }); break;
      case 'config.get': transport.reply(request, { writable: true, values: { voice: { model: modelId, key } } }); break;
      default: transport.reply(request, {});
    }
  };
  let input!: (data: string) => void;
  const noop = () => {};
  const write = vi.fn();
  const terminal: Terminal = { columns: 100, rows: 24, kittyProtocolActive: false, start(listener) { input = listener; }, stop: noop,
    drainInput: async () => {}, write, moveBy: noop, hideCursor: noop, showCursor: noop, clearLine: noop, clearFromCursor: noop, clearScreen: noop,
    setTitle: noop, setProgress: noop, setProgramStatus: noop };
  const abort = new AbortController();
  const controller = new TuiSessionController(client);
  const { engine, update } = engineFixture({ phase: 'listening', mode: 'call' });
  const connect = vi.fn(async () => engine);
  const ensure = vi.fn(async () => engine);
  let tui!: TuiAltScreen;
  const running = runDaemonTerminal(controller, { cwd, clientConfigDir: cwd, terminal, openBrowser, signal: abort.signal, voiceControl: { connect, ensure },
    createTui: themedTerminal => tui = new TuiAltScreen(themedTerminal) });
  cleanups.push(async () => { abort.abort(); await running; });
  const text = () => { tui.renderNow(true); return stripTerminalSequences(tui.getScreenLines().join('\n')); };
  await vi.waitFor(() => expect(controller.sessionId).toBe('session'));
  const remainingInput: string[] = [];
  tui.addInputListener(data => { remainingInput.push(data); return undefined; });
  const data = key === 'f8' ? '\x1b[19~' : '\x1b[57449u';
  input(data);
  expect(remainingInput).toEqual([data]);
  expect(text()).not.toContain('voice · listening');
  expect(connect).not.toHaveBeenCalled();
  expect(ensure).not.toHaveBeenCalled();
  expect(engine.dispatch).not.toHaveBeenCalled();

  input('/voice'); input('\r');
  await vi.waitFor(() => expect(text()).toContain('voice · listening'));
  expect(ensure).toHaveBeenCalledExactlyOnceWith({ agentDir: cwd });
  expect(write).not.toHaveBeenCalledWith('\x1b[?1004h');
  input(data);
  update({ phase: 'speaking' });
  expect(text()).toContain('voice · speaking');
  abort.abort(); await running;
  expect(write).not.toHaveBeenCalledWith('\x1b[?1004l');
  expect(engine.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'session' }, { type: 'call.start' }]);
  expect(engine.close).toHaveBeenCalledOnce();
});

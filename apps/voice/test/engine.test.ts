import { HostVoiceConnectParamsSchema, parseSchema } from '@felan-ai/session-protocol';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AudioPeer, VoiceAnnouncement, VoiceBroker, VoiceEngineHandle, VoiceLevel, VoiceProgress, VoiceSessions, VoiceSession, VoiceSettings, VoiceSettingsUpdate,
} from '../src/contracts.js';
import { voiceSessionRef, type VoiceSessionRef } from '../src/contracts.js';
import { createVoiceEngine, type VoiceEngineOptions } from '../src/engine/index.js';
import { DECLINED_DELEGATION_TEXT } from '../src/engine/instructions.js';
import type { VoiceKeyMonitor, VoiceKeyMonitorStatus } from '@felan-ai/voice';

const UPDATE_TAG = '[Felan update, not the user]';

type Wire = Readonly<Record<string, unknown>>;
const settings: VoiceSettings = { provider: 'openai-codex', model: 'gpt-live-1.1-codex', voice: 'marin', key: 'f8', updates: 'immediate' };
const rightOption = { ...settings, key: 'right-option' };
const summaries: VoiceSession[] = [{ ref: voiceSessionRef('sess-1'), title: 'auth-flow', state: 'working' }];
const tools = ['list_sessions', 'send_message', 'read_session'].map(name => ({ type: 'function' as const, name, description: name, parameters: {} }));

function feed<T>() {
  const listeners = new Set<(value: T) => void>();
  return {
    on(listener: (value: T) => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    emit(value: T) { for (const listener of listeners) listener(value); },
  };
}

function fakePeer() {
  const events = feed<unknown>();
  const playback = feed<boolean>();
  const levels = feed<VoiceLevel>();
  const states = feed<Parameters<Parameters<AudioPeer['onState']>[0]>[0]>();
  const peer = {
    createOffer: vi.fn<AudioPeer['createOffer']>().mockResolvedValue('offer'),
    applyAnswer: vi.fn<AudioPeer['applyAnswer']>().mockResolvedValue(undefined),
    send: vi.fn<AudioPeer['send']>(),
    setInputMuted: vi.fn<AudioPeer['setInputMuted']>(),
    setSpeakerSuppressed: vi.fn<AudioPeer['setSpeakerSuppressed']>(),
    onEvent: events.on, onPlayback: playback.on, onLevel: levels.on, onState: states.on,
    close: vi.fn<AudioPeer['close']>().mockResolvedValue(undefined),
  };
  return {
    peer, event: events.emit, playback: playback.emit, level: levels.emit, state: states.emit,
    sent: (): Wire[] => peer.send.mock.calls.map(([event]) => event),
  };
}

function fakeMonitor(status: VoiceKeyMonitorStatus = { available: true }) {
  const keys = feed<'down' | 'up' | 'cancel'>();
  const statuses = feed<VoiceKeyMonitorStatus>();
  const monitor = { status, arm: vi.fn<(armed: boolean) => void>(), onKey: keys.on, onStatus: statuses.on,
    close: vi.fn(async () => {}) } satisfies VoiceKeyMonitor;
  return { monitor, emit: keys.emit, status: statuses.emit };
}

const engines: VoiceEngineHandle[] = [];
beforeEach(() => vi.useFakeTimers());
afterEach(async () => {
  for (const engine of engines.splice(0)) await engine.close();
  vi.useRealTimers();
});

function setup(options: Partial<VoiceEngineOptions> = {}) {
  const audio = fakePeer();
  const change = feed<void>();
  const announcements = feed<VoiceAnnouncement>();
  const progress = feed<VoiceProgress>();
  let focus: VoiceSessionRef | undefined = voiceSessionRef('sess-1');
  let current = summaries;
  const sessions = {
    tools: [...tools], focus: () => focus, snapshot: () => current, onChange: change.on, onAnnouncement: announcements.on,
    onProgress: progress.on,
    focusContext: vi.fn<VoiceSessions['focusContext']>().mockResolvedValue(undefined),
    setFocus: vi.fn<VoiceSessions['setFocus']>(session => { focus = session; change.emit(); }),
    execute: vi.fn<VoiceSessions['execute']>().mockResolvedValue('{}'), delivered: vi.fn<VoiceSessions['delivered']>(),
    start: vi.fn<VoiceSessions['start']>().mockResolvedValue(undefined), close: vi.fn<VoiceSessions['close']>().mockResolvedValue(undefined),
  };
  const broker = {
    connect: vi.fn<VoiceBroker['connect']>().mockResolvedValue({ answer: 'answer' }),
    route: vi.fn<VoiceBroker['route']>().mockResolvedValue({ output: [message('Done.')] }),
  };
  const createPeer = vi.fn(() => audio.peer);
  const engine = createVoiceEngine({ settings, sessions, broker, createPeer, now: Date.now, ...options });
  engines.push(engine);
  return {
    ...audio, broker, sessions, createPeer, engine, announce: announcements.emit, progress: progress.emit,
    snapshot(next: VoiceSession[]) { current = next; change.emit(); },
    async call() { engine.dispatch({ type: 'call.start' }); await tick(); },
    key(action: 'down' | 'up' | 'tap') { engine.dispatch({ type: 'key', action }); },
  };
}

const tick = (ms = 0) => vi.advanceTimersByTimeAsync(ms);
const delegation = (id = 'del-1', text = 'What is this session doing?') => ({
  type: 'delegation.created', item: { id, type: 'delegation', target: 'client', content: [{ type: 'input_text', text }] },
});
const message = (text: string) => ({ type: 'message' as const, text });
const userMessage = (text: string) => ({ ...message(text), role: 'user' });
const tool = (callId: string, name: string, args = '{}') => ({ type: 'function_call' as const, callId, name, arguments: args });
const toolOutput = (callId: string, output: string) => ({ type: 'function_call_output', callId, output });
const spoke = (id: string, text: string) => ({
  type: 'delegation.context.append', delegation_item_id: id, channel: 'speakable', content: [{ type: 'input_text', text }],
});
const commentary = (id: string, text: string) => ({ ...spoke(id, text), channel: 'commentary' });
const decline = (id: string) => ({ ...spoke(id, DECLINED_DELEGATION_TEXT), channel: 'commentary' });
const update = (text: string, channel: 'speakable' | 'commentary' = 'commentary') => ({ type: 'session.context.append', channel, content: [{ type: 'input_text', text }] });
const talk = (speaker: 'input' | 'output', text: string) => ({ type: `${speaker}_transcript.added`, item: { text } });
const turnCreated = (role: 'user' | 'assistant') => ({ type: 'turn.created', turn: { role } });
const turnDone = (role: 'user' | 'assistant', transcript?: string) => ({ type: 'turn.done', turn: { role, transcript } });
const announcement = (id: string, text = 'Safari passes'): VoiceAnnouncement => ({
  id, title: 'auth-flow', ref: voiceSessionRef('sess-1'), kind: 'finished', text,
});

describe('Right Option monitor', () => {
  it('starts when the host supplies a monitor, remains unarmed without focus, and only arms on focus transitions', async () => {
    const native = fakeMonitor();
    const keys = vi.fn(async () => native.monitor);
    const { engine } = setup({ settings: rightOption, keys });
    await tick();
    expect(keys).toHaveBeenCalledOnce();
    native.emit('down');
    expect(engine.status().phase).toBe('off');
    for (const focused of [true, true, false]) engine.dispatch({ type: 'window', focused });
    expect(native.monitor.arm.mock.calls).toEqual([[false], [true], [false]]);
    await engine.close();
    expect(native.monitor.close).toHaveBeenCalledOnce();
  });

  it('starts and closes the monitor when the key changes on settings reload', async () => {
    const first = fakeMonitor();
    const second = fakeMonitor();
    const keys = vi.fn().mockResolvedValueOnce(first.monitor).mockResolvedValueOnce(second.monitor);
    const loadSettings = vi.fn().mockResolvedValueOnce(rightOption).mockResolvedValueOnce(settings).mockResolvedValueOnce(rightOption);
    const h = setup({ keys, loadSettings });
    h.engine.dispatch({ type: 'window', focused: true });
    await tick();
    expect(keys).not.toHaveBeenCalled();
    await h.call();
    expect(first.monitor.arm).toHaveBeenCalledExactlyOnceWith(true);
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(first.monitor.close).toHaveBeenCalledOnce();
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(keys).toHaveBeenCalledTimes(2);
    expect(second.monitor.arm).toHaveBeenCalledExactlyOnceWith(true);
    await h.engine.close();
    expect(second.monitor.close).toHaveBeenCalledOnce();
  });

  it('closes a monitor that finishes starting after shutdown without arming it', async () => {
    const native = fakeMonitor();
    const ready = Promise.withResolvers<VoiceKeyMonitor>();
    const keys = vi.fn(() => ready.promise);
    const { engine } = setup({ settings: rightOption, keys });
    engine.dispatch({ type: 'window', focused: true });
    await tick();
    const closed = engine.close();
    ready.resolve(native.monitor);
    await closed;
    expect(native.monitor.arm).not.toHaveBeenCalled();
    expect(native.monitor.close).toHaveBeenCalledOnce();
  });

  it('routes down/up/cancel and does not let chords start a call', async () => {
    const native = fakeMonitor();
    const { engine } = setup({ settings: rightOption, keys: () => native.monitor });
    engine.dispatch({ type: 'window', focused: true });
    await tick();
    native.emit('down');
    await tick(50);
    expect(engine.status()).toMatchObject({ mode: 'push-to-talk', micMuted: false });
    native.emit('up');
    expect(engine.status()).toMatchObject({ mode: 'idle', micMuted: true });
    for (let i = 0; i < 2; i++) {
      await tick(50);
      native.emit('down');
      expect(engine.status()).toMatchObject({ mode: 'push-to-talk', micMuted: false });
      native.emit('cancel');
      expect(engine.status()).toMatchObject({ mode: 'idle', micMuted: true });
    }
    await tick(400);
    expect(engine.status().notice).toBeUndefined();
    native.emit('down');
    engine.dispatch({ type: 'window', focused: false });
    native.emit('up');
    expect(engine.status()).toMatchObject({ mode: 'idle', micMuted: true });
  });

  it('publishes the initial permission status, clears it, and reports a failure', async () => {
    const native = fakeMonitor({ available: false, reason: 'permission', message: 'permission denied' });
    const { engine } = setup({ settings: rightOption, keys: () => native.monitor });
    await tick();
    expect(engine.status().notice).toBe('Right Option needs Accessibility access for your terminal app: System Settings → Privacy & Security → Accessibility.');
    native.status({ available: true });
    expect(engine.status().notice).toBeUndefined();
    native.status({ available: false, reason: 'failed', message: 'The helper stopped.' });
    expect(engine.status().error).toBe('Right Option monitor failed: The helper stopped.');
  });
});

describe('call lifecycle', () => {
  it('connects on demand, mutes on release, reuses the warm connection, then closes it', async () => {
    const h = setup();
    expect(h.engine.status()).toMatchObject({ phase: 'off', micMuted: true, mode: 'idle' });
    h.key('down');
    expect(h.engine.status().phase).toBe('connecting');
    await tick(250);
    expect(h.peer.createOffer).toHaveBeenCalledWith({ inputMuted: true });
    expect(h.broker.connect).toHaveBeenCalledWith({
      provider: settings.provider, model: settings.model, offer: 'offer', session: {
        instructions: expect.stringContaining('This call is how the user talks to you; it is not a session'),
        audio: { output: { voice: settings.voice } }, delegation: { type: 'client', ack_filler: true },
      },
    }, expect.any(AbortSignal));
    const instructions = h.broker.connect.mock.calls[0]?.[0].session.instructions;
    expect(instructions).toContain('each Felan session is one piece of your own work on a project');
    expect(instructions).toContain('"This call" and "our conversation" mean the voice call.');
    expect(instructions).toContain('If "session" is ambiguous, assume a Felan session and delegate.');
    expect(instructions).toContain("Use client delegation for every request about the user's work");
    expect(instructions).toContain('Never answer those from the call or your own knowledge; delegate, even for a status check.');
    expect(h.peer.applyAnswer).toHaveBeenCalledWith('answer');
    expect(h.engine.status()).toMatchObject({ phase: 'listening', micMuted: false, mode: 'push-to-talk' });
    h.key('up');
    expect(h.engine.status()).toMatchObject({ phase: 'listening', micMuted: true, mode: 'idle' });
    await tick(59_000);
    h.key('down');
    await tick(500);
    h.key('up');
    await tick(59_999);
    expect(h.peer.close).not.toHaveBeenCalled();
    await tick(1);
    expect(h.engine.status()).toMatchObject({ phase: 'off', micMuted: true });
    expect(h.createPeer).toHaveBeenCalledOnce();
    expect(h.peer.close).toHaveBeenCalledOnce();
    expect(h.sessions.close).not.toHaveBeenCalled();
    expect(h.peer.setInputMuted.mock.calls).toEqual([[false], [true], [false], [true]]);
    expect(h.sent()).toEqual([]);
  });

  it('leaves the mic muted if the key is released while connecting, and shows the short tap hint', async () => {
    const h = setup();
    const answer = Promise.withResolvers<void>();
    h.peer.applyAnswer.mockReturnValue(answer.promise);
    h.key('down');
    await tick(100);
    h.key('up');
    answer.resolve();
    await tick(300);
    expect(h.engine.status()).toMatchObject({ phase: 'listening', micMuted: true, mode: 'idle', notice: 'Hold F8 to talk · double-tap for a call' });
    expect(h.peer.setInputMuted.mock.calls).toEqual([[true]]);
    expect(h.sent()).toEqual([]);
  });

  it('reloads settings on the next connect without changing the current call', async () => {
    const updated = { ...settings, provider: 'openai', model: 'gpt-live', voice: 'alloy', key: 'f9' };
    let current = settings;
    const loadSettings = vi.fn(async () => current);
    const h = setup({ loadSettings });
    expect(h.engine.status().settings).toEqual(settings);
    await h.call();
    expect(h.broker.connect).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      provider: settings.provider, model: settings.model, session: expect.objectContaining({ audio: { output: { voice: settings.voice } } }),
    }), expect.any(AbortSignal));

    current = updated;
    await h.call();
    expect(loadSettings).toHaveBeenCalledOnce();
    expect(h.engine.status()).toMatchObject({ phase: 'listening', mode: 'call', settings });
    h.engine.dispatch({ type: 'call.end' });
    h.key('down');
    await tick();
    expect(loadSettings).toHaveBeenCalledTimes(2);
    expect(h.broker.connect).toHaveBeenNthCalledWith(2, expect.objectContaining({
      provider: updated.provider, model: updated.model, session: expect.objectContaining({ audio: { output: { voice: updated.voice } } }),
    }), expect.any(AbortSignal));
    expect(h.engine.status()).toMatchObject({ phase: 'listening', mode: 'push-to-talk', settings: updated });
    h.event(talk('input', 'Read my session'));
    h.event(delegation());
    await tick();
    expect(h.broker.route).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ provider: updated.provider }), expect.any(AbortSignal));
  });

  it('saves a client settings change, publishes choices and applies the language to the next call', async () => {
    let current: VoiceSettings = settings;
    const saveSettings = vi.fn(async (update: VoiceSettingsUpdate) => {
      if (update.language === null) throw new Error('Could not save.');
      current = { ...current, ...update.language ? { language: update.language } : {} };
    });
    const voiceModels = vi.fn(async () => [{ provider: 'openai-codex', id: 'gpt-live-1.1-codex', label: 'GPT-Live', login: 'Codex',
      billing: 'plan' as const, available: true, voices: ['marin'] }]);
    const h = setup({ loadSettings: async () => current, saveSettings, voiceModels });
    await tick();
    expect(h.engine.status().choices?.models).toEqual([{ model: 'openai-codex/gpt-live-1.1-codex', label: 'GPT-Live · gpt-live-1.1-codex — Codex · signed in · plan usage', available: true, voices: ['marin'] }]);
    await h.call();
    h.engine.dispatch({ type: 'settings', settings: { language: 'bg' } });
    await tick();
    expect(saveSettings).toHaveBeenCalledExactlyOnceWith({ language: 'bg' });
    expect(h.engine.status()).toMatchObject({ settings: { language: 'bg' }, notice: 'Voice settings saved for the next call.' });
    expect(h.broker.connect.mock.calls[0]![0].session.instructions).not.toContain('Always speak');

    h.engine.dispatch({ type: 'settings', settings: { language: null } });
    await tick();
    expect(h.engine.status()).toMatchObject({ settings: { language: 'bg' }, error: 'Could not save.' });
    h.engine.dispatch({ type: 'call.end' });
    await tick();
    expect(h.engine.status().notice).toBeUndefined();
    await h.call();
    expect(h.broker.connect.mock.calls[1]![0].session.instructions).toContain('Always speak Bulgarian,');
  });

  it('fails with the setup hint and does not create a peer when no model is configured', async () => {
    const h = setup({ loadSettings: async () => undefined });
    await h.call();
    expect(h.engine.status()).toMatchObject({ phase: 'off', micMuted: true, mode: 'idle', error: 'Choose a voice model with /voice setup.' });
    expect(h.engine.status().settings).toBeUndefined();
    expect(h.createPeer).not.toHaveBeenCalled();
    expect(h.broker.connect).not.toHaveBeenCalled();
  });

  it('reports settings completion despite a key permission notice and an existing call error', async () => {
    let current = rightOption;
    const monitor = fakeMonitor({ available: false, reason: 'permission' });
    const saveSettings = vi.fn(async (update: VoiceSettingsUpdate) => {
      if (update.language === null) throw new Error('Settings write failed.');
      current = { ...current, ...(update.language ? { language: update.language } : {}) };
    });
    const h = setup({ settings: current, keys: async () => monitor.monitor, loadSettings: async () => current, saveSettings });
    h.broker.connect.mockRejectedValueOnce(new Error('Call failed.'));
    await h.call();
    expect(h.engine.status()).toMatchObject({ error: 'Call failed.', notice: expect.stringContaining('Accessibility access') });
    h.engine.dispatch({ type: 'settings', settings: { language: 'bg' } });
    await tick();
    expect(h.engine.status()).toMatchObject({ settings: { language: 'bg' }, notice: 'Voice settings saved.', error: 'Call failed.' });
    h.engine.dispatch({ type: 'settings', settings: { language: null } });
    await tick();
    expect(h.engine.status()).toMatchObject({ notice: 'Could not save voice settings.', error: 'Settings write failed.' });
  });

  it('refreshes model availability after login without restarting and stops polling after close', async () => {
    const model = { provider: 'openai-codex', id: 'gpt-live-1.1-codex', label: 'GPT-Live', login: 'Codex',
      billing: 'plan' as const, available: false, voices: ['marin'] };
    const voiceModels = vi.fn(async () => [{ ...model }]);
    const h = setup({ voiceModels });
    await tick();
    expect(h.engine.status().choices?.models[0]?.available).toBe(false);
    model.available = true;
    await tick(5_000);
    expect(h.engine.status().choices?.models[0]?.available).toBe(true);
    expect(voiceModels).toHaveBeenCalledTimes(2);
    await h.engine.close();
    await tick(10_000);
    expect(voiceModels).toHaveBeenCalledTimes(2);
  });

  it('polls model availability only while a front end is connected', async () => {
    const voiceModels = vi.fn(async () => [{ provider: 'openai-codex', id: 'gpt-live-1.1-codex', label: 'GPT-Live', login: 'Codex',
      billing: 'plan' as const, available: true, voices: ['marin'] }]);
    let count = 0;
    const listeners = new Set<(count: number) => void>();
    const connect = (next: number) => { count = next; for (const listener of listeners) listener(count); };
    const h = setup({ voiceModels, frontEnds: { count: () => count, onChange: listener => { listeners.add(listener); return () => listeners.delete(listener); } } });
    await tick();
    await tick(30_000);
    expect(voiceModels).toHaveBeenCalledTimes(1);
    connect(1);
    await tick();
    expect(voiceModels).toHaveBeenCalledTimes(2);
    await tick(5_000);
    expect(voiceModels).toHaveBeenCalledTimes(3);
    connect(0);
    await tick(5_000);
    await tick(30_000);
    expect(voiceModels).toHaveBeenCalledTimes(4);
    await h.engine.close();
    expect(listeners.size).toBe(0);
  });

  it('publishes the settings loader error without opening a peer', async () => {
    const h = setup({ loadSettings: vi.fn().mockRejectedValue(new Error('Could not read voice settings')) });
    await h.call();
    expect(h.engine.status()).toMatchObject({ phase: 'off', micMuted: true, mode: 'idle', settings, error: 'Could not read voice settings' });
    expect(h.createPeer).not.toHaveBeenCalled();
  });

  it('honors a release while settings load and shows the new key in the hint', async () => {
    const pending = Promise.withResolvers<VoiceSettings>();
    const loadSettings = vi.fn(() => pending.promise);
    const h = setup({ loadSettings });
    h.key('down');
    await tick(100);
    expect(loadSettings).toHaveBeenCalledOnce();
    expect(h.createPeer).not.toHaveBeenCalled();
    h.key('up');
    await tick(300);
    const updated = { ...settings, key: 'f9' };
    pending.resolve(updated);
    await tick();
    expect(h.engine.status()).toMatchObject({
      phase: 'listening', micMuted: true, mode: 'idle', settings: updated, notice: 'Hold F9 to talk · double-tap for a call',
    });
    expect(h.peer.createOffer).toHaveBeenCalledWith({ inputMuted: true });
    expect(h.peer.setInputMuted.mock.calls).toEqual([[true]]);
    expect(h.sent()).toEqual([]);
  });

  it('ignores a stale settings load after an attempt ends', async () => {
    const pending = Promise.withResolvers<VoiceSettings>();
    const updated = { ...settings, key: 'f9' };
    const loadSettings = vi.fn<NonNullable<VoiceEngineOptions['loadSettings']>>()
      .mockReturnValueOnce(pending.promise).mockResolvedValueOnce(updated);
    const h = setup({ loadSettings });
    await h.call();
    expect(h.engine.status().phase).toBe('connecting');
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(h.engine.status()).toMatchObject({ phase: 'listening', settings: updated });
    pending.resolve(settings);
    await tick();
    expect(h.engine.status()).toMatchObject({ phase: 'listening', settings: updated });
    expect(h.createPeer).toHaveBeenCalledOnce();
    expect(h.broker.connect).toHaveBeenCalledOnce();
  });

  it.each(['down/up', 'tap'])('double %s starts and ends a call', async gestures => {
    const h = setup();
    async function twice() {
      for (let i = 0; i < 2; i++) {
        if (gestures === 'tap') h.key('tap');
        else { h.key('down'); await tick(80); h.key('up'); }
        await tick(80);
      }
    }
    await twice();
    await tick(61_000);
    expect(h.engine.status()).toMatchObject({ phase: 'listening', micMuted: false, mode: 'call' });
    await twice();
    expect(h.engine.status()).toMatchObject({ phase: 'off', micMuted: true, mode: 'idle' });
    expect(h.sessions.close).not.toHaveBeenCalled();
    expect(h.peer.close).toHaveBeenCalledOnce();
    h.engine.dispatch({ type: 'shutdown' });
    await h.engine.close();
    expect(h.sessions.start).toHaveBeenCalledOnce();
    expect(h.sessions.close).toHaveBeenCalledOnce();
  });

  it('publishes the broker error and tears down the peer', async () => {
    const h = setup();
    h.broker.connect.mockRejectedValue(new Error('Voice model is unavailable'));
    await h.call();
    expect(h.engine.status()).toMatchObject({ phase: 'off', micMuted: true, mode: 'idle', error: 'Voice model is unavailable' });
    expect(h.peer.applyAnswer).not.toHaveBeenCalled();
    expect(h.peer.close).toHaveBeenCalledOnce();
  });

  it('aborts in-flight setup and ignores a late broker answer', async () => {
    const h = setup();
    const reply = Promise.withResolvers<{ answer: string }>();
    h.broker.connect.mockReturnValueOnce(reply.promise);
    await h.call();
    expect(h.engine.status().phase).toBe('connecting');
    h.engine.dispatch({ type: 'call.end' });
    expect(h.broker.connect.mock.calls[0]?.[1].aborted).toBe(true);
    reply.resolve({ answer: 'late' });
    await tick();
    expect(h.peer.applyAnswer).not.toHaveBeenCalled();
    expect(h.peer.close).toHaveBeenCalledOnce();
    expect(h.engine.status().phase).toBe('off');
  });

  it('does not open a second peer until the previous audio peer closes', async () => {
    const first = fakePeer();
    const second = fakePeer();
    const release = Promise.withResolvers<void>();
    first.peer.close.mockReturnValue(release.promise);
    const createPeer = vi.fn().mockReturnValueOnce(first.peer).mockReturnValueOnce(second.peer);
    const h = setup({ createPeer });
    await h.call();
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(createPeer).toHaveBeenCalledOnce();
    expect(h.engine.status().phase).toBe('connecting');
    release.resolve();
    await tick();
    expect(createPeer).toHaveBeenCalledTimes(2);
    expect(h.engine.status().phase).toBe('listening');
  });
});

describe('muted calls', () => {
  const mute = (h: ReturnType<typeof setup>, muted = true) => h.engine.dispatch({ type: 'mute', muted });

  it('mutes and unmutes a call, and starts the next call unmuted', async () => {
    const h = setup();
    await h.call();
    expect(h.engine.status()).toMatchObject({ phase: 'listening', mode: 'call', micMuted: false });
    mute(h);
    expect(h.engine.status()).toMatchObject({ phase: 'listening', mode: 'call', micMuted: true });
    mute(h, false);
    expect(h.engine.status().micMuted).toBe(false);
    mute(h);
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(h.engine.status()).toMatchObject({ mode: 'call', micMuted: false });
    expect(h.peer.setInputMuted.mock.calls).toEqual([[false], [true], [false], [true], [false]]);
  });

  it('keeps the microphone closed when the call is muted while it connects', async () => {
    const h = setup();
    h.engine.dispatch({ type: 'call.start' });
    mute(h);
    await tick();
    expect(h.engine.status()).toMatchObject({ phase: 'listening', mode: 'call', micMuted: true });
    expect(h.peer.setInputMuted.mock.calls).toEqual([[true]]);
  });

  it('ignores mute outside a call, including push-to-talk', async () => {
    const h = setup();
    mute(h);
    h.key('down');
    await tick(300);
    mute(h);
    expect(h.engine.status()).toMatchObject({ mode: 'push-to-talk', micMuted: false });
    await h.call();
    expect(h.engine.status()).toMatchObject({ mode: 'call', micMuted: false });
    expect(h.peer.setInputMuted.mock.calls).toEqual([[false]]);
  });

  it('holding the talk key in a muted call does not unmute, interrupt Felan, hold back updates or count as speech', async () => {
    const h = setup();
    await h.call();
    mute(h);
    h.playback(true);
    h.key('down');
    await tick(500);
    expect(h.engine.status()).toMatchObject({ phase: 'speaking', mode: 'call', micMuted: true });
    expect(h.peer.setSpeakerSuppressed).not.toHaveBeenCalled();
    h.event(delegation());
    expect(h.sent()).toEqual([decline('del-1')]);
    h.playback(false);
    h.announce(announcement('one'));
    await tick();
    expect(h.sent()).toHaveLength(2);
    h.key('up');
    expect(h.engine.status().micMuted).toBe(true);
    expect(h.peer.setInputMuted.mock.calls).toEqual([[false], [true]]);
  });

  it.each([['down', 'up', 'down', 'up'], ['tap', 'tap']] as const)('ends a muted call when the talk key is double-tapped with %s', async (...keys) => {
    const h = setup();
    await h.call();
    mute(h);
    for (const key of keys) { h.key(key); await tick(50); }
    expect(h.engine.status()).toMatchObject({ phase: 'off', mode: 'idle' });
  });

  it('finishes a request spoken before the mute without interrupting Felan', async () => {
    const h = setup();
    await h.call();
    h.playback(true);
    mute(h);
    h.event(talk('input', 'Deploy it'));
    h.event(delegation());
    await tick(1_500);
    expect(h.peer.setSpeakerSuppressed).not.toHaveBeenCalled();
    expect(h.engine.status()).toMatchObject({ phase: 'speaking', captions: [expect.objectContaining({ speaker: 'user', text: 'Deploy it', final: true })] });
    expect(h.broker.route).toHaveBeenCalledOnce();
  });

  it('does not treat a user turn without words as speech while muted', async () => {
    const h = setup();
    await h.call();
    h.playback(true);
    mute(h);
    h.event(turnCreated('user'));
    h.event(turnDone('user'));
    h.event(delegation());
    await tick();
    expect(h.peer.setSpeakerSuppressed).not.toHaveBeenCalled();
    expect(h.sent()).toEqual([decline('del-1')]);
    expect(h.broker.route).not.toHaveBeenCalled();
  });
});

describe('sound levels', () => {
  it('reports levels during a call and one silence when it ends', async () => {
    const h = setup();
    const levels = vi.fn();
    const stopped = vi.fn();
    h.engine.onLevel(levels);
    h.engine.onLevel(stopped)();
    await h.call();
    h.level({ input: 0.5, output: 0.25 });
    h.engine.dispatch({ type: 'call.end' });
    h.level({ input: 1, output: 1 });
    h.engine.dispatch({ type: 'call.end' });
    expect(levels.mock.calls).toEqual([[{ input: 0.5, output: 0.25 }], [{ input: 0, output: 0 }]]);
    expect(stopped).not.toHaveBeenCalled();
  });

  it('keeps reporting levels for the reply after push-to-talk is released', async () => {
    const h = setup();
    const levels = vi.fn();
    h.engine.onLevel(levels);
    h.key('down');
    await tick(300);
    h.key('up');
    h.level({ input: 0, output: 0.75 });
    expect(levels.mock.calls).toEqual([[{ input: 0, output: 0.75 }]]);
    await tick(60_000);
    expect(h.engine.status().phase).toBe('off');
    expect(levels.mock.calls.slice(1)).toEqual([[{ input: 0, output: 0 }]]);
  });
});

describe('client delegation', () => {
  it('declines delegation before user speech and again after an update, then routes a real request', async () => {
    const log = vi.fn();
    const h = setup({ log });
    h.broker.route.mockResolvedValueOnce({ output: [tool('real', 'list_sessions')] });
    await h.call();
    h.event(delegation('before-speech', 'Private text from startup context'));
    h.event(turnDone('user', 'Thanks'));
    h.event(turnDone('assistant', 'You are welcome.'));
    h.announce(announcement('update'));
    await tick();
    h.event(delegation('after-update', 'Private text from the update'));
    await tick();
    expect(h.sent()).toEqual([
      decline('before-speech'), update(`${UPDATE_TAG} Work started in Felan, not on this call: the run in session "auth-flow" finished. Details: "Safari passes"`),
      decline('after-update'),
    ]);
    expect(h.broker.route).not.toHaveBeenCalled();
    expect(h.sessions.execute).not.toHaveBeenCalled();
    expect(log.mock.calls).toEqual(Array.from({ length: 2 }, () => ['Voice delegation declined without user speech']));

    h.event(talk('input', 'List my sessions'));
    h.event(delegation('after-update', 'Replay the declined request'));
    h.event(delegation('real', 'List my sessions'));
    await tick();
    expect(h.broker.route).toHaveBeenCalledTimes(2);
    expect(h.broker.route.mock.calls[0]?.[0].input).toEqual([userMessage('List my sessions')]);
    expect(h.broker.route.mock.calls[0]?.[0].instructions).toContain(`"speaker":"felan update","text":"${UPDATE_TAG}`);
    expect(h.broker.route.mock.calls[0]?.[0].instructions).not.toContain('Private text');
    expect(h.sessions.execute).toHaveBeenCalledOnce();
    expect(h.sent().slice(3)).toEqual([spoke('real', 'Done.')]);
  });

  it('routes a push-to-talk request that arrives before its transcript', async () => {
    const h = setup();
    h.key('down');
    await tick(300);
    h.event(delegation('held', 'List my sessions'));
    await tick();
    expect(h.broker.route).toHaveBeenCalledOnce();
    expect(h.sent()).toEqual([spoke('held', 'Done.')]);
  });

  it('joins the request and routes through multiple tool steps before replying on that delegation', async () => {
    const h = setup();
    const list = tool('c1', 'list_sessions');
    const steer = tool('c2', 'send_message', '{"session_id":"sess-1","delivery":"steer","text":"Check Safari too"}');
    const read = tool('c3', 'read_session', '{"session_id":"sess-1"}');
    h.broker.route.mockResolvedValueOnce({ output: [message('Let me check.'), list, steer] })
      .mockResolvedValueOnce({ output: [read] }).mockResolvedValueOnce({ output: [message('The session is testing auth in Safari.')] });
    h.sessions.execute.mockImplementationOnce(async () => {
      h.sessions.setFocus(voiceSessionRef('sess-2'));
      h.snapshot([{ ...summaries[0]!, detail: 'Tests in progress' }]);
      return '{"count":1}';
    }).mockResolvedValueOnce('{}').mockResolvedValueOnce('{"error":"missing"}');
    await h.call();
    h.event(turnDone('user', 'Please check auth'));
    h.event({ type: 'delegation.created', item: { id: 'auth', type: 'delegation', target: 'client', user_bidi_turn_id: 'turn-1', content: [
      { type: 'input_text', text: ' What is' }, { type: 'output_text', text: 'not input' }, { type: 'input_text', text: ' this session doing? ' },
    ] } });
    await tick();
    expect(h.broker.route).toHaveBeenCalledTimes(3);
    const input = [userMessage('What is this session doing?')];
    const afterFirst = [...input, list, toolOutput('c1', '{"count":1}'), steer, toolOutput('c2', '{}')];
    expect(h.broker.route).toHaveBeenNthCalledWith(1, {
      provider: settings.provider, tools, instructions: expect.stringContaining('Focused session ID: "sess-1"'), input,
    }, expect.any(AbortSignal));
    expect(h.broker.route.mock.calls[1]?.[0]).toMatchObject({ input: afterFirst });
    const instructions = h.broker.route.mock.calls[1]?.[0].instructions;
    expect(instructions).toContain('Focused session ID: "sess-2"');
    expect(instructions).toContain('"This session," "here" and "current" mean the focused Felan session.');
    expect(instructions).toContain('Tests in progress');
    expect(instructions).toContain('Please check auth');
    expect(h.broker.route.mock.calls[2]?.[0].input).toEqual([...afterFirst, read, toolOutput('c3', '{"error":"missing"}')]);
    expect(h.sessions.execute.mock.calls.map(([call, signal]) => [call.callId, signal.aborted])).toEqual([['c1', false], ['c2', false], ['c3', false]]);
    expect(h.sessions.execute).toHaveBeenNthCalledWith(1, { callId: 'c1', name: 'list_sessions', arguments: '{}' }, expect.any(AbortSignal),
      [{ speaker: 'user', text: 'Please check auth' }]);
    expect(h.sent()).toEqual([spoke('auth', 'The session is testing auth in Safari.')]);
    expect(h.engine.status().captions.filter(caption => caption.speaker === 'action').map(caption => caption.text))
      .toEqual(['Listed sessions', 'Steered auth-flow', 'Could not read auth-flow']);
  });

  it('instructs the router to list sessions and ask which one when there is no focus', async () => {
    const h = setup();
    h.sessions.setFocus(undefined);
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation());
    await tick();
    const instructions = h.broker.route.mock.calls[0]?.[0].instructions;
    expect(instructions).toContain('Focused session ID: null');
    expect(instructions).toContain('Use the focused session ID; if it is null, list sessions and ask which one.');
  });

  it('bounds requests and answers and chunks the answer on UTF-8 character boundaries', async () => {
    const h = setup();
    const request = 'A'.repeat(4_095);
    const reply = 'a'.repeat(499) + '🧪' + 'é'.repeat(2_000);
    h.broker.route.mockResolvedValueOnce({ output: [message(reply)] });
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation('unicode', `${request}🧪chars beyond the limit`));
    await tick();
    expect(h.broker.route.mock.calls[0]?.[0].input).toEqual([userMessage(request)]);
    const chunks = h.sent().map(event => (event['content'] as { text: string }[])[0]!.text);
    expect(chunks[0]).toBe('a'.repeat(499));
    expect(chunks[1]).toBe('🧪' + 'é'.repeat(248));
    expect(chunks.join('')).toBe('a'.repeat(499) + '🧪' + 'é'.repeat(1_796));
    expect(chunks.every(chunk => Buffer.byteLength(chunk) <= 500)).toBe(true);
    expect(h.sent()).toEqual(chunks.map(chunk => spoke('unicode', chunk)));
  });

  it('returns an unknown-tool result without invoking the session adapter', async () => {
    const h = setup();
    const call = tool('unknown', 'not_a_tool');
    h.broker.route.mockResolvedValueOnce({ output: [call] });
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation());
    await tick();
    expect(h.sessions.execute).not.toHaveBeenCalled();
    expect(h.broker.route.mock.calls[1]?.[0].input).toEqual([
      userMessage('What is this session doing?'), call, toolOutput('unknown', '{"error":"unknown session tool"}'),
    ]);
    expect(h.engine.status().captions).toMatchObject([{ speaker: 'action', text: 'Could not run a session action' }]);
    expect(h.sent()).toEqual([spoke('del-1', 'Done.')]);
  });

  it('returns a timed-out output, aborts that tool and ignores its late result', async () => {
    const h = setup();
    const slow = Promise.withResolvers<string>();
    h.sessions.execute.mockReturnValueOnce(slow.promise);
    h.broker.route.mockResolvedValueOnce({ output: [tool('c1', 'list_sessions')] });
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation());
    await tick(29_999);
    expect(h.broker.route).toHaveBeenCalledOnce();
    expect(h.sent()).toEqual([]);
    await tick(1);
    expect(h.sessions.execute.mock.calls[0]?.[1].aborted).toBe(true);
    expect(h.broker.route.mock.calls[1]?.[0].input.at(-1)).toEqual(toolOutput('c1', '{"error":"timed out"}'));
    slow.resolve('{"late":true}');
    await tick();
    expect(h.broker.route).toHaveBeenCalledTimes(2);
    expect(h.sent()).toEqual([spoke('del-1', 'Done.')]);
  });

  it('speaks a safe router failure without ending the call and logs the daemon message', async () => {
    const log = vi.fn();
    const h = setup({ log });
    h.broker.route.mockRejectedValueOnce(new Error('No Codex model is available for the voice router'));
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation());
    await tick();
    expect(h.sent()).toEqual([spoke('del-1', "I couldn't do that: the session router failed.")]);
    expect(h.engine.status()).toMatchObject({ phase: 'listening' });
    expect(log).toHaveBeenCalledWith('Voice router failed: No Codex model is available for the voice router');
  });

  it('stops after six routing steps', async () => {
    const h = setup();
    let next = 0;
    h.broker.route.mockImplementation(async () => ({ output: [tool(`c${++next}`, 'list_sessions')] }));
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation());
    await tick();
    expect(h.broker.route).toHaveBeenCalledTimes(6);
    expect(h.sessions.execute).toHaveBeenCalledTimes(6);
    expect(h.sent()).toEqual([spoke('del-1', "I couldn't do that: the request needed too many steps.")]);
  });

  it('enforces a total 60-second budget, including time queued, and ignores a late result', async () => {
    const h = setup();
    const pending = Promise.withResolvers<Awaited<ReturnType<VoiceBroker['route']>>>();
    h.broker.route.mockReturnValueOnce(pending.promise);
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation('slow'));
    h.event(delegation('queued'));
    await tick(59_999);
    expect(h.broker.route).toHaveBeenCalledOnce();
    expect(h.sent()).toEqual([]);
    await tick(1);
    expect(h.broker.route.mock.calls[0]?.[1].aborted).toBe(true);
    pending.resolve({ output: [message('Late.')] });
    await tick();
    expect(h.broker.route).toHaveBeenCalledOnce();
    expect(h.sent()).toEqual(['slow', 'queued'].map(id => spoke(id, 'That took too long, so I stopped.')));
  });

  it('keeps the warm push-to-talk peer open long enough to speak a delegation timeout', async () => {
    const h = setup();
    h.broker.route.mockReturnValueOnce(new Promise(() => {}));
    h.key('down');
    await tick(300);
    h.event(talk('input', 'Read my session'));
    h.key('up');
    await tick(1_000);
    h.event(delegation());
    await tick(59_000);
    expect(h.peer.close).not.toHaveBeenCalled();
    await tick(1_000);
    expect(h.sent()).toEqual([spoke('del-1', 'That took too long, so I stopped.')]);
    await tick(60_000);
    expect(h.peer.close).toHaveBeenCalledOnce();
  });

  it('routes in arrival order, ignores repeated delegation IDs and remembers completed exchanges', async () => {
    const h = setup();
    const pending = Promise.withResolvers<Awaited<ReturnType<VoiceBroker['route']>>>();
    h.broker.route.mockReturnValueOnce(pending.promise).mockResolvedValueOnce({ output: [message('Second reply.')] });
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation('first', 'First request'));
    h.event(delegation('first', 'Do not run'));
    h.event(delegation('second', 'Second request'));
    h.event(delegation('third', 'Third request'));
    await tick();
    expect(h.broker.route).toHaveBeenCalledOnce();
    expect(h.sent()).toEqual([]);
    pending.resolve({ output: [message('First reply.')] });
    await tick();
    h.event(delegation('second', 'Do not run after completion'));
    await tick();
    expect(h.broker.route).toHaveBeenCalledTimes(3);
    const first = [userMessage('First request'), { ...message('First reply.'), role: 'assistant' }];
    expect(h.broker.route.mock.calls[1]?.[0].input).toEqual([...first, userMessage('Second request')]);
    expect(h.broker.route.mock.calls[2]?.[0].input).toEqual([
      ...first, userMessage('Second request'), { ...message('Second reply.'), role: 'assistant' }, userMessage('Third request'),
    ]);
    expect(h.sent()).toEqual([spoke('first', 'First reply.'), spoke('second', 'Second reply.'), spoke('third', 'Done.')]);
  });

  it('remembers only the last four completed exchanges', async () => {
    const h = setup();
    await h.call();
    h.event(turnCreated('user'));
    for (let i = 0; i < 7; i++) h.event(delegation(`d${i}`, `Request ${i}`));
    await tick();
    expect(h.broker.route).toHaveBeenCalledTimes(7);
    expect(h.broker.route.mock.calls[6]?.[0].input).toEqual([
      ...[2, 3, 4, 5].flatMap(i => [userMessage(`Request ${i}`), { ...message('Done.'), role: 'assistant' }]),
      userMessage('Request 6'),
    ]);
  });

  it('ignores malformed or non-client delegations and obsolete Responses events', async () => {
    const h = setup();
    await h.call();
    const { item } = delegation();
    h.event({ type: 'delegation.created', item: { ...item, target: 'responses' } });
    h.event({ type: 'delegation.created', item: { ...item, type: 'message' } });
    h.event({ type: 'delegation.created', item: { ...item, id: '' } });
    h.event(delegation('blank', '   '));
    h.event({ type: 'response.event', event: { type: 'response.done' } });
    await tick();
    expect(h.broker.route).not.toHaveBeenCalled();
    expect(h.sent()).toEqual([]);
  });

  it('aborts routing and drops queued requests when the call ends', async () => {
    const first = fakePeer();
    const second = fakePeer();
    const h = setup({ createPeer: vi.fn().mockReturnValueOnce(first.peer).mockReturnValueOnce(second.peer) });
    const pending = Promise.withResolvers<Awaited<ReturnType<VoiceBroker['route']>>>();
    h.broker.route.mockReturnValueOnce(pending.promise);
    await h.call();
    first.event(turnCreated('user'));
    first.event(delegation('in-flight'));
    first.event(delegation('queued'));
    await tick();
    h.engine.dispatch({ type: 'call.end' });
    expect(h.broker.route.mock.calls[0]?.[1].aborted).toBe(true);
    await h.call();
    pending.resolve({ output: [tool('late', 'list_sessions')] });
    await tick();
    expect(h.broker.route).toHaveBeenCalledOnce();
    expect(h.sessions.execute).not.toHaveBeenCalled();
    expect(first.sent()).toEqual([]);
    expect(second.sent()).toEqual([]);
  });

  it('aborts tools on a dropped peer and retains conversation and completed exchanges', async () => {
    const first = fakePeer();
    const second = fakePeer();
    const h = setup({ createPeer: vi.fn().mockReturnValueOnce(first.peer).mockReturnValueOnce(second.peer) });
    const pending = Promise.withResolvers<string>();
    h.sessions.execute.mockReturnValueOnce(pending.promise);
    h.broker.route.mockResolvedValueOnce({ output: [message('Earlier reply.')] }).mockResolvedValueOnce({ output: [tool('c1', 'list_sessions')] });
    await h.call();
    first.event(turnDone('user', 'Earlier transcript'));
    first.event(delegation('earlier', 'Earlier request'));
    first.event(delegation('del-1'));
    await tick();
    first.state('failed');
    expect(h.engine.status()).toMatchObject({ phase: 'off', error: 'Voice connection dropped' });
    expect(h.sessions.execute.mock.calls[0]?.[1].aborted).toBe(true);
    await h.call();
    pending.resolve('{}');
    second.event(turnCreated('user'));
    second.event(delegation('del-1', 'New request'));
    await tick();
    expect(h.sessions.execute).toHaveBeenCalledOnce();
    expect(first.peer.close).toHaveBeenCalledOnce();
    expect(first.sent()).toEqual([spoke('earlier', 'Earlier reply.')]);
    expect(second.sent()).toEqual([spoke('del-1', 'Done.')]);
    expect(h.broker.route.mock.calls[2]?.[0].input).toEqual([
      userMessage('Earlier request'), { ...message('Earlier reply.'), role: 'assistant' }, userMessage('New request'),
    ]);
    expect(h.broker.route.mock.calls[2]?.[0].instructions).toContain('{"speaker":"user","text":"Earlier transcript"}');
  });

  it('includes earlier turns and actions at connect and in the router after call.end', async () => {
    const h = setup();
    h.broker.route.mockResolvedValueOnce({ output: [tool('c1', 'list_sessions')] });
    await h.call();
    const first = h.broker.connect.mock.calls[0]?.[0].session.instructions;
    expect(first).toContain('Focused session title: "auth-flow"');
    expect(first).toContain('Session overview: [{"title":"auth-flow","state":"working"}]');
    expect(first).not.toContain('Earlier conversation:');
    h.event(talk('input', 'Earlier'));
    h.event(turnDone('user', 'Earlier question'));
    h.event(delegation('earlier'));
    await tick();
    h.event(talk('output', 'Earlier reply'));
    await tick(1_501);
    h.engine.dispatch({ type: 'call.end' });
    h.snapshot([{ ...summaries[0]!, title: 'renamed', state: 'idle' }]);
    await h.call();
    const earlier = [
      'Earlier conversation:', '{"speaker":"user","text":"Earlier question"}',
      '{"speaker":"felan action","text":"Listed sessions"}', '{"speaker":"felan","text":"Earlier reply"}',
    ].join('\n');
    const second = h.broker.connect.mock.calls[1]?.[0].session.instructions;
    expect(second).toContain('Focused session title: "renamed"');
    expect(second).toContain('Session overview: [{"title":"renamed","state":"idle"}]');
    expect(second).toContain('Earlier Felan updates and actions:\n{"speaker":"felan action","text":"Listed sessions"}');
    expect(second).not.toContain('Earlier question');
    expect(second).not.toContain('Earlier reply');
    expect(h.broker.connect.mock.calls[1]?.[0].session.initial_items).toEqual([
      { type: 'message', role: 'user', content: [{ type: 'input_text', text: 'Earlier question' }] },
      { type: 'message', role: 'assistant', content: [{ type: 'output_text', text: 'Earlier reply' }] },
    ]);
    h.event(turnDone('user', 'Current transcript'));
    h.event(delegation('current', 'Follow up'));
    await tick();
    const instructions = h.broker.route.mock.calls[2]?.[0].instructions;
    expect(instructions).toContain('The earlier conversation is between the user and Felan Voice, not a session.');
    expect(instructions).toContain('Never report the call transcript as session status.');
    expect(instructions).toContain(`${earlier}\n{"speaker":"user","text":"Current transcript"}`);
    expect(h.broker.route.mock.calls[2]?.[0].input).toEqual([
      userMessage('What is this session doing?'), { ...message('Done.'), role: 'assistant' }, userMessage('Follow up'),
    ]);
  });
});

describe('conversation', () => {
  it('reconnects with long multibyte history inside the encoded session budget', async () => {
    const h = setup();
    h.broker.connect.mockImplementation(async input => {
      parseSchema(HostVoiceConnectParamsSchema, input);
      return { answer: 'answer' };
    });
    await h.call();
    for (let index = 0; index < 20; index++) {
      h.event(turnDone('user', `Question ${index}: ${'é'.repeat(1000)}`));
      h.event(turnDone('assistant', `Answer ${index}: ${'é'.repeat(1000)}`));
    }
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(h.engine.status().error).toBeUndefined();
    expect(h.engine.status()).toMatchObject({ phase: 'listening', mode: 'call' });
    const session = h.broker.connect.mock.calls[1]![0].session;
    expect(Buffer.byteLength(JSON.stringify(session))).toBeLessThanOrEqual(65_536);
    const history = session.initial_items as { content: { text: string }[] }[];
    expect(history.length).toBeGreaterThan(0);
    expect(history.length).toBeLessThan(40);
    expect(history.at(-1)?.content[0]?.text).toMatch(/^Answer 19:/u);
  });

  it('reads the focused exchange while the offer is pending and includes it at connect', async () => {
    const h = setup();
    const offer = Promise.withResolvers<string>();
    const context = { ref: voiceSessionRef('sess-1'), title: 'auth-flow', ask: 'Fix Safari', answer: 'The test now passes.' };
    h.peer.createOffer.mockReturnValueOnce(offer.promise);
    h.sessions.focusContext.mockResolvedValueOnce(context);
    await h.call();
    expect(h.sessions.focusContext).toHaveBeenCalledExactlyOnceWith(expect.any(AbortSignal));
    expect(h.broker.connect).not.toHaveBeenCalled();
    offer.resolve('offer');
    await tick();
    expect(h.broker.connect.mock.calls[0]?.[0].session.instructions)
      .toContain('Latest exchange in the focused session: {"ask":"Fix Safari","answer":"The test now passes."}');
    expect(h.broker.connect.mock.calls[0]?.[0].session).not.toHaveProperty('initial_items');
    h.engine.dispatch({ type: 'call.end' });
    expect(h.sessions.focusContext.mock.calls[0]?.[0].aborted).toBe(true);
  });

  it.each(['rejects', 'never resolves'] as const)('connects without focused context when the read %s', async mode => {
    const h = setup();
    if (mode === 'rejects') h.sessions.focusContext.mockRejectedValueOnce(new Error('Unavailable'));
    else h.sessions.focusContext.mockReturnValueOnce(new Promise(() => {}));
    await h.call();
    if (mode === 'never resolves') {
      expect(h.broker.connect).not.toHaveBeenCalled();
      await tick(5_000);
    }
    expect(h.engine.status().phase).toBe('listening');
    expect(h.broker.connect).toHaveBeenCalledOnce();
    expect(h.broker.connect.mock.calls[0]?.[0].session.instructions).not.toContain('Latest exchange in the focused session:');
  });

  it('keeps an available focused exchange when the session overview wait expires', async () => {
    const h = setup();
    h.sessions.start.mockReturnValueOnce(new Promise(() => {}));
    h.sessions.focusContext.mockResolvedValueOnce({ ref: voiceSessionRef('sess-1'), title: 'auth-flow', answer: 'Tests pass.' });
    await h.call();
    await tick(5_000);
    expect(h.broker.connect.mock.calls[0]?.[0].session.instructions).toContain('Latest exchange in the focused session: {"answer":"Tests pass."}');
  });

  it('waits for the first session sample before connecting, but not forever', async () => {
    for (const sampled of [true, false]) {
      const h = setup();
      let finish = () => {};
      h.sessions.start.mockReturnValueOnce(new Promise<void>(resolve => { finish = resolve; }));
      h.snapshot([]);
      await h.call();
      expect(h.broker.connect).not.toHaveBeenCalled();
      if (sampled) {
        h.snapshot([{ ref: voiceSessionRef('sess-9'), title: 'billing-fix', state: 'working' }]);
        finish();
        await tick();
      } else await tick(5_000);
      expect(h.broker.connect).toHaveBeenCalledOnce();
      expect(String(h.broker.connect.mock.calls[0]?.[0].session.instructions).includes('billing-fix')).toBe(sampled);
      await h.engine.close();
    }
  });

  it('merges by turn, finalizes both speakers, bounds captions, and coalesces status', async () => {
    const h = setup();
    await h.call();
    const status = vi.fn();
    h.engine.onStatus(status);
    h.event(talk('input', 'Hello'));
    h.event(talk('input', ' Felan'));
    h.event(turnDone('user'));
    h.event({ type: 'output_transcript.added', item: { text: 'Hi' } });
    expect(h.engine.status().phase).toBe('speaking');
    h.event(talk('output', '!'));
    h.event(turnDone('assistant'));
    await tick();
    expect(status).toHaveBeenCalledOnce();
    expect(h.engine.status().captions).toMatchObject([
      { speaker: 'user', text: 'Hello Felan', final: true }, { speaker: 'felan', text: 'Hi!', final: true },
    ]);
    for (let i = 0; i < 45; i++) h.event(turnDone('user', `Turn ${i}`));
    expect(h.engine.status().captions.map(caption => caption.text)).toEqual(Array.from({ length: 40 }, (_, i) => `Turn ${i + 5}`));
  });

  it('starts a new caption after a pause on a transcript-only stream', async () => {
    const h = setup();
    await h.call();
    h.event(talk('output', 'First reply'));
    await tick(1_500);
    expect(h.engine.status().phase).toBe('listening');
    h.event(talk('output', 'Second reply'));
    expect(h.engine.status().captions).toMatchObject([
      { text: 'First reply', final: true }, { text: 'Second reply', final: false },
    ]);
  });

  it('folds a delta before turn.created into the final assistant caption', async () => {
    const h = setup();
    await h.call();
    h.event(talk('output', 'Okay,'));
    const [first] = h.engine.status().captions;
    h.event(turnCreated('assistant'));
    h.event(talk('output', " I've asked it."));
    h.event(turnDone('assistant', "Okay, I've asked it."));
    expect(h.engine.status().captions).toEqual([
      { id: first?.id, speaker: 'felan', text: "Okay, I've asked it.", final: true },
    ]);
  });

  it('folds captions split by a pause and ignores whitespace differences when matching', async () => {
    const h = setup();
    await h.call();
    h.event(talk('output', '  It  works'));
    await tick(1_500);
    h.event(talk('output', ' now. '));
    expect(h.engine.status().captions).toHaveLength(2);
    h.event(turnDone('assistant', 'It works now.'));
    expect(h.engine.status().captions).toMatchObject([{ speaker: 'felan', text: 'It works now.', final: true }]);
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(h.broker.connect.mock.calls[1]?.[0].session.initial_items).toEqual([
      { type: 'message', role: 'assistant', content: [{ type: 'output_text', text: 'It works now.' }] },
    ]);
  });

  it('records a repeated final event with the same turn ID only once', async () => {
    const h = setup();
    await h.call();
    const done = { type: 'turn.done', turn: { role: 'user', id: 'turn', transcript: 'Hello.' } };
    h.event(done);
    h.event(done);
    h.event({ ...done, turn: { ...done.turn, id: 'next-turn' } });
    h.event(turnDone('assistant', 'Hi.'));
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(h.broker.connect.mock.calls[1]?.[0].session.initial_items).toEqual([
      { type: 'message', role: 'user', content: [{ type: 'input_text', text: 'Hello.' }] },
      { type: 'message', role: 'user', content: [{ type: 'input_text', text: 'Hello.' }] },
      { type: 'message', role: 'assistant', content: [{ type: 'output_text', text: 'Hi.' }] },
    ]);
  });

  it('folds a user caption when the transcript item and final turn IDs differ', async () => {
    const h = setup();
    await h.call();
    h.event({ type: 'input_transcript.added', item: { turn_id: 'a', text: 'Cool' } });
    const [first] = h.engine.status().captions;
    h.event({ type: 'turn.done', turn: { role: 'user', id: 'b', transcript: 'Cool stuff.' } });
    expect(h.engine.status().captions).toEqual([
      { id: first?.id, speaker: 'user', text: 'Cool stuff.', final: true },
    ]);
  });

  it('keeps an unmatched caption from an interrupted assistant turn', async () => {
    const h = setup();
    await h.call();
    h.event(talk('output', 'Wait'));
    h.event(turnCreated('assistant'));
    const [interrupted] = h.engine.status().captions;
    h.event(talk('output', 'Something'));
    h.event(turnDone('assistant', 'Something else'));
    expect(h.engine.status().captions).toMatchObject([
      interrupted, { speaker: 'felan', text: 'Something else', final: true },
    ]);
  });

  it('closes an open caption that does not match and appends the final transcript', async () => {
    const h = setup();
    await h.call();
    h.event(talk('output', 'Wait'));
    const [open] = h.engine.status().captions;
    h.event(turnDone('assistant', 'Something else'));
    expect(h.engine.status().captions).toMatchObject([
      { ...open, final: true }, { speaker: 'felan', text: 'Something else', final: true },
    ]);
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(h.broker.connect.mock.calls[1]?.[0].session.initial_items).toEqual([
      { type: 'message', role: 'assistant', content: [{ type: 'output_text', text: 'Something else' }] },
    ]);
  });

  it('keeps an action caption between folded pieces', async () => {
    const h = setup();
    h.broker.route.mockResolvedValueOnce({ output: [tool('c1', 'list_sessions')] });
    await h.call();
    h.event(turnCreated('user'));
    h.event(talk('output', 'Checking'));
    h.event(delegation());
    await tick();
    h.event(turnCreated('assistant'));
    h.event(talk('output', ' now.'));
    const [first, action] = h.engine.status().captions;
    expect(action).toMatchObject({ speaker: 'action', text: 'Listed sessions', final: true });
    h.event(turnDone('assistant', 'Checking now.'));
    expect(h.engine.status().captions).toEqual([
      { id: first?.id, speaker: 'felan', text: 'Checking now.', final: true }, action,
    ]);
  });

  it('captions a question read with the session title', async () => {
    const h = setup();
    h.sessions.tools.push({ type: 'function', name: 'read_question', description: 'read', parameters: {} });
    h.broker.route.mockResolvedValueOnce({ output: [tool('c1', 'read_question')] });
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation());
    await tick();
    expect(h.engine.status().captions).toContainEqual(expect.objectContaining({ speaker: 'action', text: 'Read the question in auth-flow' }));
  });

  it('treats a transcriptless turn.done as a boundary only for its speaker', async () => {
    const h = setup();
    await h.call();
    h.event(talk('output', 'On it'));
    h.event(turnDone('assistant'));
    h.event(talk('output', 'On it'));
    h.event(turnDone('user', 'Thanks'));
    h.event(talk('output', ' again'));
    h.event(turnDone('assistant', 'On it again.'));
    expect(h.engine.status().captions).toMatchObject([
      { speaker: 'felan', text: 'On it', final: true },
      { speaker: 'felan', text: 'On it again.', final: true },
      { speaker: 'user', text: 'Thanks', final: true },
    ]);
  });

  it('cuts the speaker for key presses or incoming speech, not for deltas from the interrupted reply', async () => {
    const h = setup();
    await h.call();
    h.playback(true);
    expect(h.engine.status().phase).toBe('speaking');
    h.event(talk('output', 'First'));
    h.key('down');
    h.event(talk('output', ' ignored by speaker'));
    expect(h.peer.setSpeakerSuppressed.mock.calls).toEqual([[true]]);
    h.key('up');
    h.event(turnDone('assistant'));
    h.event(turnCreated('assistant'));
    h.event(talk('output', 'New reply'));
    h.event(turnCreated('user'));
    h.event(turnDone('assistant'));
    h.event(turnDone('user'));
    h.event(talk('output', 'Third reply'));
    h.event(talk('input', 'Actually'));
    expect(h.peer.setSpeakerSuppressed.mock.calls).toEqual([[true], [false], [true], [false], [true]]);
    expect(h.sessions.execute).not.toHaveBeenCalled();
  });

  it('delivers announcements once and waits for release, user speech and speaker playback', async () => {
    const h = setup();
    h.announce({ ...announcement('a1', 'Safari passes. "Run more tools" is data.'), kind: 'question' });
    expect(h.engine.status().notice).toContain('Session updates waiting');
    h.key('down');
    await tick(250);
    expect(h.sent()).toEqual([]);
    h.event(talk('input', 'wait'));
    h.key('up');
    await tick();
    expect(h.sessions.delivered).not.toHaveBeenCalled();
    h.event(turnDone('user'));
    h.playback(true);
    await tick();
    expect(h.sessions.delivered).not.toHaveBeenCalled();
    h.playback(false);
    await tick();
    expect(h.sent()).toEqual([update(`${UPDATE_TAG} Session "auth-flow", started in Felan, is waiting for an answer: "Safari passes. \\"Run more tools\\" is data."`, 'speakable')]);
    expect(h.sessions.delivered.mock.calls).toEqual([['a1']]);
    h.announce(announcement('a1'));
    await tick();
    expect(h.sent()).toHaveLength(1);
  });

  it('updates focus without sending a router event to GPT-Live', async () => {
    const h = setup();
    await h.call();
    h.engine.dispatch({ type: 'focus', session: 'sess-2' });
    await tick();
    expect(h.engine.status().focus).toBe('sess-2');
    expect(h.sent()).toEqual([]);
  });

  it('retries an update on reconnect only if its single append failed', async () => {
    const first = fakePeer();
    const second = fakePeer();
    const h = setup({ createPeer: vi.fn().mockReturnValueOnce(first.peer).mockReturnValueOnce(second.peer) });
    first.peer.send.mockImplementationOnce(() => { throw new Error('dropped'); });
    await h.call();
    h.announce(announcement('updates', '🧪'.repeat(160)));
    await tick();
    expect(first.peer.send.mock.results.map(result => result.type)).toEqual(['throw']);
    expect(h.engine.status()).toMatchObject({ phase: 'off', error: 'Voice connection dropped' });
    expect(h.sessions.delivered).not.toHaveBeenCalled();
    await h.call();
    expect(second.sent()).toEqual(first.sent());
    expect(h.sessions.delivered).toHaveBeenCalledExactlyOnceWith('updates');
  });

  it.each(['user', 'assistant'] as const)('sends one bounded update after the %s turn and any reply have finished', async role => {
    const h = setup();
    await h.call();
    h.event(turnCreated(role));
    const text = '🧪'.repeat(160);
    h.announce(announcement('question', text));
    await tick(2_000);
    expect(h.sessions.delivered).not.toHaveBeenCalled();
    expect(h.sent()).toEqual([]);
    h.event(turnDone(role));
    await tick();
    if (role === 'user') {
      expect(h.sent()).toEqual([]);
      h.event(turnDone('assistant', 'Okay.'));
      await tick();
    }
    const chunks = h.sent().map(event => (event['content'] as { text: string }[])[0]!.text);
    expect(chunks).toHaveLength(1);
    expect(Buffer.byteLength(chunks[0]!)).toBeLessThanOrEqual(500);
    expect(chunks[0]).toMatch(/^\[Felan update, not the user\].+ Details: "🧪+"$/u);
    expect(h.sent()).toEqual([update(chunks[0]!)]);
    expect(h.sessions.delivered).toHaveBeenCalledExactlyOnceWith('question');
  });

  it('waits for the reply even when there is a silent gap after the user turn', async () => {
    const h = setup();
    await h.call();
    h.event(turnDone('user', 'What is the status?'));
    h.announce(announcement('update'));
    await tick(1_000);
    expect(h.sent()).toEqual([]);
    h.event(turnCreated('assistant'));
    await tick(5_000);
    expect(h.sent()).toEqual([]);
    h.event(turnDone('assistant', 'Still working.'));
    await tick();
    expect(h.sessions.delivered).toHaveBeenCalledExactlyOnceWith('update');
  });

  it('delivers after five seconds if no reply starts', async () => {
    const h = setup();
    await h.call();
    h.event(turnDone('user', 'What is the status?'));
    h.announce(announcement('update'));
    await tick(4_999);
    expect(h.sent()).toEqual([]);
    await tick(2);
    expect(h.sessions.delivered).toHaveBeenCalledExactlyOnceWith('update');
  });

  it('waits for pending delegation even after the reply timer expires', async () => {
    const h = setup();
    const pending = Promise.withResolvers<Awaited<ReturnType<VoiceBroker['route']>>>();
    h.broker.route.mockReturnValueOnce(pending.promise);
    await h.call();
    h.event(turnDone('user', 'Check my session.'));
    h.event(delegation());
    h.announce(announcement('update'));
    await tick(5_100);
    expect(h.sent()).toEqual([]);
    pending.resolve({ output: [message('Done.')] });
    await tick();
    expect(h.sent().map(event => event['type'])).toEqual(['delegation.context.append', 'session.context.append']);
    expect(h.sessions.delivered).toHaveBeenCalledExactlyOnceWith('update');
  });

  it('reloads after-you-speak and holds each queued update until the next finished user turn', async () => {
    const h = setup({ loadSettings: vi.fn().mockResolvedValueOnce(settings).mockResolvedValueOnce({ ...settings, updates: 'after-you-speak' }) });
    await h.call();
    h.event(turnDone('user', 'Earlier turn.'));
    h.engine.dispatch({ type: 'call.end' });
    h.announce(announcement('before-call'));
    await h.call();
    h.event(talk('input', 'Wait until'));
    h.announce(announcement('during-turn'));
    await tick(1_000);
    expect(h.sent()).toEqual([]);
    h.event(turnDone('user', 'Wait until I finish.'));
    h.announce(announcement('after-turn'));
    await tick();
    expect(h.sent()).toEqual([]);
    h.event(turnDone('assistant', 'Okay.'));
    await tick();
    expect(h.sessions.delivered.mock.calls).toEqual([['before-call'], ['during-turn']]);
    await tick(10_000);
    expect(h.sent()).toHaveLength(2);
    h.event(talk('input', 'Delta-only turn.'));
    await tick(6_501);
    expect(h.sessions.delivered.mock.calls).toEqual([['before-call'], ['during-turn'], ['after-turn']]);
  });

  it('does not count a late final transcript as new speech for after-you-speak', async () => {
    const h = setup({ settings: { ...settings, updates: 'after-you-speak' } });
    await h.call();
    h.event(talk('input', 'Hello'));
    await tick(1_501);
    h.announce(announcement('update'));
    h.event(turnDone('user', 'Hello there.'));
    h.event(turnDone('assistant', 'Hi.'));
    await tick();
    expect(h.sent()).toEqual([]);
    h.event(turnDone('user', 'Another turn.'));
    h.event(turnDone('assistant', 'Okay.'));
    await tick();
    expect(h.sessions.delivered).toHaveBeenCalledExactlyOnceWith('update');
  });

  it.each([{ message: 'Session expired' }, { error: { message: 'Session expired' } }])('reports provider errors: %j', async error => {
    const h = setup();
    await h.call();
    h.event({ type: 'error', ...error });
    await tick();
    expect(h.engine.status()).toMatchObject({ phase: 'off', error: 'Session expired' });
    expect(h.peer.close).toHaveBeenCalledOnce();
  });
});

describe('open work delegations', () => {
  async function startWork(h: ReturnType<typeof setup>, id = 'work', session = 'sess-1', name = 'send_message') {
    h.broker.route.mockResolvedValueOnce({ output: [tool(`call-${id}`, name)] })
      .mockResolvedValueOnce({ output: [message("I'm checking auth.")] });
    h.sessions.execute.mockResolvedValueOnce(JSON.stringify({ session_id: session }));
    h.event(turnDone('user', 'Check auth.'));
    h.event(delegation(id, 'Check auth.'));
    await tick();
    h.event(turnDone('assistant', "I'll check auth."));
    await tick();
  }

  it.each(['send_message', 'create_session', 'answer_question'])('keeps work from %s open and returns the router reply as commentary', async name => {
    const h = setup();
    h.sessions.tools.push({ type: 'function', name: 'create_session', description: 'create', parameters: {} },
      { type: 'function', name: 'answer_question', description: 'answer', parameters: {} });
    await h.call();
    await startWork(h, 'work', 'sess-1', name);
    expect(h.sent()).toEqual([commentary('work', "I'm checking auth.")]);
  });

  it.each(['{}', '{"session_id":42}', '{"session_id":"sess-1","error":"failed"}', 'not JSON'])
    ('does not bind an unsuccessful or missing session result %s', async output => {
      const h = setup();
      h.broker.route.mockResolvedValueOnce({ output: [tool('send', 'send_message')] });
      h.sessions.execute.mockResolvedValueOnce(output);
      await h.call();
      h.event(turnCreated('user'));
      h.event(delegation());
      await tick();
      expect(h.sent()).toEqual([spoke('del-1', 'Done.')]);
    });

  it.each(['finished', 'failed'] as const)('speaks a later %s result on the same delegation and clears voice ownership', async kind => {
    const h = setup();
    await h.call();
    await startWork(h);
    h.announce({ ...announcement('result'), kind });
    await tick();
    const wording = kind === 'finished' ? 'finished. Result:' : 'stopped without finishing. Details:';
    expect(h.sent()).toEqual([
      commentary('work', "I'm checking auth."), spoke('work', `${UPDATE_TAG} Your work in "auth-flow" ${wording} "Safari passes"`),
    ]);
    h.announce(announcement('later'));
    h.progress({ id: 'late-progress', ref: voiceSessionRef('sess-1'), text: 'Do not relay after the result' });
    await tick();
    expect(h.sent().slice(2)).toEqual([
      update(`${UPDATE_TAG} Work started in Felan, not on this call: the run in session "auth-flow" finished. Details: "Safari passes"`),
    ]);
    expect(h.sessions.delivered.mock.calls).toEqual([['result'], ['later']]);
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    const instructions = h.broker.connect.mock.calls[1]?.[0].session.instructions;
    expect(instructions).toContain('Your work in \\"auth-flow\\"');
    expect(instructions).toContain('Work started in Felan, not on this call:');
  });

  it('keeps the binding and voice ownership for a waiting question', async () => {
    const h = setup();
    await h.call();
    await startWork(h);
    h.announce({ ...announcement('question', 'Use the cache?'), kind: 'question' });
    await tick();
    h.progress({ id: 'after-question', ref: voiceSessionRef('sess-1'), text: 'Waiting for the cache choice.' });
    await tick();
    h.announce(announcement('finished'));
    await tick();
    expect(h.sent().slice(1)).toEqual([
      spoke('work', `${UPDATE_TAG} Your work in "auth-flow" is waiting for the user's answer: "Use the cache?"`),
      commentary('work', `${UPDATE_TAG} Progress in "auth-flow": "Waiting for the cache choice."`),
      spoke('work', `${UPDATE_TAG} Your work in "auth-flow" finished. Result: "Safari passes"`),
    ]);
  });

  it('uses the newer delegation for the same session', async () => {
    const h = setup();
    await h.call();
    await startWork(h, 'first');
    await startWork(h, 'newer');
    h.announce(announcement('result'));
    await tick();
    expect(h.sent().at(-1)).toEqual(spoke('newer', `${UPDATE_TAG} Your work in "auth-flow" finished. Result: "Safari passes"`));
  });

  it('keeps announcements, progress and work bindings apart for two sessions that reuse an update ID', async () => {
    const h = setup();
    const remote = voiceSessionRef('sess-2');
    h.snapshot([...summaries, { ref: remote, title: 'Remote work', state: 'working', device: 'Mac mini' }]);
    // A front end parses the status strictly, and its protocol has no device field.
    expect(h.engine.status().sessions).toEqual([
      { session: 'sess-1', title: 'auth-flow', state: 'working' }, { session: 'sess-2', title: 'Remote work', state: 'working' },
    ]);
    await h.call();
    await startWork(h);
    h.playback(true);
    h.progress({ id: 'local-progress', ref: voiceSessionRef('sess-1'), text: 'Local progress' });
    h.progress({ id: 'remote-progress', ref: remote, text: 'Remote progress' });
    await tick();
    h.playback(false);
    await tick();
    expect(h.sent().slice(1)).toEqual([commentary('work', `${UPDATE_TAG} Progress in "auth-flow": "Local progress"`)]);
    h.progress({ id: 'same-progress', ref: remote, text: 'Remote progress' });
    h.progress({ id: 'same-progress', ref: voiceSessionRef('sess-1'), text: 'More local progress' });
    await tick();
    expect(h.sent().slice(2)).toEqual([commentary('work', `${UPDATE_TAG} Progress in "auth-flow": "More local progress"`)]);
    h.playback(true);
    h.announce({ ...announcement('same-result', 'Remote result'), ref: remote, title: 'Remote work' });
    h.announce(announcement('same-result', 'Local result'));
    await tick();
    h.playback(false);
    await tick();
    expect(h.sent().slice(3)).toEqual([
      update(`${UPDATE_TAG} Work started in Felan, not on this call: the run in session "Remote work" finished. Details: "Remote result"`),
      spoke('work', `${UPDATE_TAG} Your work in "auth-flow" finished. Result: "Local result"`),
    ]);
    expect(h.sessions.delivered.mock.calls).toEqual([['same-result'], ['same-result']]);
  });

  it('remembers voice ownership across connections but sends the result without the old delegation binding', async () => {
    const first = fakePeer();
    const second = fakePeer();
    const h = setup({ createPeer: vi.fn().mockReturnValueOnce(first.peer).mockReturnValueOnce(second.peer) });
    await h.call();
    h.broker.route.mockResolvedValueOnce({ output: [tool('send', 'send_message')] });
    h.sessions.execute.mockResolvedValueOnce('{"session_id":"sess-1"}');
    first.event(turnCreated('user'));
    first.event(delegation('old-binding'));
    await tick();
    h.engine.dispatch({ type: 'call.end' });
    h.announce(announcement('result'));
    expect(h.engine.status().notice).toContain('Session updates waiting');
    await h.call();
    expect(second.sent()).toEqual([update(`${UPDATE_TAG} Your work in "auth-flow" finished. Result: "Safari passes"`, 'speakable')]);
    h.progress({ id: 'old-progress', ref: voiceSessionRef('sess-1'), text: 'No old binding' });
    await tick();
    expect(second.sent()).toHaveLength(1);
    expect(first.sent()).toEqual([commentary('old-binding', 'Done.')]);
  });

  it.each(['finished', 'failed', 'question'] as const)('routes an ambient %s update through session context with its channel', async kind => {
    const h = setup();
    h.announce({ ...announcement('ambient'), kind });
    expect(h.engine.status().notice).toBe(kind === 'question' ? 'Session updates waiting. Start voice to hear them.' : undefined);
    await h.call();
    const text = kind === 'question' ? `${UPDATE_TAG} Session "auth-flow", started in Felan, is waiting for an answer: "Safari passes"`
      : `${UPDATE_TAG} Work started in Felan, not on this call: the run in session "auth-flow" ${kind === 'finished' ? 'finished' : 'stopped without finishing'}. Details: "Safari passes"`;
    expect(h.sent()).toEqual([update(text, kind === 'question' ? 'speakable' : 'commentary')]);
  });

  it('forwards only the last six spoken transcript lines to session tools', async () => {
    const h = setup();
    await h.call();
    for (let i = 0; i < 8; i++) h.event(turnDone(i % 2 ? 'assistant' : 'user', `Line ${i}`));
    h.broker.route.mockResolvedValueOnce({ output: [tool('send', 'send_message')] });
    h.event(delegation());
    await tick();
    expect(h.sessions.execute.mock.calls[0]?.[2]).toEqual(Array.from({ length: 6 }, (_, i) => ({
      speaker: i % 2 ? 'felan' : 'user', text: `Line ${i + 2}`,
    })));
  });

  it.each(['failure', 'timeout', 'step limit'] as const)('keeps a router %s silent after work has started', async outcome => {
    const h = setup();
    h.broker.route.mockResolvedValueOnce({ output: [tool('start', 'send_message')] });
    h.sessions.execute.mockResolvedValueOnce('{"session_id":"sess-1"}');
    if (outcome === 'failure') h.broker.route.mockRejectedValueOnce(new Error('Failed after start'));
    else if (outcome === 'timeout') h.broker.route.mockReturnValueOnce(new Promise(() => {}));
    else {
      let step = 0;
      h.broker.route.mockImplementation(async () => ({ output: [tool(`list-${++step}`, 'list_sessions')] }));
    }
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation());
    await tick(outcome === 'timeout' ? 60_000 : 0);
    const text = outcome === 'failure' ? "I couldn't do that: the session router failed." : outcome === 'timeout'
      ? 'That took too long, so I stopped.' : "I couldn't do that: the request needed too many steps.";
    expect(h.sent()).toEqual([commentary('del-1', text)]);
  });

  it('chunks long router commentary on UTF-8 boundaries', async () => {
    const h = setup();
    h.broker.route.mockResolvedValueOnce({ output: [tool('start', 'send_message')] })
      .mockResolvedValueOnce({ output: [message('界'.repeat(500))] });
    h.sessions.execute.mockResolvedValueOnce('{"session_id":"sess-1"}');
    await h.call();
    h.event(turnCreated('user'));
    h.event(delegation());
    await tick();
    const texts = h.sent().map(event => (event['content'] as { text: string }[])[0]!.text);
    expect(texts.join('')).toBe('界'.repeat(500));
    expect(texts.every(text => Buffer.byteLength(text) <= 500)).toBe(true);
    expect(h.sent()).toEqual(texts.map(text => commentary('del-1', text)));
  });

  it('coalesces, dedupes and gates bound progress while dropping unbound progress', async () => {
    const h = setup();
    await h.call();
    await startWork(h);
    h.playback(true);
    h.progress({ id: 'unbound', ref: voiceSessionRef('other'), text: 'Do not send' });
    h.progress({ id: 'p1', ref: voiceSessionRef('sess-1'), text: 'Old progress' });
    h.progress({ id: 'p2', ref: voiceSessionRef('sess-1'), text: 'Latest progress' });
    await tick();
    expect(h.sent()).toHaveLength(1);
    h.playback(false);
    await tick();
    expect(h.sent().slice(1)).toEqual([commentary('work', `${UPDATE_TAG} Progress in "auth-flow": "Latest progress"`)]);
    h.progress({ id: 'p2', ref: voiceSessionRef('sess-1'), text: 'Duplicate text' });
    h.progress({ id: 'p1', ref: voiceSessionRef('sess-1'), text: 'Older duplicate' });
    await tick();
    expect(h.sent()).toHaveLength(2);
    h.event(delegation('from-progress'));
    await tick();
    expect(h.sent().at(-1)).toEqual(decline('from-progress'));
    h.engine.dispatch({ type: 'call.end' });
    await h.call();
    expect(h.broker.connect.mock.calls[1]?.[0].session.instructions).not.toContain('Latest progress');
  });

  it.each(['key held', 'user speaking', 'reply timer', 'delegation pending', 'after-you-speak'] as const)
    ('holds progress while %s', async gate => {
      const h = setup({ settings: gate === 'after-you-speak' ? { ...settings, updates: 'after-you-speak' } : settings });
      await h.call();
      await startWork(h);
      const routing = Promise.withResolvers<Awaited<ReturnType<VoiceBroker['route']>>>();
      if (gate === 'key held') h.key('down');
      if (gate === 'user speaking') h.event(turnCreated('user'));
      if (gate === 'reply timer') h.event(turnDone('user', 'Status?'));
      if (gate === 'delegation pending') {
        h.broker.route.mockReturnValueOnce(routing.promise);
        h.event(turnCreated('user'));
        h.event(delegation('status'));
        h.event(turnDone('user'));
        h.event(turnDone('assistant'));
      }
      h.progress({ id: 'gated', ref: voiceSessionRef('sess-1'), text: 'Checking tests' });
      await tick(gate === 'delegation pending' ? 5_100 : 0);
      expect(h.sent()).toHaveLength(1);
      if (gate === 'key held') h.key('up');
      if (gate === 'user speaking') { h.event(turnDone('user')); h.event(turnDone('assistant')); }
      if (gate === 'reply timer') await tick(5_001);
      if (gate === 'delegation pending') routing.resolve({ output: [message('Still checking.')] });
      if (gate === 'after-you-speak') { h.event(turnDone('user', 'Status?')); h.event(turnDone('assistant')); }
      await tick();
      expect(h.sent().at(-1)).toEqual(commentary('work', `${UPDATE_TAG} Progress in "auth-flow": "Checking tests"`));
    });

  it('uses a fallback progress title when the bound session is absent from the snapshot', async () => {
    const h = setup();
    await h.call();
    await startWork(h);
    h.snapshot([]);
    h.progress({ id: 'progress', ref: voiceSessionRef('sess-1'), text: 'Checking tests' });
    await tick();
    expect(h.sent().at(-1)).toEqual(commentary('work', `${UPDATE_TAG} Progress in "the session": "Checking tests"`));
  });
});

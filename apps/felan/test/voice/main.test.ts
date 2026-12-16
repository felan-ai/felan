import { EventEmitter } from 'node:events';
import { join, resolve } from 'node:path';
import type { VoiceConfig } from '@felan-ai/session-protocol';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDaemonClient } from '../../src/acp/daemon-session.js';
import { createAudioPeer } from '../../src/voice/audio.js';
import { defaultVoiceKey, type VoiceCommand, type VoiceStatus, voiceSettingsFromConfig } from '../../src/voice/contracts.js';
import { connectVoiceControl, serveVoiceControl, VoiceAlreadyRunningError, type RemoteVoiceEngine } from '../../src/voice/control/index.js';
import { createVoiceEngine } from '../../src/voice/engine/index.js';
import { createVoiceKeys } from '../../src/voice/keys.js';
import { runVoice } from '../../src/voice/main.js';
import { createVoiceSessions } from '../../src/voice/sessions/index.js';
import { runVoiceTerminal } from '../../src/voice/terminal/index.js';

vi.mock('../../src/acp/daemon-session.js', async importOriginal => ({
  ...await importOriginal<typeof import('../../src/acp/daemon-session.js')>(), createDaemonClient: vi.fn(),
}));
vi.mock('../../src/voice/control/index.js', async importOriginal => ({
  ...await importOriginal<typeof import('../../src/voice/control/index.js')>(), connectVoiceControl: vi.fn(), serveVoiceControl: vi.fn(),
}));
vi.mock('../../src/voice/engine/index.js', () => ({ createVoiceEngine: vi.fn() }));
vi.mock('../../src/voice/sessions/index.js', async importOriginal => ({
  ...await importOriginal<typeof import('../../src/voice/sessions/index.js')>(), createVoiceSessions: vi.fn(),
}));
vi.mock('../../src/voice/terminal/index.js', () => ({ runVoiceTerminal: vi.fn() }));

const createClient = vi.mocked(createDaemonClient);
const createEngine = vi.mocked(createVoiceEngine);
const connectControl = vi.mocked(connectVoiceControl);
const serveControl = vi.mocked(serveVoiceControl);
const terminal = vi.mocked(runVoiceTerminal);
const voiceConfig = (voice?: VoiceConfig) => ({ outcome: 'accepted', result: { values: { voice } } });
const signIn = 'Sign in to OpenAI Codex with /login to use GPT-Live.';
const voiceModels = (available: boolean) => ({ outcome: 'accepted', result: { models: [{ provider: 'openai-codex', id: 'gpt-live-1.1-codex',
  label: 'GPT-Live', login: 'Codex · ChatGPT login', billing: 'plan', available, ...available ? {} : { reason: signIn }, voices: ['cove'] }] } });
const idleMs = 5 * 60_000;
const agentDir = resolve('voice-agent-fixture');
const platform = process.platform;

function engineFixture() {
  let status: VoiceStatus = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [] };
  const listeners = new Set<(status: VoiceStatus) => void>();
  const lost = Promise.withResolvers<void>();
  const handle = {
    lost: lost.promise,
    build: 'test',
    status: () => status,
    dispatch: vi.fn<(command: VoiceCommand) => void>(),
    close: vi.fn(async () => {}),
    onStatus(listener: (current: VoiceStatus) => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  } satisfies RemoteVoiceEngine;
  return { handle, listeners, lose: () => lost.resolve(), update(change: Partial<VoiceStatus>) {
    status = { ...status, ...change };
    for (const listener of listeners) listener(status);
  } };
}

function fixture(operations = ['host.voice.connect']) {
  const signalSource = new EventEmitter();
  const writeError = vi.fn();
  const client = {
    connect: vi.fn(async () => {}), close: vi.fn(), capabilities: { operations },
    request: vi.fn(async () => voiceConfig({ model: 'openai-codex/gpt-live-1.1-codex' })),
  };
  const local = engineFixture();
  const loopback = engineFixture();
  let clients = 0;
  const listeners = new Set<(count: number) => void>();
  const control = {
    close: vi.fn(async () => {}), clients: () => clients,
    onClients: vi.fn((listener: (count: number) => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    }),
  };
  createClient.mockResolvedValue(client as unknown as Awaited<ReturnType<typeof createDaemonClient>>);
  createEngine.mockReturnValue(local.handle);
  serveControl.mockResolvedValue(control);
  connectControl.mockImplementation(async () => connectControl.mock.calls.length === 1 ? undefined : loopback.handle);
  terminal.mockImplementation(async (_engine, _signal, start) => start());
  return {
    client, local, loopback, control, listeners, signalSource, writeError,
    options: { agentDir, signalSource, writeError },
    setClients(count: number) {
      clients = count;
      for (const listener of listeners) listener(count);
    },
  };
}

beforeEach(() => vi.resetAllMocks());
afterEach(() => { vi.useRealTimers(); Object.defineProperty(process, 'platform', { value: platform }); });

it('requires the voice operation and closes the dedicated headless client', async () => {
  const f = fixture(['config.get']);
  expect(await runVoice(f.options)).toBe(1);
  expect(createClient).toHaveBeenCalledExactlyOnceWith({ agentDir }, 'headless', ['select', 'confirm', 'input', 'form']);
  expect(f.writeError).toHaveBeenCalledExactlyOnceWith('This Felan daemon has no voice support. Update Felan.');
  expect(f.client.request).not.toHaveBeenCalled();
  expect(connectControl).not.toHaveBeenCalled();
  expect(f.client.close).toHaveBeenCalledOnce();
});

it.each([false, true])('explains why voice cannot start without a usable model (background: %s)', async background => {
  const f = fixture();
  f.client.request.mockResolvedValueOnce(voiceConfig()).mockResolvedValueOnce(voiceModels(false) as never);
  expect(await runVoice({ ...f.options, background })).toBe(1);
  expect(f.writeError).toHaveBeenCalledExactlyOnceWith(signIn);
  expect(f.client.request.mock.calls).toEqual([['config.get', { scope: 'global' }], ['host.voice.models', {}]]);
  expect(connectControl).not.toHaveBeenCalled();
  expect(f.client.close).toHaveBeenCalledOnce();
});

it.each([['darwin', 'right-option'], ['linux', 'f8'], ['win32', 'f8']])('uses the first available model and platform default on %s', async (os, key) => {
  Object.defineProperty(process, 'platform', { value: os });
  const f = fixture();
  f.client.request.mockResolvedValueOnce(voiceConfig()).mockResolvedValueOnce(voiceModels(true) as never);
  expect(await runVoice(f.options)).toBe(0);
  expect(createEngine.mock.calls[0]![0].settings).toEqual({ provider: 'openai-codex', model: 'gpt-live-1.1-codex', key, updates: 'immediate' });
  expect(voiceSettingsFromConfig({ model: 'openai-codex/gpt-live' })).toMatchObject({ key, updates: 'immediate' });
  expect(voiceSettingsFromConfig({ model: 'openai-codex/gpt-live', key: 'right-option' })?.key).toBe(key);
});

it('keeps the saved update delivery when using the first available model', async () => {
  const f = fixture();
  f.client.request.mockResolvedValueOnce(voiceConfig({ updates: 'after-you-speak' })).mockResolvedValueOnce(voiceModels(true) as never);
  expect(await runVoice(f.options)).toBe(0);
  expect(createEngine.mock.calls[0]![0].settings).toMatchObject({ model: 'gpt-live-1.1-codex', updates: 'after-you-speak' });
});

it('saves a client settings change merged into the global voice config', async () => {
  const f = fixture();
  expect(await runVoice(f.options)).toBe(0);
  const options = createEngine.mock.calls[0]![0];
  f.client.request.mockClear();
  f.client.request.mockResolvedValueOnce(voiceConfig({ model: 'openai-codex/gpt-live-1.1-codex', voice: 'cove', key: 'f9' }))
    .mockResolvedValueOnce(voiceModels(true) as never).mockResolvedValueOnce({ outcome: 'accepted', result: {} } as never);
  await options.saveSettings!({ language: 'bg', updates: 'after-you-speak' });
  expect(f.client.request.mock.calls).toEqual([['config.get', { scope: 'global' }], ['host.voice.models', {}],
    ['config.set', { scope: 'global', values: { voice: { model: 'openai-codex/gpt-live-1.1-codex', voice: 'cove', key: 'f9', language: 'bg', updates: 'after-you-speak' } } }]]);
  f.client.request.mockResolvedValueOnce(voiceModels(true) as never);
  expect(await options.voiceModels!()).toMatchObject([{ id: 'gpt-live-1.1-codex', voices: ['cove'] }]);
});

describe('engine ownership', () => {
  it('keeps the control listener in the isolated client directory when testing an isolated daemon', async () => {
    const f = fixture();
    const daemonRuntime = resolve('voice-fixture');
    expect(await runVoice({ ...f.options, daemonRuntime })).toBe(0);
    expect(createClient).toHaveBeenCalledWith({ agentDir, daemonRuntime }, 'headless', ['select', 'confirm', 'input', 'form']);
    const controlTarget = { agentDir: join(daemonRuntime, 'client') };
    expect(connectControl.mock.calls).toEqual([[controlTarget], [controlTarget]]);
    expect(serveControl).toHaveBeenCalledExactlyOnceWith(expect.anything(), controlTarget);
    expect(terminal).toHaveBeenCalledExactlyOnceWith(f.loopback.handle, expect.any(AbortSignal), expect.any(Function), controlTarget);
  });

  it('starts focus before the call, supplies fresh settings and shuts down the owner on terminal quit', async () => {
    const f = fixture();
    f.client.request.mockResolvedValueOnce(voiceConfig({ model: 'openai-codex/gpt-live' }))
      .mockResolvedValueOnce(voiceConfig({ model: 'openai/new-model', key: 'f9', updates: 'after-you-speak' }));
    expect(await runVoice({ ...f.options, focus: 'work', call: true })).toBe(0);
    expect(createVoiceSessions).toHaveBeenCalledExactlyOnceWith({ client: f.client });
    expect(serveControl).toHaveBeenCalledWith(expect.anything(), { agentDir });
    expect(terminal).toHaveBeenCalledExactlyOnceWith(f.loopback.handle, expect.any(AbortSignal), expect.any(Function), { agentDir });
    expect(f.loopback.handle.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'work' }, { type: 'call.start' }]);
    const options = createEngine.mock.calls[0]![0];
    expect(options.settings).toEqual({ provider: 'openai-codex', model: 'gpt-live', key: defaultVoiceKey(), updates: 'immediate' });
    expect(await options.loadSettings!()).toEqual({ provider: 'openai', model: 'new-model', key: 'f9', updates: 'after-you-speak' });
    expect(f.client.request.mock.calls).toEqual([['config.get', { scope: 'global' }], ['config.get', { scope: 'global' }]]);
    expect(options.createPeer).toBe(createAudioPeer);
    expect(options.keys).toBe(createVoiceKeys);
    expect(f.loopback.handle.close).toHaveBeenCalledBefore(f.local.handle.close);
    expect(f.local.handle.close).toHaveBeenCalledBefore(f.control.close);
    expect(f.control.close).toHaveBeenCalledBefore(f.client.close);
  });

  it('attaches, focuses and starts the remote engine; quitting only detaches', async () => {
    const f = fixture();
    const remote = engineFixture().handle;
    connectControl.mockResolvedValueOnce(remote);
    expect(await runVoice({ ...f.options, focus: 'remote', call: true })).toBe(0);
    expect(terminal).toHaveBeenCalledExactlyOnceWith(remote, expect.any(AbortSignal), expect.any(Function), { agentDir });
    expect(remote.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'remote' }, { type: 'call.start' }]);
    expect(remote.close).toHaveBeenCalledOnce();
    expect(f.client.close).toHaveBeenCalledBefore(terminal);
    expect(createEngine).not.toHaveBeenCalled();
    expect(serveControl).not.toHaveBeenCalled();
  });

  it('leaves the attached terminal when the remote engine is lost', async () => {
    const f = fixture();
    const remote = engineFixture();
    connectControl.mockResolvedValueOnce(remote.handle);
    terminal.mockImplementationOnce(async (_engine, signal) => {
      remote.lose();
      await new Promise<void>(resolve => signal.addEventListener('abort', () => resolve(), { once: true }));
    });
    expect(await runVoice(f.options)).toBe(0);
    expect(f.writeError).toHaveBeenCalledExactlyOnceWith('The voice engine stopped.');
  });

  it('exits without rendering or changing a running engine in background mode', async () => {
    const f = fixture();
    const remote = engineFixture().handle;
    connectControl.mockResolvedValueOnce(remote);
    expect(await runVoice({ ...f.options, background: true, call: true, focus: 'remote' })).toBe(0);
    expect(remote.dispatch).not.toHaveBeenCalled();
    expect(createEngine).not.toHaveBeenCalled();
    expect(terminal).not.toHaveBeenCalled();
    expect(remote.close).toHaveBeenCalledOnce();
    expect(f.client.close).toHaveBeenCalledOnce();
  });

  it('closes the losing engine and attaches to the winner of a startup race', async () => {
    const f = fixture();
    const winner = engineFixture().handle;
    serveControl.mockRejectedValueOnce(new VoiceAlreadyRunningError());
    connectControl.mockResolvedValueOnce(undefined).mockResolvedValueOnce(winner);
    expect(await runVoice({ ...f.options, call: true })).toBe(0);
    expect(connectControl).toHaveBeenLastCalledWith({ agentDir, timeoutMs: expect.any(Number) });
    expect(f.local.handle.close).toHaveBeenCalledOnce();
    expect(f.local.handle.close).toHaveBeenCalledBefore(terminal);
    expect(f.local.handle.dispatch).not.toHaveBeenCalled();
    expect(winner.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'call.start' });
    expect(winner.close).toHaveBeenCalledOnce();
  });
});

describe('background lifecycle', () => {
  it('waits for five uninterrupted minutes off and without control clients', async () => {
    vi.useFakeTimers();
    const f = fixture();
    const running = runVoice({ ...f.options, background: true, focus: 'work', call: true });
    await vi.advanceTimersByTimeAsync(0);
    expect(f.control.onClients).toHaveBeenCalledOnce();
    expect(f.local.handle.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'work' }, { type: 'call.start' }]);
    expect(terminal).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(idleMs - 1);
    f.local.update({ phase: 'connecting', mode: 'call' });
    await vi.advanceTimersByTimeAsync(idleMs);
    expect(f.local.handle.close).not.toHaveBeenCalled();

    f.local.update({ phase: 'off', mode: 'idle', error: 'Call failed' });
    f.local.update({});
    await vi.advanceTimersByTimeAsync(idleMs - 1);
    f.setClients(1);
    await vi.advanceTimersByTimeAsync(idleMs);
    expect(f.local.handle.close).not.toHaveBeenCalled();
    f.setClients(0);
    await vi.advanceTimersByTimeAsync(idleMs - 1);
    expect(f.local.handle.close).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(await running).toBe(0);
    expect(f.writeError).toHaveBeenCalledExactlyOnceWith('Call failed');
    expect(f.local.handle.close).toHaveBeenCalledOnce();
    expect(f.control.close).toHaveBeenCalledOnce();
    expect(f.client.close).toHaveBeenCalledOnce();
    expect(f.listeners.size).toBe(0);
    expect(f.local.listeners.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each(['SIGINT', 'SIGTERM', 'shutdown'] as const)('closes everything on %s during a call', async event => {
    vi.useFakeTimers();
    const f = fixture();
    const running = runVoice({ ...f.options, background: true });
    await vi.advanceTimersByTimeAsync(0);
    f.local.update({ phase: 'listening', mode: 'call' });
    if (event === 'shutdown') serveControl.mock.calls[0]![0].dispatch({ type: 'shutdown' });
    else f.signalSource.emit(event);
    expect(await running).toBe(0);
    expect(f.local.handle.close).toHaveBeenCalledOnce();
    expect(f.control.close).toHaveBeenCalledOnce();
    expect(f.client.close).toHaveBeenCalledOnce();
    expect(f.signalSource.eventNames()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('stops cleanly when signalled before the daemon connects', async () => {
    const f = fixture();
    f.client.connect.mockImplementationOnce(async () => {
      f.signalSource.emit('SIGTERM');
      throw new Error('Client closed');
    });
    expect(await runVoice({ ...f.options, background: true })).toBe(0);
    expect(f.writeError).not.toHaveBeenCalled();
    expect(f.client.close).toHaveBeenCalledOnce();
    expect(createEngine).not.toHaveBeenCalled();
  });

  it('closes the control server and daemon even if engine cleanup fails', async () => {
    const f = fixture();
    f.local.handle.close.mockRejectedValueOnce(new Error('Closing failed'));
    expect(await runVoice(f.options)).toBe(1);
    expect(f.control.close).toHaveBeenCalledOnce();
    expect(f.client.close).toHaveBeenCalledOnce();
    expect(f.writeError).toHaveBeenCalledExactlyOnceWith('Closing failed');
  });
});

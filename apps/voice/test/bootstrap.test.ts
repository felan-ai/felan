import { mkdtemp, readFile, rm, stat } from 'node:fs/promises';
import { createConnection } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { ResponseFor } from '@felan-ai/session-protocol';
import { clientHello, encodeVoiceFrame } from '@felan-ai/voice-protocol';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AudioPeer } from '../src/contracts.js';
import { connectVoiceApp, ensureVoiceApp, type RemoteVoiceEngine } from '../src/client/index.js';
import { runVoiceApp, VoiceAlreadyRunningError, type VoiceAppHost, type VoiceDaemonClient } from '../src/runtime/bootstrap.js';
import type { VoiceRequest } from '../src/runtime/broker.js';
import { voiceEndpoint } from '../src/runtime/endpoint.js';
import { FakeSessionClient, reply } from './fixtures/sessions-client.js';
import * as engine from '../src/engine/index.js';
import * as control from '../src/runtime/server.js';
import { receiveVoiceFrames } from '../src/runtime/protocol.js';

const media = vi.hoisted(() => ({ peer: vi.fn(), keys: vi.fn() }));
vi.mock('../src/media/audio.js', () => ({ createAudioPeer: media.peer }));
vi.mock('../src/media/keys.js', () => ({ createVoiceKeys: media.keys }));

class Daemon implements VoiceDaemonClient {
  status: VoiceDaemonClient['status'] = 'disconnected';
  capabilities: VoiceDaemonClient['capabilities'] = undefined;
  reconnection: VoiceDaemonClient['reconnection'] = undefined;
  failures = 0;
  supported = true;
  noModel = false;
  modelsError: Error | undefined;
  readonly sessions = new FakeSessionClient();
  readonly listeners = new Set<() => void>();
  connect = vi.fn(async () => {
    this.transition('connecting');
    if (this.failures-- > 0) { this.transition('disconnected'); throw new Error('No daemon'); }
    this.capabilities = { operations: this.supported ? ['host.voice.connect'] : [] };
    this.sessions.offline = false;
    this.transition('ready');
  });
  close = vi.fn(() => { this.transition('closed'); });
  subscribe(listener: () => void) { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; }
  transition(status: VoiceDaemonClient['status']) { this.status = status; for (const listener of this.listeners) listener(); }
  request = vi.fn<VoiceRequest>((async (op, params, options) => {
    if (op === 'host.voice.models') {
      if (this.modelsError) throw this.modelsError;
      return reply({ models: this.noModel ? [] : [{ provider: 'fixture', id: 'voice', available: true, label: 'Voice', voices: [] }] });
    }
    if (op === 'host.voice.connect') return reply({ answer: 'answer' });
    return this.sessions.request(op as Parameters<FakeSessionClient['request']>[0], params as never, options) as Promise<ResponseFor<typeof op>>;
  }) as VoiceRequest);
  attach = this.sessions.attach.bind(this.sessions);
  detach = this.sessions.detach.bind(this.sessions);
  readAttachment = this.sessions.readAttachment.bind(this.sessions);
}

const cleanup: Array<() => Promise<unknown>> = [];
afterEach(async () => {
  vi.useRealTimers();
  while (cleanup.length) await cleanup.pop()!();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

async function start(client = new Daemon(), beforeReady?: (agentDir: string) => Promise<void>) {
  const agentDir = await mkdtemp(join(tmpdir(), 'vb-'));
  cleanup.push(() => rm(agentDir, { recursive: true, force: true }));
  const abort = new AbortController();
  const host: VoiceAppHost = { createSessionClient: vi.fn(() => client), newRequestId: () => '00000000-0000-7000-8000-000000000001' };
  let ready!: () => void;
  const listening = new Promise<void>(resolve => { ready = resolve; });
  const log = vi.fn();
  const running = runVoiceApp({ agentDir, host, log, signal: abort.signal, onReady: ready });
  cleanup.push(async () => { abort.abort(); await running; });
  await beforeReady?.(agentDir);
  await Promise.race([listening, running.then(() => { throw new Error('Voice app stopped before it was ready.'); })]);
  const remote = (await connectVoiceApp({ agentDir }))!;
  cleanup.push(() => remote.close());
  return { client, agentDir, host, abort, running, remote, log };
}

async function configured(remote: RemoteVoiceEngine) {
  await vi.waitFor(() => expect(remote.status().settings?.model).toBe('voice'), { timeout: 10_000 });
}

function peer(): AudioPeer {
  return { createOffer: vi.fn(async () => 'offer'), applyAnswer: vi.fn(async () => {}), setInputMuted: vi.fn(), setSpeakerSuppressed: vi.fn(),
    send: vi.fn(), onEvent: () => () => {}, onState: () => () => {}, onPlayback: () => () => {}, onLevel: () => () => {},
    close: vi.fn(async () => {}) };
}

describe('voice app bootstrap', () => {
  it('relays mute and sound levels between a call and its front end', async () => {
    const audio = peer();
    let emit!: Parameters<AudioPeer['onLevel']>[0];
    media.peer.mockResolvedValue({ ...audio, onLevel: listener => { emit = listener; return () => {}; } } satisfies AudioPeer);
    const { remote } = await start();
    await configured(remote);
    const levels = vi.fn();
    remote.onLevel(levels);
    remote.dispatch({ type: 'call.start' });
    await vi.waitFor(() => expect(remote.status()).toMatchObject({ mode: 'call', micMuted: false }), { timeout: 10_000 });
    remote.dispatch({ type: 'mute', muted: true });
    await vi.waitFor(() => expect(remote.status()).toMatchObject({ mode: 'call', micMuted: true }), { timeout: 10_000 });
    expect(audio.setInputMuted).toHaveBeenLastCalledWith(true);
    emit({ input: 0, output: 0.5 });
    remote.dispatch({ type: 'call.end' });
    await vi.waitFor(() => expect(levels.mock.calls).toEqual([[{ input: 0, output: 0.5 }], [{ input: 0, output: 0 }]]), { timeout: 10_000 });
  });

  it('holds concurrent control handshakes until settings initialize, then accepts an immediate call', async () => {
    const daemon = new Daemon();
    const settings = Promise.withResolvers<void>();
    const request = daemon.request.getMockImplementation()!;
    daemon.request.mockImplementation((async (op, params, options) => {
      if (op === 'host.voice.models') await settings.promise;
      return request(op, params, options);
    }) as VoiceRequest);
    const serve = vi.spyOn(control, 'serveVoiceControl');
    media.peer.mockResolvedValue(peer());
    const app = await start(daemon, async agentDir => {
      await vi.waitFor(() => expect(serve).toHaveBeenCalledOnce());
      await serve.mock.results[0]!.value;
      let ensured = false;
      const ensuring = ensureVoiceApp({ agentDir, entrypoint: 'must-not-spawn.js' }).then(remote => { ensured = true; return remote; });
      const socket = createConnection(voiceEndpoint(agentDir).path);
      socket.on('error', () => {});
      cleanup.push(async () => { socket.destroy(); });
      const frames: unknown[] = [];
      receiveVoiceFrames(socket, frame => frames.push(frame));
      socket.write(encodeVoiceFrame(clientHello([])));
      await vi.waitFor(() => expect(frames).toHaveLength(2));
      expect(ensured).toBe(false);
      settings.resolve();
      const remote = await ensuring;
      cleanup.push(() => remote.close());
      expect(remote.status().settings?.model).toBe('voice');
      remote.dispatch({ type: 'call.start' });
    });
    await vi.waitFor(() => expect(app.remote.status().phase).toBe('listening'), { timeout: 10_000 });
  });

  it('ends a running call before closing its control listener and releasing its lock', async () => {
    const audio = peer();
    media.peer.mockResolvedValue(audio);
    const app = await start();
    await configured(app.remote);
    app.remote.dispatch({ type: 'call.start' });
    await vi.waitFor(() => expect(app.remote.status().phase).toBe('listening'), { timeout: 10_000 });
    let closePeer!: () => void;
    vi.mocked(audio.close).mockImplementation(() => new Promise(resolve => { closePeer = resolve; }));
    let lost = false;
    void app.remote.lost.then(() => { lost = true; });
    app.remote.dispatch({ type: 'shutdown' });
    await vi.waitFor(() => expect(audio.close).toHaveBeenCalledOnce(), { timeout: 10_000 });
    expect(lost).toBe(false);
    closePeer();
    await app.running;
    await app.remote.lost;
    const endpoint = voiceEndpoint(app.agentDir);
    if (endpoint.directory) await expect(stat(join(endpoint.directory, 'control.lock'))).rejects.toMatchObject({ code: 'ENOENT' });
    expect(await connectVoiceApp({ agentDir: app.agentDir })).toBeUndefined();
  });

  it('stays alive after ten minutes with no call or front end', async () => {
    vi.useFakeTimers();
    const app = await start();
    await configured(app.remote);
    await app.remote.close();
    let stopped = false;
    void app.running.then(() => { stopped = true; });
    await vi.advanceTimersByTimeAsync(10 * 60_000 + 1);
    expect(stopped).toBe(false);
    vi.useRealTimers();
  });

  it('reports the waiting notice, rejects calls, retries failed initial connections and recovers', async () => {
    const daemon = new Daemon();
    daemon.failures = 2;
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const app = await start(daemon);
    expect(app.remote.status().notice).toBe('Waiting for the session daemon.');
    app.remote.dispatch({ type: 'call.start' });
    await vi.advanceTimersByTimeAsync(249);
    expect(daemon.connect).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(daemon.connect).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(500);
    expect(daemon.connect).toHaveBeenCalledTimes(3);
    vi.useRealTimers();
    await configured(app.remote);
    expect(app.remote.status().notice).toBeUndefined();
    expect(media.peer).not.toHaveBeenCalled();
    expect(app.host.createSessionClient).toHaveBeenCalledOnce();
  });

  it('leaves automatic reconnects to the client and resumes session polling after recovery', async () => {
    vi.useFakeTimers();
    const app = await start();
    await configured(app.remote);
    await vi.waitFor(() => expect(app.client.sessions.requests.some(request => request.op === 'sessions.list')).toBe(true));
    app.client.sessions.offline = true;
    app.client.reconnection = { attempt: 1, retryAt: Date.now() + 250 };
    app.client.transition('disconnected');
    await vi.waitFor(() => expect(app.remote.status().notice).toBe('Waiting for the session daemon.'));
    const before = app.client.sessions.requests.length;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(app.client.connect).toHaveBeenCalledOnce();
    app.client.reconnection = undefined;
    await app.client.connect();
    app.client.sessions.add('work', { title: 'Recovered work' });
    await vi.advanceTimersByTimeAsync(2_500);
    vi.useRealTimers();
    await vi.waitFor(() => expect(app.remote.status().sessions.some(session => session.title === 'Recovered work')).toBe(true));
    expect(app.client.sessions.requests.length).toBeGreaterThan(before);
    expect(app.remote.status().notice).toBeUndefined();
  });

  it('retries when an established client has no automatic reconnect left', async () => {
    const app = await start();
    await configured(app.remote);
    vi.useFakeTimers();
    app.client.transition('disconnected');
    await vi.advanceTimersByTimeAsync(250);
    expect(app.client.connect).toHaveBeenCalledTimes(2);
    vi.useRealTimers();
  });

  it('cancels a local retry when a failed automatic attempt schedules its next reconnect', async () => {
    vi.useFakeTimers();
    const app = await start();
    await configured(app.remote);
    app.client.transition('disconnected');
    app.client.reconnection = { attempt: 2, retryAt: Date.now() + 1_000 };
    app.client.transition('disconnected');
    await vi.advanceTimersByTimeAsync(500);
    expect(app.client.connect).toHaveBeenCalledOnce();
    app.client.reconnection = undefined;
    app.client.transition('connecting');
    app.client.transition('disconnected');
    app.client.reconnection = { attempt: 3, retryAt: Date.now() + 2_000 };
    app.client.transition('disconnected');
    await vi.advanceTimersByTimeAsync(1_000);
    expect(app.client.connect).toHaveBeenCalledOnce();
    vi.useRealTimers();
  });

  it('keeps listening without voice support or an available model', async () => {
    const daemon = new Daemon();
    daemon.supported = false;
    const app = await start(daemon);
    await vi.waitFor(() => expect(app.remote.status().notice).toBe('This Felan daemon has no voice support. Update Felan.'));
    app.remote.dispatch({ type: 'call.start' });
    expect(media.peer).not.toHaveBeenCalled();
    app.abort.abort();
    await app.running;

    const missing = new Daemon();
    missing.noModel = true;
    const second = await start(missing);
    await vi.waitFor(() => expect(second.remote.status().notice).toContain('No voice model is available.'));
    missing.noModel = false;
    media.peer.mockResolvedValue(peer());
    second.remote.dispatch({ type: 'call.start' });
    await vi.waitFor(() => expect(second.remote.status().phase).toBe('listening'), { timeout: 10_000 });
    expect(second.remote.status().notice).toBeUndefined();
  });

  it('only injects the native key monitor on macOS and sanitizes log lines', async () => {
    const platform = process.platform;
    // Windows and Linux are already non-macOS; faking Linux on Windows would pick the Unix socket endpoint.
    if (platform === 'darwin') Object.defineProperty(process, 'platform', { value: 'linux' });
    const daemon = new Daemon();
    daemon.modelsError = new Error('\u001b[31mNo voice\u001b[0m\n\u0000available');
    const create = vi.spyOn(engine, 'createVoiceEngine');
    try {
      const app = await start(daemon);
      await vi.waitFor(() => expect(app.log).toHaveBeenCalled());
      expect(create.mock.calls[0]?.[0].keys).toBeUndefined();
      expect(media.keys).not.toHaveBeenCalled();
      expect(app.log).toHaveBeenCalledWith('No voice available');
      expect(app.log.mock.calls.every(([line]) => !/[\p{Cc}]/u.test(line))).toBe(true);
    } finally { Object.defineProperty(process, 'platform', { value: platform }); }
  });

  it('refuses a second owner without connecting another session client', async () => {
    const app = await start();
    await expect(runVoiceApp({ agentDir: app.agentDir, host: app.host, log: app.log })).rejects.toBeInstanceOf(VoiceAlreadyRunningError);
    expect(app.host.createSessionClient).toHaveBeenCalledOnce();
  });

  it('saves a settings key in the voice file and publishes it without daemon config requests', async () => {
    const app = await start();
    await configured(app.remote);
    app.remote.dispatch({ type: 'settings', settings: { key: 'f9' } });
    await vi.waitFor(() => expect(app.remote.status().settings?.key).toBe('f9'), { timeout: 10_000 });
    expect(JSON.parse(await readFile(join(app.agentDir, 'voice', 'settings.json'), 'utf8'))).toEqual({ key: 'f9' });
    expect(app.remote.status().notice).toBe('Voice settings saved.');
    expect(app.client.request.mock.calls.some(([op]) => op === 'config.get' || op === 'config.set')).toBe(false);
  });
});

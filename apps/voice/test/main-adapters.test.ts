import { VoiceHelperUnavailableError, type VoiceHelper, type VoiceHelperState } from '@felan-ai/voice';
import { describe, expect, it, vi } from 'vitest';
import { createAudioPeer } from '../src/media/audio.js';
import { createVoiceBroker } from '../src/runtime/broker.js';
import type { VoiceBroker, VoiceLevel } from '../src/contracts.js';

let requestSequence = 0;
const newRequestId = () => `00000000-0000-7000-8000-${String(++requestSequence).padStart(12, '0')}`;

const offer: Parameters<VoiceBroker['connect']>[0] = {
  provider: 'openai-codex', model: 'gpt-live-1.1-codex', offer: 'test offer', session: { instructions: 'Speak plainly' },
};
const route: Parameters<VoiceBroker['route']>[0] = {
  provider: 'openai-codex', instructions: 'Route requests',
  tools: [{ type: 'function', name: 'list_sessions', description: 'List sessions', parameters: { type: 'object' } }],
  input: [{ type: 'message', role: 'user', text: 'What are my agents doing?' }],
};

describe('daemon voice broker', () => {
  it('sends validated offers with distinct injected request IDs', async () => {
    const request = vi.fn().mockResolvedValue({ outcome: 'accepted', result: { answer: 'test answer' } });
    const broker = createVoiceBroker(request, newRequestId);
    for (let attempt = 0; attempt < 2; attempt++) {
      expect(await broker.connect(offer, new AbortController().signal)).toEqual({ answer: 'test answer' });
    }
    const uuidv7 = /^[\da-f]{8}-[\da-f]{4}-7[\da-f]{3}-[89ab][\da-f]{3}-[\da-f]{12}$/u;
    expect(request).toHaveBeenNthCalledWith(1, 'host.voice.connect', offer, { id: expect.stringMatching(uuidv7) });
    expect(request).toHaveBeenNthCalledWith(2, 'host.voice.connect', offer, { id: expect.stringMatching(uuidv7) });
    expect(request.mock.calls[0]![2].id).not.toBe(request.mock.calls[1]![2].id);
  });

  it('routes one validated router step through the daemon and stops awaiting it when aborted', async () => {
    const output = [{ type: 'function_call', callId: 'call-1', name: 'list_sessions', arguments: '{}' }];
    const request = vi.fn().mockResolvedValueOnce({ outcome: 'accepted', result: { output } })
      .mockImplementationOnce(() => new Promise(() => {}));
    const broker = createVoiceBroker(request, newRequestId);
    expect(await broker.route(route, new AbortController().signal)).toEqual({ output });
    expect(request).toHaveBeenCalledExactlyOnceWith('host.voice.route', route);
    const controller = new AbortController();
    const pending = broker.route(route, controller.signal);
    controller.abort(new Error('Call ended'));
    await expect(pending).rejects.toThrow('Call ended');
    await expect(broker.route({ ...route, input: [] }, new AbortController().signal)).rejects.toThrow();
    expect(request).toHaveBeenCalledTimes(2);
  });

  it('rejects invalid offers before requesting a negotiation', async () => {
    const request = vi.fn();
    const broker = createVoiceBroker(request, newRequestId);
    await expect(broker.connect({ ...offer, offer: '' }, new AbortController().signal)).rejects.toThrow();
    await expect(broker.connect({ ...offer, session: { data: 'é'.repeat(32_768) } }, new AbortController().signal)).rejects.toThrow('Encoded field limit exceeded');
    expect(request).not.toHaveBeenCalled();
  });

  it.each(['rejected', 'indeterminate'])('uses the daemon error for %s outcomes', async outcome => {
    const request = vi.fn().mockResolvedValue({ outcome, error: { code: 'unavailable', message: 'Daemon message', retryable: false } });
    await expect(createVoiceBroker(request, newRequestId).connect(offer, new AbortController().signal)).rejects.toThrow('Daemon message');
  });

  it('does not send an aborted offer and stops awaiting an aborted negotiation', async () => {
    let reply!: (result: unknown) => void;
    const request = vi.fn().mockImplementation(() => new Promise(resolve => { reply = resolve; }));
    const broker = createVoiceBroker(request, newRequestId);
    const controller = new AbortController();
    const pending = broker.connect(offer, controller.signal);
    controller.abort(new Error('Call ended'));
    await expect(pending).rejects.toThrow('Call ended');
    await expect(broker.connect(offer, controller.signal)).rejects.toThrow('Call ended');
    expect(request).toHaveBeenCalledOnce();
    reply({ outcome: 'accepted', result: { answer: 'Late answer' } });
  });
});

describe('audio peer', () => {
  it('uses one helper per peer and forwards controls, subscriptions, and close', async () => {
    const unbind = vi.fn();
    const helper = {
      createOffer: vi.fn(async () => 'test offer'), applyAnswer: vi.fn(async () => {}), setInputMuted: vi.fn(),
      setSpeakerSuppressed: vi.fn(), send: vi.fn(), close: vi.fn(async () => {}), stop: vi.fn(async () => {}),
      listDevices: vi.fn(async () => ({ microphones: [], speakers: [] })),
      onEvent: vi.fn((listener: (event: unknown) => void) => { listener({ type: 'data' }); return unbind; }),
      onState: vi.fn((listener: (state: VoiceHelperState) => void) => {
        for (const state of ['connecting', 'connected', 'disconnected', 'failed', 'closed'] as const) listener(state);
        return unbind;
      }),
      onPlayback: vi.fn((listener: (active: boolean) => void) => { listener(true); listener(false); return unbind; }),
      onLevel: vi.fn((listener: (level: VoiceLevel) => void) => { listener({ input: 0.5, output: 0 }); return unbind; }),
    } satisfies VoiceHelper;
    const start = vi.fn(async () => helper);
    const audio = await createAudioPeer(start);
    expect(start).toHaveBeenCalledOnce();
    expect(helper.createOffer).not.toHaveBeenCalled();
    expect(await audio.createOffer({ inputMuted: true })).toBe('test offer');
    await audio.applyAnswer('test answer');
    audio.setInputMuted(false);
    audio.setSpeakerSuppressed(true);
    audio.send({ type: 'test' });
    const event = vi.fn(); const state = vi.fn(); const playback = vi.fn(); const level = vi.fn();
    audio.onEvent(event)(); audio.onState(state)(); audio.onPlayback(playback)(); audio.onLevel(level)();
    await audio.close();
    expect(helper.createOffer).toHaveBeenCalledExactlyOnceWith({ inputMuted: true });
    expect(helper.applyAnswer).toHaveBeenCalledExactlyOnceWith('test answer');
    expect(helper.setInputMuted).toHaveBeenCalledExactlyOnceWith(false);
    expect(helper.setSpeakerSuppressed).toHaveBeenCalledExactlyOnceWith(true);
    expect(helper.send).toHaveBeenCalledExactlyOnceWith({ type: 'test' });
    expect(event).toHaveBeenCalledExactlyOnceWith({ type: 'data' });
    expect(state.mock.calls.flat()).toEqual(['connecting', 'connected', 'disconnected', 'failed', 'closed']);
    expect(playback.mock.calls.flat()).toEqual([true, false]);
    expect(level).toHaveBeenCalledExactlyOnceWith({ input: 0.5, output: 0 });
    expect(unbind).toHaveBeenCalledTimes(4);
    expect(helper.close).toHaveBeenCalledOnce();
    expect(helper.stop).not.toHaveBeenCalled();
  });

  it('gives a platform-specific error only when the helper is unavailable', async () => {
    const unavailable = new VoiceHelperUnavailableError('Missing helper');
    await expect(createAudioPeer(async () => { throw unavailable; }))
      .rejects.toThrow(`The voice helper is not available for ${process.platform}-${process.arch}.`);
    const invalid = new Error('Invalid helper response');
    await expect(createAudioPeer(async () => { throw invalid; })).rejects.toBe(invalid);
  });
});

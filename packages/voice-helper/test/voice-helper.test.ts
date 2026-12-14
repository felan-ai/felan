import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { resolveVoiceHelperBinary, startVoiceHelper, VoiceHelperUnavailableError, type VoiceHelper } from '../src/index.js';

vi.mock('node:child_process', async () => {
  const original = await vi.importActual<typeof import('node:child_process')>('node:child_process');
  const fixture = fileURLToPath(new URL('./fixtures/helper.mjs', import.meta.url));
  return {
    ...original,
    spawn: (binary: string, args: readonly string[], options: Parameters<typeof original.spawn>[2]) =>
      original.spawn(binary, binary === process.execPath ? [fixture, ...args] : args, options),
  };
});

let helper: VoiceHelper | undefined;

function startFake(mode?: string, onLog?: (line: string) => void): Promise<VoiceHelper> {
  return startVoiceHelper({
    binaryPath: process.execPath,
    env: { FELAN_TEST_HELPER_MODE: mode },
    ...(onLog ? { onLog } : {}),
  });
}

afterEach(async () => {
  vi.useRealTimers();
  vi.unstubAllEnvs();
  await helper?.close();
  helper = undefined;
});

describe('Voice helper', () => {
  it('resolves an override and reports an unavailable executable', async () => {
    vi.stubEnv('FELAN_VOICE_HELPER', undefined);
    expect(resolveVoiceHelperBinary('unsupported', 'arch')).toBeUndefined();
    const missing = join(import.meta.dirname, 'fixtures', 'missing-helper');
    vi.stubEnv('FELAN_VOICE_HELPER', missing);
    expect(resolveVoiceHelperBinary()).toBe(missing);
    await expect(startVoiceHelper()).rejects.toBeInstanceOf(VoiceHelperUnavailableError);
  });

  it('rejects a helper with a different protocol version', async () => {
    await expect(startFake('version')).rejects.toThrow('Unsupported Felan voice helper protocol version 2; expected 1');
  });

  it('lists devices, starts muted, and forwards connection, playback and data events', async () => {
    const logs: string[] = [];
    helper = await startFake(undefined, (line) => logs.push(line));
    await expect(helper.listDevices()).resolves.toEqual({
      inputs: [{ id: 'm', name: 'Microphone 🎙', isDefault: true }],
      outputs: [{ id: 's', name: 'Speaker', isDefault: false }],
    });
    const state = vi.fn();
    const unsubscribe = helper.onState(state);
    await expect(helper.createOffer({ microphone: 'm', speaker: 's', inputMuted: true })).resolves.toBe('offer m s true');
    await expect(helper.applyAnswer('answer')).resolves.toBeUndefined();
    expect(state.mock.calls).toEqual([['connecting'], ['connected']]);

    const event = vi.fn();
    const playback = vi.fn();
    helper.onEvent(event);
    helper.onPlayback(playback);
    helper.setInputMuted(true);
    helper.setSpeakerSuppressed(false);
    helper.send({ type: 'response.create', text: 'привет' });
    helper.setSpeakerSuppressed(true);
    await helper.stop();
    expect(event.mock.calls).toEqual([
      [{ muted: true }], [{ replyTo: { type: 'response.create', text: 'привет' } }],
    ]);
    expect(playback.mock.calls).toEqual([[true], [false]]);
    expect(state.mock.calls).toEqual([['connecting'], ['connected'], ['closed']]);
    unsubscribe();
    await expect(helper.createOffer()).resolves.toBe('offer   false');
    expect(state).toHaveBeenCalledTimes(3);
    await helper.close();
    expect(logs).toEqual([expect.stringMatching(/^helper pid \d+$/u)]);
  });

  it('rejects a pending offer on a helper error without forwarding it as provider data', async () => {
    helper = await startFake('error');
    const event = vi.fn();
    helper.onEvent(event);
    await expect(helper.createOffer()).rejects.toThrow('Cannot open microphone');
    expect(event).not.toHaveBeenCalled();
    await expect(helper.listDevices()).resolves.toHaveProperty('inputs');
  });

  it.each(['failed', 'closed'])('rejects the pending answer when the call becomes %s', async (state) => {
    helper = await startFake();
    await helper.createOffer();
    await expect(helper.applyAnswer(state)).rejects.toThrow(`Felan voice helper call ${state}`);
  });

  it('waits for the connected state for up to 15 seconds', async () => {
    helper = await startFake();
    await helper.createOffer();
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const waiting = new Promise<void>((resolve) => helper!.onState((state) => {
      if (state === 'disconnected') resolve();
    }));
    const answer = helper.applyAnswer('wait');
    const settled = vi.fn();
    void answer.then(settled, settled);
    await waiting;
    await vi.advanceTimersByTimeAsync(14_999);
    expect(settled).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    await expect(answer).rejects.toThrow('did not report connected within 15000 ms');
  });

  it('settles an answer and emits failure on unexpected process exit', async () => {
    helper = await startFake();
    const states = vi.fn();
    helper.onState(states);
    await helper.createOffer();
    await expect(helper.applyAnswer('exit')).rejects.toThrow('Felan voice helper exited (3)');
    expect(states.mock.calls).toEqual([['connecting'], ['failed']]);
    await expect(helper.listDevices()).rejects.toThrow('Felan voice helper exited (3)');
  });

  it('enforces UTF-8 byte caps for device IDs, SDP and outgoing data', async () => {
    helper = await startFake();
    await expect(helper.createOffer({ microphone: '💡'.repeat(129) })).rejects.toThrow('at most 512 bytes');
    await expect(helper.applyAnswer('💡'.repeat(16_385))).rejects.toThrow('at most 64 KiB');
    expect(() => helper!.send({ text: '💡'.repeat(16_385) })).toThrow('at most 64 KiB');
  });

  it.each([
    ['oversized', 'emitted an oversized event'], ['unknown', 'Invalid Felan voice helper event'],
  ])('fails closed on %s helper output', async (mode, message) => {
    helper = await startFake(mode);
    await expect(helper.listDevices()).rejects.toThrow(message);
  });

  it('rejects outstanding work on close and kills a child ignoring shutdown', async () => {
    let childPid = 0;
    helper = await startFake('stuck', (line) => { childPid = Number(line.split(' ').at(-1)); });
    const result = expect(helper.listDevices()).rejects.toThrow('Felan voice helper closed');
    const close = helper.close();
    expect(helper.close()).toBe(close);
    await result;
    await close;
    expect(childPid).toBeGreaterThan(0);
    expect(() => process.kill(childPid, 0)).toThrow();
  });
});

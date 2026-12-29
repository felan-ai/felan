import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  resolveVoiceHelperBinary, startVoiceHelper, startVoiceKeyMonitor, VoiceHelperUnavailableError,
  type VoiceHelper, type VoiceKeyAction, type VoiceKeyMonitor, type VoiceKeyMonitorStatus,
} from '../src/index.js';
import { parseHelperEvent } from '../src/protocol.js';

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
let monitor: VoiceKeyMonitor | undefined;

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
  await monitor?.close();
  monitor = undefined;
});

function startFakeMonitor(mode?: string): Promise<VoiceKeyMonitor> {
  vi.stubEnv('FELAN_TEST_HELPER_MODE', mode);
  vi.stubEnv('FELAN_VOICE_HELPER', process.execPath);
  return startVoiceKeyMonitor();
}

function nextKey(monitor: VoiceKeyMonitor, action: VoiceKeyAction): Promise<void> {
  return new Promise((resolve) => {
    const unsubscribe = monitor.onKey((value) => {
      if (value !== action) return;
      unsubscribe();
      resolve();
    });
  });
}

function nextStatus(monitor: VoiceKeyMonitor): Promise<VoiceKeyMonitorStatus> {
  if (monitor.status) return Promise.resolve(monitor.status);
  return new Promise((resolve) => {
    const unsubscribe = monitor.onStatus((status) => {
      unsubscribe();
      resolve(status);
    });
  });
}

describe('Voice key monitor', () => {
  it('starts on ready, sends arm/disarm, and dispatches status and key events', async () => {
    monitor = await startFakeMonitor();
    expect(monitor.status).toBeUndefined();
    const key = vi.fn();
    const status = vi.fn();
    const unsubscribe = monitor.onKey(key);
    const unsubscribeStatus = monitor.onStatus(status);
    const cancel = nextKey(monitor, 'cancel');
    monitor.arm(true);
    await cancel;
    expect(monitor.status).toEqual({ available: true });
    expect(status.mock.calls).toEqual([
      [{ available: false, reason: 'permission', message: 'Allow Accessibility' }],
      [{ available: true }],
    ]);
    const up = nextKey(monitor, 'up');
    monitor.arm(false);
    await up;
    expect(key.mock.calls).toEqual([['down'], ['cancel'], ['up']]);

    unsubscribe();
    unsubscribeStatus();
    const nextCancel = nextKey(monitor, 'cancel');
    monitor.arm(true);
    await nextCancel;
    expect(key).toHaveBeenCalledTimes(3);
    expect(status).toHaveBeenCalledTimes(2);
  });

  it('honors an explicit binaryPath and reports an unavailable executable', async () => {
    vi.stubEnv('FELAN_VOICE_HELPER', process.execPath);
    const binaryPath = join(import.meta.dirname, 'fixtures', 'missing-helper');
    await expect(startVoiceKeyMonitor({ binaryPath })).rejects.toBeInstanceOf(VoiceHelperUnavailableError);
  });

  it.each([
    ['before-ready', 'did not send ready first'], ['version', 'Unsupported Felan voice helper protocol version 2'],
  ])('rejects startup for %s output', async (mode, message) => {
    await expect(startFakeMonitor(mode)).rejects.toThrow(message);
  });

  it('times out when the helper does not report ready', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const startup = startFakeMonitor('no-ready');
    const rejected = expect(startup).rejects.toThrow('did not report ready within 5000 ms');
    await vi.advanceTimersByTimeAsync(5_000);
    await rejected;
  });

  it.each([
    ['oversized', 'emitted an oversized event'], ['unknown', 'Invalid Felan voice helper event'],
    ['extra', 'Invalid Felan voice helper event'], ['bad-key', 'Invalid Felan voice helper event'],
    ['bad-message', 'Invalid Felan voice helper event'], ['bad-reason', 'Invalid Felan voice helper event'],
    ['utf8', 'Invalid Felan voice helper event'], ['duplicate-ready', 'sent ready twice'],
    ['exit', 'Felan voice helper exited (3)'],
  ])('reports failure and closes on %s', async (mode, message) => {
    monitor = await startFakeMonitor(mode);
    const updates = vi.fn();
    monitor.onStatus(updates);
    const status = nextStatus(monitor);
    monitor.arm(true);
    await expect(status).resolves.toEqual({ available: false, reason: 'failed', message: expect.stringContaining(message) });
    await monitor.close();
    expect(updates.mock.calls).toEqual([[monitor.status]]);
  });

  it('sends shutdown, closes idempotently and does not report failure', async () => {
    const directory = mkdtempSync(join(tmpdir(), 'felan-voice-keys-'));
    const shutdownPath = join(directory, 'shutdown.json');
    try {
      vi.stubEnv('FELAN_TEST_SHUTDOWN_PATH', shutdownPath);
      monitor = await startFakeMonitor();
      const status = vi.fn();
      monitor.onStatus(status);
      const close = monitor.close();
      expect(monitor.close()).toBe(close);
      await close;
      expect(JSON.parse(readFileSync(shutdownPath, 'utf8'))).toEqual({ type: 'shutdown' });
      expect(status).not.toHaveBeenCalled();
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });

  it('kills the key helper if it ignores shutdown', async () => {
    monitor = await startFakeMonitor('stuck');
    const status = await nextStatus(monitor);
    expect(status.available).toBe(false);
    const pid = Number(!status.available && status.message);
    expect(pid).toBeGreaterThan(0);
    await monitor.close();
    expect(() => process.kill(pid, 0)).toThrow();
  });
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

  it('lists devices, starts muted, and forwards connection, playback, level and data events', async () => {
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
    const level = vi.fn();
    const stopLevels = vi.fn();
    helper.onLevel(level);
    helper.onLevel(stopLevels)();
    helper.setInputMuted(true);
    helper.setSpeakerSuppressed(false);
    helper.send({ type: 'response.create', text: 'привет' });
    helper.setSpeakerSuppressed(true);
    await helper.stop();
    expect(event.mock.calls).toEqual([
      [{ muted: true }], [{ replyTo: { type: 'response.create', text: 'привет' } }],
    ]);
    expect(playback.mock.calls).toEqual([[true], [false]]);
    expect(level.mock.calls).toEqual([[{ input: 0.25, output: 1 }], [{ input: 0.25, output: 0 }]]);
    expect(stopLevels).not.toHaveBeenCalled();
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

  it('parses levels strictly', () => {
    expect(parseHelperEvent('{"type":"level","input":0,"output":1}')).toEqual({ type: 'level', input: 0, output: 1 });
    for (const fields of ['"input":0', '"input":0,"output":null', '"input":"0","output":0', '"input":-0.1,"output":0', '"input":0,"output":1.1',
      '"input":0,"output":0,"extra":0']) {
      expect(() => parseHelperEvent(`{"type":"level",${fields}}`)).toThrow('Invalid voice helper event');
    }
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

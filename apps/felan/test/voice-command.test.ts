import { mkdir, mkdtemp, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { connectVoiceApp, ensureVoiceApp, isVoiceAppListening, terminateVoiceApp, voiceLogPath, VOICE_BUILD,
  VoiceProtocolMismatchError, type RemoteVoiceEngine, type VoiceStatus } from '@felan-ai/voice-app/client';
import { VOICE_FEATURES } from '@felan-ai/voice-protocol';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDaemonClient } from '../src/acp/daemon-session.js';
import { runVoiceCommand } from '../src/voice-command.js';
import { runVoice } from '../src/voice/main.js';

vi.mock('@felan-ai/voice-app/client', async importOriginal => ({
  ...await importOriginal<typeof import('@felan-ai/voice-app/client')>(),
  connectVoiceApp: vi.fn(), ensureVoiceApp: vi.fn(), isVoiceAppListening: vi.fn(), terminateVoiceApp: vi.fn(),
}));
vi.mock('../src/voice/main.js', async importOriginal => ({
  ...await importOriginal<typeof import('../src/voice/main.js')>(), runVoice: vi.fn(),
}));
vi.mock('../src/acp/daemon-session.js', async importOriginal => ({
  ...await importOriginal<typeof import('../src/acp/daemon-session.js')>(), createDaemonClient: vi.fn(),
}));

const connect = vi.mocked(connectVoiceApp);
const ensure = vi.mocked(ensureVoiceApp);
const listening = vi.mocked(isVoiceAppListening);
const terminate = vi.mocked(terminateVoiceApp);
const daemon = vi.mocked(createDaemonClient);
let agentDir: string;
const io = { writeOutput: vi.fn(), writeError: vi.fn() };

async function onPosix<T>(run: () => Promise<T>): Promise<T> {
  const descriptor = Object.getOwnPropertyDescriptor(process, 'platform')!;
  if (process.platform === 'win32') Object.defineProperty(process, 'platform', { ...descriptor, value: 'linux' });
  try { return await run(); } finally { Object.defineProperty(process, 'platform', descriptor); }
}

function engine(initial: Partial<VoiceStatus> = {}, build = VOICE_BUILD) {
  let status: VoiceStatus = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [], ...initial };
  const listeners = new Set<(status: VoiceStatus) => void>();
  const lost = Promise.withResolvers<void>();
  const handle = {
    protocol: 2, version: '0.1.0', build, features: VOICE_FEATURES, lost: lost.promise,
    status: () => status, dispatch: vi.fn(), close: vi.fn(async () => {}),
    onStatus(listener: (status: VoiceStatus) => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    onLevel: () => () => {},
  } satisfies RemoteVoiceEngine;
  return { handle, listeners, lose: () => lost.resolve(), update(update: Partial<VoiceStatus>) {
    status = { ...status, ...update };
    for (const listener of listeners) listener(status);
  } };
}

beforeEach(async () => {
  vi.resetAllMocks();
  agentDir = await mkdtemp(join(tmpdir(), 'voice-command-'));
  vi.stubEnv('FELAN_AGENT_DIR', agentDir);
  connect.mockResolvedValue(undefined);
  listening.mockResolvedValue(false);
  daemon.mockResolvedValue({ connect: vi.fn(async () => {}), close: vi.fn(), capabilities: { operations: ['host.voice.connect'] } } as unknown as Awaited<ReturnType<typeof createDaemonClient>>);
  vi.mocked(runVoice).mockResolvedValue(0);
  ensure.mockResolvedValue(engine().handle);
});

afterEach(async () => {
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
  await rm(agentDir, { recursive: true, force: true });
});

describe('voice command arguments', () => {
  it.each([
    ['--focus'], ['--focus', '--call'], ['--focus', 'one', '--focus', 'two'], ['--call', '--call'],
    ['--background', '--background'], ['--daemon-runtime', 'relative'], ['--daemon-runtime', '\0'], ['--unknown'],
    ['start', '--json'], ['--json'], ['status', '--force'], ['start', '--force'], ['stop', '--call'],
    ['restart', '--focus', 'one'], ['start', '--background'], ['logs', 'extra'],
  ])('rejects invalid arguments %j without I/O to an app or daemon', async (...args) => {
    expect(await runVoiceCommand(args, io)).toBe(1);
    expect(io.writeError).toHaveBeenCalledOnce();
    expect(connect).not.toHaveBeenCalled();
    expect(ensure).not.toHaveBeenCalled();
    expect(daemon).not.toHaveBeenCalled();
    expect(runVoice).not.toHaveBeenCalled();
  });

  it('suggests a misspelled command, even when help is requested', async () => {
    expect(await runVoiceCommand(['strat', '--help'], io)).toBe(1);
    expect(io.writeError).toHaveBeenCalledExactlyOnceWith(expect.stringContaining('Did you mean: felan voice start?'));
    expect(daemon).not.toHaveBeenCalled();
  });

  it.each([[], ['start'], ['status'], ['foreground']])('prints help for %j without starting anything', async (...args) => {
    expect(await runVoiceCommand([...args, '--help'], io)).toBe(0);
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith(expect.stringContaining('felan voice status [--json]'));
    expect(daemon).not.toHaveBeenCalled();
    expect(connect).not.toHaveBeenCalled();
  });

  it('keeps the terminal default and forwards focus, call and the isolated target', async () => {
    const runtime = resolve('voice-command-runtime');
    expect(await runVoiceCommand(['--focus', 'one', '--call', '--daemon-runtime', runtime], io)).toBe(0);
    expect(runVoice).toHaveBeenCalledExactlyOnceWith({ background: false, call: true, focus: 'one', daemonRuntime: runtime, writeError: io.writeError });
    expect(connect).not.toHaveBeenCalled();
  });

  it('keeps --background a quiet background launch, with call and focus still supported', async () => {
    expect(await runVoiceCommand(['--background'], io)).toBe(0);
    expect(runVoice).toHaveBeenCalledExactlyOnceWith({ background: true, call: false, writeError: io.writeError });
    expect(io.writeOutput).not.toHaveBeenCalled();
    expect(io.writeError).not.toHaveBeenCalled();
  });
});

describe('voice status', () => {
  it('reports an absent app without starting anything', async () => {
    expect(await runVoiceCommand(['status'], io)).toBe(0);
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('Felan Voice is not running.');
    expect(connect).toHaveBeenCalledExactlyOnceWith({ agentDir, replaceStale: false });
    expect(ensure).not.toHaveBeenCalled();
    expect(daemon).not.toHaveBeenCalled();
  });

  it('prints the version, build, protocol, phase, mode, focus, notice and error', async () => {
    const active = engine({ phase: 'listening', mode: 'call', focus: 'one', notice: 'Ready', error: 'Test error' });
    connect.mockResolvedValueOnce(active.handle);
    expect(await runVoiceCommand(['status'], io)).toBe(0);
    const text = io.writeOutput.mock.calls.flat().join('\n');
    for (const value of ['0.1.0', VOICE_BUILD, 'protocol: 2', 'listening', 'call', 'focus: one', 'Ready', 'Test error']) expect(text).toContain(value);
    expect(text).toContain('The voice build matches this install.');
    expect(active.handle.dispatch).not.toHaveBeenCalled();
    expect(active.handle.close).toHaveBeenCalledOnce();
    expect(ensure).not.toHaveBeenCalled();
  });

  it('reports an idle build mismatch without replacing the app', async () => {
    const active = engine({}, 'old-build');
    connect.mockResolvedValueOnce(active.handle);
    expect(await runVoiceCommand(['status'], io)).toBe(0);
    expect(io.writeOutput).toHaveBeenCalledWith(expect.stringContaining('restart to apply the new build'));
    expect(active.handle.dispatch).not.toHaveBeenCalled();
    expect(ensure).not.toHaveBeenCalled();
  });

  it.each([false, true])('prints one JSON object with known fields when running is %s', async running => {
    const active = engine();
    if (running) connect.mockResolvedValueOnce(active.handle);
    expect(await runVoiceCommand(['status', '--json'], io)).toBe(0);
    expect(io.writeOutput).toHaveBeenCalledOnce();
    expect(JSON.parse(io.writeOutput.mock.calls[0]![0])).toEqual(running
      ? { running: true, version: '0.1.0', build: VOICE_BUILD, protocol: 2, compatible: true, phase: 'off', mode: 'idle', clientBuild: VOICE_BUILD }
      : { running: false, clientBuild: VOICE_BUILD });
    expect(io.writeError).not.toHaveBeenCalled();
  });

  it.each([false, true])('reports a protocol mismatch with exit zero, JSON is %s', async json => {
    connect.mockRejectedValueOnce(new VoiceProtocolMismatchError([3]));
    listening.mockResolvedValue(true);
    expect(await runVoiceCommand(['status', ...(json ? ['--json'] : [])], io)).toBe(0);
    if (json) expect(JSON.parse(io.writeOutput.mock.calls[0]![0])).toEqual({ running: true, compatible: false, protocol: 3, clientBuild: VOICE_BUILD });
    else expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith(expect.stringContaining('Run felan voice restart.'));
    expect(ensure).not.toHaveBeenCalled();
    expect(terminate).not.toHaveBeenCalled();
  });

  it('still prints one JSON record when endpoint ownership checks fail', async () => {
    connect.mockRejectedValueOnce(new Error('Unsafe voice endpoint.'));
    listening.mockRejectedValueOnce(new Error('Unsafe voice endpoint.'));
    expect(await runVoiceCommand(['status', '--json'], io)).toBe(0);
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith(JSON.stringify({ running: false, clientBuild: VOICE_BUILD }));
    expect(ensure).not.toHaveBeenCalled();
    expect(terminate).not.toHaveBeenCalled();
  });
});

describe('voice lifetime', () => {
  it('starts the daemon first and then the voice app in the isolated client directory', async () => {
    const runtime = resolve('voice-command-runtime');
    expect(await runVoiceCommand(['start', '--daemon-runtime', runtime], io)).toBe(0);
    expect(daemon).toHaveBeenCalledExactlyOnceWith({ agentDir, daemonRuntime: runtime }, 'headless', expect.any(Array));
    expect(daemon).toHaveBeenCalledBefore(connect);
    expect(ensure).toHaveBeenCalledWith({ agentDir: join(runtime, 'client'), entrypoint: expect.stringContaining('voice-host'), args: ['--daemon-runtime', runtime] });
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('Felan Voice started.');
  });

  it.each([
    { name: 'the same build', build: VOICE_BUILD, version: '0.1.0', status: {} },
    { name: 'an idle newer engine', build: '999.0.0+1', version: '999.0.0', status: {} },
    { name: 'an older engine in a call', build: '0.0.1+1', version: '0.0.1', status: { phase: 'listening', mode: 'call' } },
  ] as const)('reports $name as already running and reuses the connection', async ({ build, version, status }) => {
    const active = engine(status, build);
    connect.mockResolvedValueOnce({ ...active.handle, version });
    expect(await runVoiceCommand(['start'], io)).toBe(0);
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('Felan Voice is already running.');
    expect(connect).toHaveBeenCalledExactlyOnceWith({ agentDir });
    expect(ensure).not.toHaveBeenCalled();
    expect(active.handle.dispatch).not.toHaveBeenCalled();
    expect(active.handle.close).toHaveBeenCalledOnce();
  });

  it.each([false, true])('starts a new engine after the voice client replaces a stale one, background is %s', async background => {
    const stale = engine({}, '0.0.1+1');
    connect.mockImplementationOnce(async ({ replaceStale }) => replaceStale === false ? stale.handle : undefined);
    if (background) {
      const { runVoice: launchVoice } = await vi.importActual<typeof import('../src/voice/main.js')>('../src/voice/main.js');
      expect(await runVoiceCommand(['--background'], io, { launchVoice })).toBe(0);
    } else expect(await runVoiceCommand(['start'], io)).toBe(0);
    expect(connect).toHaveBeenCalledExactlyOnceWith({ agentDir });
    expect(connect).toHaveBeenCalledBefore(ensure);
    expect(ensure).toHaveBeenCalledExactlyOnceWith({ agentDir, entrypoint: expect.stringContaining('voice-host') });
    if (background) expect(io.writeOutput).not.toHaveBeenCalled();
    else expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('Felan Voice started.');
  });

  it('stops gracefully and waits until nothing listens', async () => {
    const active = engine({ phase: 'listening', mode: 'call' });
    connect.mockResolvedValueOnce(active.handle);
    listening.mockResolvedValueOnce(true).mockResolvedValue(false);
    expect(await runVoiceCommand(['stop'], io)).toBe(0);
    expect(active.handle.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'shutdown' });
    expect(active.handle.close).toHaveBeenCalledOnce();
    expect(listening).toHaveBeenCalledTimes(2);
    expect(terminate).not.toHaveBeenCalled();
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('Felan Voice stopped.');
    expect(daemon).not.toHaveBeenCalled();
  });

  it('treats an absent app as a successful stop', async () => {
    expect(await runVoiceCommand(['stop'], io)).toBe(0);
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('Felan Voice is not running.');
    expect(terminate).not.toHaveBeenCalled();
  });

  it('uses the checked lock PID fallback after a forced protocol mismatch', async () => {
    connect.mockRejectedValueOnce(new VoiceProtocolMismatchError([3]));
    terminate.mockReturnValueOnce(424242);
    expect(await onPosix(() => runVoiceCommand(['stop', '--force'], io))).toBe(0);
    expect(terminate).toHaveBeenCalledExactlyOnceWith(agentDir);
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('Felan Voice stopped.');
  });

  it('does not signal a mismatched app without --force', async () => {
    connect.mockRejectedValueOnce(new VoiceProtocolMismatchError([3]));
    expect(await runVoiceCommand(['stop'], io)).toBe(1);
    expect(terminate).not.toHaveBeenCalled();
    expect(io.writeError).toHaveBeenCalledExactlyOnceWith(expect.stringContaining('Run felan voice restart.'));
  });

  it('uses the checked lock PID after a failed handshake', async () => {
    connect.mockRejectedValueOnce(new Error('Invalid voice control frame.'));
    terminate.mockReturnValueOnce(424242);
    expect(await onPosix(() => runVoiceCommand(['stop'], io))).toBe(0);
    expect(terminate).toHaveBeenCalledExactlyOnceWith(agentDir);
  });

  it.each(['start', 'stop', 'restart'] as const)('does not mutate the app if interrupted during the %s handshake', async action => {
    const handshake = Promise.withResolvers<RemoteVoiceEngine | undefined>();
    connect.mockReturnValueOnce(handshake.promise);
    const active = engine();
    const result = runVoiceCommand([action, ...(action === 'start' ? [] : ['--force'])], io);
    await vi.waitFor(() => expect(connect).toHaveBeenCalledOnce());
    process.listeners('SIGINT').at(-1)!();
    handshake.resolve(active.handle);
    expect(await result).toBe(0);
    expect(active.handle.dispatch).not.toHaveBeenCalled();
    expect(terminate).not.toHaveBeenCalled();
    expect(ensure).not.toHaveBeenCalled();
    expect(active.handle.close).toHaveBeenCalledOnce();
  });

  it.each(['stop', 'restart'] as const)('does not signal if interrupted during a failed %s handshake', async action => {
    const handshake = Promise.withResolvers<RemoteVoiceEngine | undefined>();
    connect.mockReturnValueOnce(handshake.promise);
    const result = runVoiceCommand([action, '--force'], io);
    await vi.waitFor(() => expect(connect).toHaveBeenCalledOnce());
    process.listeners('SIGINT').at(-1)!();
    handshake.reject(new Error('Handshake failed'));
    expect(await result).toBe(0);
    expect(terminate).not.toHaveBeenCalled();
    expect(ensure).not.toHaveBeenCalled();
  });

  it.each(['stop', 'restart'] as const)('handles an absent app with forced %s on Windows without PID signalling', async action => {
    const descriptor = Object.getOwnPropertyDescriptor(process, 'platform')!;
    Object.defineProperty(process, 'platform', { ...descriptor, value: 'win32' });
    try {
      expect(await runVoiceCommand([action, '--force'], io)).toBe(0);
      expect(terminate).not.toHaveBeenCalled();
      expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith(action === 'stop' ? 'Felan Voice is not running.' : 'Felan Voice restarted.');
    } finally { Object.defineProperty(process, 'platform', descriptor); }
  });

  it('waits for a running call to end before restarting', async () => {
    const active = engine({ phase: 'listening', mode: 'call' });
    connect.mockResolvedValueOnce(active.handle);
    const result = runVoiceCommand(['restart'], io);
    await vi.waitFor(() => expect(active.listeners.size).toBe(1));
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('Waiting for the call to end…');
    expect(active.handle.dispatch).not.toHaveBeenCalled();
    expect(ensure).not.toHaveBeenCalled();
    active.update({ phase: 'off', mode: 'idle' });
    expect(await result).toBe(0);
    expect(active.handle.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'shutdown' });
    expect(ensure).toHaveBeenCalledOnce();
    expect(io.writeOutput).toHaveBeenLastCalledWith('Felan Voice restarted.');
    expect(active.listeners.size).toBe(0);
  });

  it('skips the call wait with --force', async () => {
    const active = engine({ phase: 'listening', mode: 'call' });
    connect.mockResolvedValueOnce(active.handle);
    expect(await runVoiceCommand(['restart', '--force'], io)).toBe(0);
    expect(active.handle.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'shutdown' });
    expect(active.listeners.size).toBe(0);
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('Felan Voice restarted.');
  });

  it('aborts a call wait on Ctrl-C without ending the call or leaving handlers', async () => {
    const active = engine({ phase: 'listening', mode: 'call' });
    connect.mockResolvedValueOnce(active.handle);
    const before = process.listenerCount('SIGINT');
    const result = runVoiceCommand(['restart'], io);
    await vi.waitFor(() => expect(active.listeners.size).toBe(1));
    process.listeners('SIGINT').at(-1)!();
    expect(await result).toBe(0);
    expect(active.handle.dispatch).not.toHaveBeenCalled();
    expect(ensure).not.toHaveBeenCalled();
    expect(active.handle.close).toHaveBeenCalledOnce();
    expect(active.listeners.size).toBe(0);
    expect(process.listenerCount('SIGINT')).toBe(before);
  });

  it('runs foreground in this process after the daemon handshake', async () => {
    const foreground = vi.fn(async () => 7);
    const runtime = resolve('voice-command-runtime');
    expect(await runVoiceCommand(['foreground', '--daemon-runtime', runtime], io, { foreground })).toBe(7);
    expect(foreground).toHaveBeenCalledExactlyOnceWith(['--agent-dir', agentDir, '--daemon-runtime', runtime]);
    expect(daemon).toHaveBeenCalledBefore(foreground);
    expect(ensure).not.toHaveBeenCalled();
  });
});

describe('voice logs', () => {
  it('reports a missing log without connecting or starting anything', async () => {
    expect(await runVoiceCommand(['logs'], io)).toBe(0);
    expect(io.writeOutput).toHaveBeenCalledExactlyOnceWith('No voice log yet.');
    expect(connect).not.toHaveBeenCalled();
    expect(daemon).not.toHaveBeenCalled();
  });

  it.each([true, false])('prints the last 200 lines, trailing newline is %s', async newline => {
    const path = voiceLogPath(agentDir);
    await mkdir(dirname(path), { mode: 0o700 });
    const lines = Array.from({ length: 350 }, (_, index) => `Line ${index} Здравей`);
    await writeFile(path, lines.join('\n') + (newline ? '\n' : ''), { mode: 0o600 });
    expect(await runVoiceCommand(['logs'], io)).toBe(0);
    expect(io.writeOutput.mock.calls.flat()).toEqual(lines.slice(-200));
  });

  it('refuses to follow a log symlink', async () => {
    const path = voiceLogPath(agentDir);
    await mkdir(dirname(path), { mode: 0o700 });
    const target = join(agentDir, 'other-log');
    await writeFile(target, 'private');
    await symlink(target, path);
    expect(await runVoiceCommand(['logs'], io)).toBe(1);
    expect(io.writeOutput).not.toHaveBeenCalled();
    expect(io.writeError).toHaveBeenCalledExactlyOnceWith('Voice log must be an owned regular file with one link.');
  });
});

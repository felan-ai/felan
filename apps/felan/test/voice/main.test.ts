import { EventEmitter } from 'node:events';
import { closeSync, writeSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { DAEMON_VERSION } from '@felan-ai/daemon/version';
import { runVoiceApp, VoiceAlreadyRunningError, VOICE_INTERACTION_KINDS } from '@felan-ai/voice-app/bootstrap';
import { connectVoiceApp, ensureVoiceApp, type RemoteVoiceEngine, type VoiceCommand, type VoiceStatus } from '@felan-ai/voice-app/client';
import { VOICE_FEATURES } from '@felan-ai/voice-protocol';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDaemonClient } from '../../src/acp/daemon-session.js';
import { newRequestId, SessionClient } from '../../src/client/client.js';
import { storedSource } from '../../src/client/stored-source.js';
import { resolveClientHostComposition } from '../../src/daemon-entrypoint.js';
import { FELAN_VERSION } from '../../src/version.js';
import { resolveInstalledVoiceHostEntrypoint } from '../../src/voice-entrypoint.js';
import { runVoiceHost } from '../../src/voice-host.js';
import { runVoice, startVoiceApp } from '../../src/voice/main.js';
import { runVoiceTerminal } from '../../src/voice/terminal/index.js';

vi.mock('node:fs', async importOriginal => ({
  ...await importOriginal<typeof import('node:fs')>(), closeSync: vi.fn(), writeSync: vi.fn(),
}));
vi.mock('@felan-ai/voice-app/bootstrap', () => ({
  VOICE_INTERACTION_KINDS: ['select', 'confirm', 'input', 'form'], runVoiceApp: vi.fn(),
  VoiceAlreadyRunningError: class extends Error {
    constructor() { super('A voice engine is already running for this agent directory.'); }
  },
}));
vi.mock('@felan-ai/voice-app/client', () => ({ ensureVoiceApp: vi.fn(), connectVoiceApp: vi.fn() }));
vi.mock('../../src/acp/daemon-session.js', async importOriginal => ({
  ...await importOriginal<typeof import('../../src/acp/daemon-session.js')>(), createDaemonClient: vi.fn(),
}));
vi.mock('../../src/client/client.js', async importOriginal => ({
  ...await importOriginal<typeof import('../../src/client/client.js')>(), SessionClient: vi.fn(),
}));
vi.mock('../../src/client/stored-source.js', () => ({
  storedSource: vi.fn(() => ({ sessions: {}, reset: async () => {}, close: async () => {} })),
}));
vi.mock('../../src/daemon-entrypoint.js', async importOriginal => ({
  ...await importOriginal<typeof import('../../src/daemon-entrypoint.js')>(), resolveClientHostComposition: vi.fn(),
}));
vi.mock('../../src/voice/terminal/index.js', () => ({ runVoiceTerminal: vi.fn() }));

const createClient = vi.mocked(createDaemonClient);
const ensureApp = vi.mocked(ensureVoiceApp);
const terminal = vi.mocked(runVoiceTerminal);
const runApp = vi.mocked(runVoiceApp);
const compose = vi.mocked(resolveClientHostComposition);
const agentDir = resolve('voice-agent-fixture');
const exitCode = process.exitCode;

function engineFixture() {
  const status: VoiceStatus = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [] };
  const lost = Promise.withResolvers<void>();
  const handle = {
    lost: lost.promise,
    protocol: 2,
    version: 'test',
    build: 'test',
    features: VOICE_FEATURES,
    status: () => status,
    dispatch: vi.fn<(command: VoiceCommand) => void>(),
    close: vi.fn(async () => {}),
    onStatus: () => () => {},
    onLevel: () => () => {},
  } satisfies RemoteVoiceEngine;
  return { handle, lose: () => lost.resolve() };
}

function fixture(operations = ['host.voice.connect']) {
  const signalSource = new EventEmitter();
  const writeError = vi.fn();
  const client = { connect: vi.fn(async () => {}), close: vi.fn(), capabilities: { operations }, request: vi.fn() };
  const remote = engineFixture();
  createClient.mockResolvedValue(client as unknown as Awaited<ReturnType<typeof createDaemonClient>>);
  ensureApp.mockResolvedValue(remote.handle);
  vi.mocked(connectVoiceApp).mockResolvedValue(undefined);
  terminal.mockImplementation(async (_engine, _signal, start) => start());
  return { client, remote, signalSource, writeError, options: { agentDir, signalSource, writeError } };
}

beforeEach(() => vi.resetAllMocks());
afterEach(() => {
  process.exitCode = exitCode;
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
});

it('requires voice support and closes the dedicated headless launcher client', async () => {
  const f = fixture(['config.get']);
  expect(await runVoice(f.options)).toBe(1);
  expect(createClient).toHaveBeenCalledExactlyOnceWith({ agentDir }, 'headless', ['select', 'confirm', 'input', 'form']);
  expect(f.writeError).toHaveBeenCalledExactlyOnceWith('This Felan daemon has no voice support. Update Felan.');
  expect(f.client.request).not.toHaveBeenCalled();
  expect(ensureApp).not.toHaveBeenCalled();
  expect(f.client.close).toHaveBeenCalledOnce();
  expect(f.signalSource.eventNames()).toEqual([]);
});

it('ensures the detached app after the daemon handshake and opens the terminal', async () => {
  const f = fixture();
  expect(await runVoice(f.options)).toBe(0);
  expect(f.client.connect).toHaveBeenCalledBefore(ensureApp);
  expect(f.client.close).toHaveBeenCalledBefore(ensureApp);
  expect(ensureApp).toHaveBeenCalledExactlyOnceWith({ agentDir, entrypoint: resolveInstalledVoiceHostEntrypoint() });
  expect(terminal).toHaveBeenCalledExactlyOnceWith(f.remote.handle, expect.any(AbortSignal), expect.any(Function), { agentDir });
  expect(f.client.request).not.toHaveBeenCalled();
  expect(f.remote.handle.close).toHaveBeenCalledOnce();
  expect(f.writeError).not.toHaveBeenCalled();
});

it('keeps the voice app in the isolated client directory and passes the daemon runtime', async () => {
  const f = fixture();
  const daemonRuntime = resolve('voice-fixture');
  expect(await runVoice({ ...f.options, daemonRuntime })).toBe(0);
  expect(createClient).toHaveBeenCalledExactlyOnceWith({ agentDir, daemonRuntime }, 'headless', [...VOICE_INTERACTION_KINDS]);
  const controlTarget = { agentDir: join(daemonRuntime, 'client') };
  expect(ensureApp).toHaveBeenCalledExactlyOnceWith({ ...controlTarget, entrypoint: resolveInstalledVoiceHostEntrypoint(),
    args: ['--daemon-runtime', daemonRuntime] });
  expect(terminal).toHaveBeenCalledExactlyOnceWith(f.remote.handle, expect.any(AbortSignal), expect.any(Function), controlTarget);
});

it('uses the inherited agent directory when none is supplied', async () => {
  const f = fixture();
  vi.stubEnv('FELAN_AGENT_DIR', agentDir);
  expect(await runVoice({ signalSource: f.signalSource, writeError: f.writeError })).toBe(0);
  expect(ensureApp).toHaveBeenCalledExactlyOnceWith({ agentDir, entrypoint: resolveInstalledVoiceHostEntrypoint() });
});

it('focuses before starting a call through the terminal connection', async () => {
  const f = fixture();
  expect(await runVoice({ ...f.options, focus: 'work', call: true })).toBe(0);
  expect(f.remote.handle.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'work' }, { type: 'call.start' }]);
  expect(f.remote.handle.close).toHaveBeenCalledOnce();
});

it('returns from background mode after ensure without waiting for app exit or rendering', async () => {
  const f = fixture();
  expect(await runVoice({ ...f.options, background: true })).toBe(0);
  expect(ensureApp).toHaveBeenCalledOnce();
  expect(f.remote.handle.dispatch).not.toHaveBeenCalled();
  expect(terminal).not.toHaveBeenCalled();
  expect(f.remote.handle.close).toHaveBeenCalledOnce();
  expect(f.client.close).toHaveBeenCalledOnce();
  expect(f.signalSource.eventNames()).toEqual([]);
});

it('waits for connection writes to finish before returning from background mode with focus and call', async () => {
  const f = fixture();
  const flushed = Promise.withResolvers<void>();
  f.remote.handle.close.mockReturnValueOnce(flushed.promise);
  let returned = false;
  const result = runVoice({ ...f.options, background: true, focus: 'work', call: true }).then(code => { returned = true; return code; });
  await vi.waitFor(() => expect(f.remote.handle.close).toHaveBeenCalledOnce());
  expect(returned).toBe(false);
  expect(f.remote.handle.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'work' }, { type: 'call.start' }]);
  expect(f.remote.handle.dispatch).toHaveBeenCalledBefore(f.remote.handle.close);
  flushed.resolve();
  expect(await result).toBe(0);
  expect(f.remote.handle.close).toHaveBeenCalledOnce();
  expect(terminal).not.toHaveBeenCalled();
});

it('leaves the terminal when the remote app connection is lost', async () => {
  const f = fixture();
  terminal.mockImplementationOnce(async (_engine, signal) => {
    f.remote.lose();
    await new Promise<void>(resolve => signal.addEventListener('abort', () => resolve(), { once: true }));
  });
  expect(await runVoice(f.options)).toBe(0);
  expect(f.writeError).toHaveBeenCalledExactlyOnceWith('The voice engine stopped.');
});

it('does not report a stopped app when normal terminal cleanup closes its connection', async () => {
  const f = fixture();
  f.remote.handle.close.mockImplementationOnce(async () => f.remote.lose());
  expect(await runVoice(f.options)).toBe(0);
  expect(f.writeError).not.toHaveBeenCalled();
});

it.each(['SIGINT', 'SIGTERM'] as const)('detaches without ending the call on %s', async event => {
  const f = fixture();
  terminal.mockImplementationOnce(async (_engine, signal) => {
    const finished = new Promise<void>(resolve => signal.addEventListener('abort', () => resolve(), { once: true }));
    f.signalSource.emit(event);
    await finished;
  });
  expect(await runVoice(f.options)).toBe(0);
  expect(f.remote.handle.dispatch).not.toHaveBeenCalled();
  expect(f.remote.handle.close).toHaveBeenCalledOnce();
  expect(f.signalSource.eventNames()).toEqual([]);
});

it('stops cleanly when signalled before the session daemon connects', async () => {
  const f = fixture();
  f.client.connect.mockImplementationOnce(async () => {
    f.signalSource.emit('SIGTERM');
    throw new Error('Client closed');
  });
  expect(await runVoice({ ...f.options, background: true })).toBe(0);
  expect(f.writeError).not.toHaveBeenCalled();
  expect(f.client.close).toHaveBeenCalledOnce();
  expect(ensureApp).not.toHaveBeenCalled();
});

it.each([true, false])('does not launch after an abort during the voice connection, kept engine is %s', async kept => {
  const { remote } = fixture();
  const abort = new AbortController();
  const reason = new Error('Voice startup cancelled');
  vi.mocked(connectVoiceApp).mockImplementationOnce(async () => {
    abort.abort(reason);
    return kept ? remote.handle : undefined;
  });
  await expect(startVoiceApp({ agentDir }, abort.signal)).rejects.toBe(reason);
  expect(ensureApp).not.toHaveBeenCalled();
  expect(remote.handle.close).toHaveBeenCalledTimes(kept ? 1 : 0);
});

it('closes a newly ensured connection without dispatch after a startup signal', async () => {
  const f = fixture();
  ensureApp.mockImplementationOnce(async () => {
    f.signalSource.emit('SIGTERM');
    return f.remote.handle;
  });
  expect(await runVoice({ ...f.options, background: true, call: true })).toBe(0);
  expect(f.remote.handle.dispatch).not.toHaveBeenCalled();
  expect(f.remote.handle.close).toHaveBeenCalledOnce();
  expect(terminal).not.toHaveBeenCalled();
  expect(f.writeError).not.toHaveBeenCalled();
});

it('reports a sanitized startup error and removes signal listeners', async () => {
  const f = fixture();
  ensureApp.mockRejectedValueOnce(new Error('\x1b[31mCould not start\nvoice.\x1b[0m'));
  expect(await runVoice(f.options)).toBe(1);
  expect(f.writeError).toHaveBeenCalledExactlyOnceWith('Could not start voice.');
  expect(f.client.close).toHaveBeenCalledOnce();
  expect(f.signalSource.eventNames()).toEqual([]);
});

it('removes signal listeners and keeps the launcher closed if connection cleanup fails', async () => {
  const f = fixture();
  f.remote.handle.close.mockRejectedValueOnce(new Error('Closing failed'));
  expect(await runVoice(f.options)).toBe(1);
  expect(f.writeError).toHaveBeenCalledExactlyOnceWith('Closing failed');
  expect(f.client.close).toHaveBeenCalledOnce();
  expect(f.signalSource.eventNames()).toEqual([]);
});

describe('voice host', () => {
  const composition = { managerPackage: '@felan-ai/felan', managerVersion: FELAN_VERSION, providerDigest: 'providers', configDigest: 'config' };

  function hostFixture() {
    const client = { status: 'ready', connect: vi.fn(async () => {}), close: vi.fn() } as unknown as SessionClient;
    vi.mocked(SessionClient).mockImplementation(function () { return client; });
    compose.mockResolvedValue(composition);
    runApp.mockImplementation(async options => {
      const created = await options.host.createSessionClient([...VOICE_INTERACTION_KINDS]);
      expect(created.status).toBe('ready');
      expect(created.otherDeviceSessions).toBeTypeOf('function');
      created.close();
      expect(client.close).toHaveBeenCalledOnce();
      options.onReady?.();
    });
    const write = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
    return { client, write };
  }

  it('creates an attach-only client for the inherited target with unlimited reconnects', async () => {
    const f = hostFixture();
    vi.stubEnv('FELAN_AGENT_DIR', agentDir);
    expect(await runVoiceHost([])).toBe(0);
    const target = { kind: 'production', agentDir, storeRoots: [] };
    expect(compose).toHaveBeenCalledExactlyOnceWith(target);
    expect(SessionClient).toHaveBeenCalledExactlyOnceWith({ target, clientVersion: FELAN_VERSION, expectedDaemonVersion: DAEMON_VERSION,
      expectedComposition: composition, kind: 'headless', interactionKinds: [...VOICE_INTERACTION_KINDS], reconnectDelayMs: 250, reconnectMaxDelayMs: 5_000 });
    const options = runApp.mock.calls[0]![0];
    expect(options.agentDir).toBe(agentDir);
    // Voice plays no live text. An open and one request to another device together stay below its 30-second limit for a tool call.
    const [, stored] = vi.mocked(storedSource).mock.lastCall!;
    expect(stored).toEqual({ presence: false, timeouts: { openMs: 10_000, requestMs: 15_000 } });
    expect(stored!.timeouts!.openMs + stored!.timeouts!.requestMs).toBeLessThan(30_000);
    expect(options.host.newRequestId).toBe(newRequestId);
    expect(options.signal).toBeInstanceOf(AbortSignal);
    expect(writeSync).toHaveBeenCalledExactlyOnceWith(3, new Uint8Array([1]));
    expect(closeSync).toHaveBeenCalledExactlyOnceWith(3);
    expect(writeSync).toHaveBeenCalledBefore(closeSync);
    expect(f.write).not.toHaveBeenCalled();
    expect(process.exitCode).toBe(exitCode);
  });

  it('uses an explicit agent directory rather than the inherited one', async () => {
    hostFixture();
    vi.stubEnv('FELAN_AGENT_DIR', resolve('inherited-agent'));
    expect(await runVoiceHost(['--agent-dir', agentDir])).toBe(0);
    expect(runApp.mock.calls[0]![0].agentDir).toBe(agentDir);
    expect(SessionClient).toHaveBeenCalledWith(expect.objectContaining({ target: { kind: 'production', agentDir, storeRoots: [] } }));
  });

  it('uses the isolated daemon target and its separate client configuration root', async () => {
    hostFixture();
    const runtime = resolve('voice-host-runtime');
    expect(await runVoiceHost(['--agent-dir', agentDir, '--daemon-runtime', runtime])).toBe(0);
    expect(runApp.mock.calls[0]![0].agentDir).toBe(join(runtime, 'client'));
    expect(compose).toHaveBeenCalledExactlyOnceWith({ kind: 'isolated', directory: runtime, namespaceId: expect.stringMatching(/^cli-/u), storeRoots: [runtime] });
    expect(SessionClient).toHaveBeenCalledWith(expect.objectContaining({ target: compose.mock.calls[0]![0] }));
  });

  it.each([false, true])('reads legacy voice settings from the global settings file, isolated target is %s', async isolated => {
    hostFixture();
    const directory = await mkdtemp(join(tmpdir(), 'voice-legacy-'));
    try {
      const root = isolated ? join(directory, 'agent') : directory;
      await mkdir(root, { recursive: true });
      const contents = JSON.stringify({ defaultProvider: 'fixture', compaction: { enabled: false }, voice: { model: 'fixture/voice', key: 'f9', language: 'bg' } });
      await writeFile(join(root, 'settings.json'), contents);
      expect(await runVoiceHost(isolated ? ['--daemon-runtime', directory] : ['--agent-dir', directory])).toBe(0);
      const host = runApp.mock.calls[0]![0].host;
      expect(await host.readLegacySettings?.()).toEqual({ model: 'fixture/voice', key: 'f9', language: 'bg' });
      expect(await readFile(join(root, 'settings.json'), 'utf8')).toBe(contents);
      await rm(join(root, 'settings.json'));
      expect(await host.readLegacySettings?.()).toBeUndefined();
    } finally { await rm(directory, { recursive: true, force: true }); }
  });

  it('rejects interaction kinds that the session protocol does not support', async () => {
    const f = hostFixture();
    runApp.mockImplementationOnce(async options => { await options.host.createSessionClient(['unknown']); });
    expect(await runVoiceHost([])).toBe(1);
    expect(SessionClient).not.toHaveBeenCalled();
    expect(f.write).toHaveBeenCalledExactlyOnceWith('Unsupported voice interaction kind: unknown.\n');
  });

  it('allows foreground startup without a readiness descriptor', async () => {
    const f = hostFixture();
    vi.mocked(writeSync).mockImplementationOnce(() => { throw Object.assign(new Error('No descriptor'), { code: 'EBADF' }); });
    expect(await runVoiceHost([])).toBe(0);
    expect(runApp).toHaveBeenCalledOnce();
    expect(closeSync).not.toHaveBeenCalled();
    expect(f.write).not.toHaveBeenCalled();
    expect(process.exitCode).toBe(exitCode);
  });

  it.each(['SIGINT', 'SIGTERM'] as const)('aborts the app and removes signal handlers on %s', async signal => {
    hostFixture();
    const before = process.listenerCount(signal);
    runApp.mockImplementationOnce(async options => {
      expect(options.signal?.aborted).toBe(false);
      const stop = process.listeners(signal).at(-1)!;
      stop();
      expect(options.signal?.aborted).toBe(true);
    });
    expect(await runVoiceHost([])).toBe(0);
    expect(process.listenerCount(signal)).toBe(before);
  });

  it.each([['--agent-dir'], ['--daemon-runtime'], ['--unknown'], ['unexpected'], ['--agent-dir='], ['--agent-dir', '\0']].map(args => ({ args })))(
    'rejects invalid arguments $args without running the app', async ({ args }) => {
      const f = hostFixture();
      expect(await runVoiceHost(args)).toBe(1);
      expect(runApp).not.toHaveBeenCalled();
      expect(SessionClient).not.toHaveBeenCalled();
      expect(process.exitCode).toBe(exitCode);
      expect(f.write).toHaveBeenCalledOnce();
    },
  );

  it('logs app failures as one sanitized line without a stack trace', async () => {
    const f = hostFixture();
    const before = process.listenerCount('SIGTERM');
    runApp.mockRejectedValueOnce(new Error('\x1b[31mVoice failed.\nInspect the log.\x1b[0m'));
    expect(await runVoiceHost([])).toBe(1);
    expect(f.write).toHaveBeenCalledExactlyOnceWith('Voice failed. Inspect the log.\n');
    expect(process.exitCode).toBe(exitCode);
    expect(process.listenerCount('SIGTERM')).toBe(before);
  });

  it('returns the concurrent-start exit code for an ownership conflict', async () => {
    const f = hostFixture();
    runApp.mockRejectedValueOnce(new VoiceAlreadyRunningError());
    expect(await runVoiceHost([])).toBe(2);
    expect(f.write).toHaveBeenCalledExactlyOnceWith('A voice engine is already running for this agent directory.\n');
  });

  it('does not start the app when imported as a module', async () => {
    vi.resetModules();
    await import('../../src/voice-host.js');
    expect(runApp).not.toHaveBeenCalled();
    expect(process.exitCode).toBe(exitCode);
  });
});

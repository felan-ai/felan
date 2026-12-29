import { spawn } from 'node:child_process';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { chmod, lstat, mkdir, mkdtemp, readFile, readdir, rename, rm, writeFile } from 'node:fs/promises';
import { createConnection, createServer, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { clientHello, commandFrame, encodeVoiceFrame, engineGreeting, engineHello, parseClientHello, parseCommandFrame, parseEngineGreeting,
  parseEngineHello, parseStatusFrame, statusFrame, VOICE_FEATURES, VOICE_PROTOCOLS, type VoiceFeature } from '@felan-ai/voice-protocol';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { VoiceCommand, VoiceEngineHandle, VoiceLevel, VoiceStatus } from '../src/contracts.js';
import { voiceEndpoint } from '../src/runtime/endpoint.js';
import { connectVoiceApp, ensureVoiceApp, isVoiceAppListening, terminateVoiceApp, VoiceProtocolMismatchError } from '../src/client/index.js';
import { serveVoiceControl } from '../src/runtime/server.js';
import { VoiceAlreadyRunningError } from '../src/runtime/ownership.js';
import { receiveVoiceFrames, VOICE_BUILD } from '../src/runtime/protocol.js';
import { VOICE_APP_VERSION } from '../src/version.js';

vi.mock('node:child_process', { spy: true });

const HELLO = '{"type":"hello","protocol":1}\n';
const NEXT_VOICE_MAJOR = BigInt(VOICE_APP_VERSION.split('.')[0]!) + 1n;
const INITIAL: VoiceStatus = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [] };
const UPDATE: VoiceStatus = {
  phase: 'speaking', mode: 'call', micMuted: false, focus: 'one', notice: 'ready',
  settings: { provider: 'openai-codex', model: 'gpt-live', key: 'f8', voice: 'alloy', updates: 'after-you-speak' },
  sessions: [{ session: 'one', title: 'Session', state: 'working', detail: 'Details' }],
  captions: [{ id: 'one', text: 'Hi 👋\nHello', speaker: 'felan', final: true }],
};
const CONFIGURED: VoiceStatus = { ...UPDATE, settings: { ...UPDATE.settings!, language: 'bg' }, choices: {
  models: [{ model: 'openai-codex/gpt-live', label: 'GPT-Live', available: true, voices: ['alloy'] }],
  languages: [{ id: 'bg', label: 'Bulgarian' }],
} };

const cleanup: Array<() => Promise<unknown>> = [];
afterEach(async () => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.mocked(spawn).mockReset();
  vi.unstubAllEnvs();
  while (cleanup.length) await cleanup.pop()!();
});

function engineFixture() {
  let current = INITIAL;
  const listeners = new Set<(status: VoiceStatus) => void>();
  const levels = new Set<(level: VoiceLevel) => void>();
  const engine: VoiceEngineHandle = {
    status: () => current,
    onStatus(listener) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    onLevel(listener) { levels.add(listener); return () => { levels.delete(listener); }; },
    dispatch: vi.fn(),
    close: vi.fn(async () => {}),
  };
  return {
    engine,
    update(status: VoiceStatus) { current = status; for (const listener of listeners) listener(status); },
    level(level: VoiceLevel) { for (const listener of levels) listener(level); },
    listeners: () => listeners.size + levels.size,
  };
}

async function fixture(long = false) {
  const root = await mkdtemp(join(tmpdir(), 'vc-'));
  cleanup.push(() => rm(root, { force: true, recursive: true }));
  const agentDir = long ? join(root, 'long-'.repeat(30)) : root;
  const endpoint = voiceEndpoint(agentDir);
  if (long && endpoint.directory) cleanup.push(() => rm(endpoint.directory!, { force: true, recursive: true }));
  const mock = engineFixture();
  return {
    ...mock, agentDir, endpoint,
    async serve(ready?: Promise<void>) {
      const server = await serveVoiceControl(mock.engine, { agentDir, ...(ready ? { ready } : {}) });
      cleanup.push(server.close);
      return server;
    },
    async connect() {
      const client = await connectVoiceApp({ agentDir });
      if (!client) throw new Error('Expected voice engine to be listening.');
      cleanup.push(() => client.close());
      return client;
    },
  };
}

function waitFor(assertion: () => void) {
  return vi.waitFor(assertion, { timeout: 5_000 });
}

async function openRawClient(path: string, allowHalfOpen = false) {
  const socket = createConnection({ path, allowHalfOpen });
  const frames: unknown[] = [];
  receiveVoiceFrames(socket, frame => frames.push(frame));
  socket.on('error', () => {});
  socket.resume();
  const closed = new Promise<void>(resolve => socket.once('close', () => resolve()));
  cleanup.push(async () => { socket.destroy(); await closed; });
  await once(socket, 'connect');
  return Object.assign(socket, { frames });
}

async function serveRawEngine(f: Awaited<ReturnType<typeof fixture>>, accept: (socket: Socket) => void) {
  if (f.endpoint.directory) await mkdir(f.endpoint.directory, { mode: 0o700 });
  const sockets = new Set<Socket>();
  const server = createServer(socket => {
    sockets.add(socket);
    socket.on('error', () => {});
    socket.once('close', () => sockets.delete(socket));
    accept(socket);
  });
  server.listen(f.endpoint.path);
  await once(server, 'listening');
  const close = async () => {
    for (const socket of sockets) socket.destroy();
    if (server.listening) await new Promise<void>(resolve => server.close(() => resolve()));
  };
  cleanup.push(close);
  return { close };
}

async function serveIdleEngine(f: Awaited<ReturnType<typeof fixture>>, version: string) {
  const build = `${version}+1`;
  const handshake = vi.fn(), dispatch = vi.fn();
  const server = await serveRawEngine(f, socket => {
    socket.write(encodeVoiceFrame(engineGreeting(build)));
    receiveVoiceFrames(socket, frame => {
      if (parseClientHello(frame)?.protocol === 2) {
        handshake();
        socket.write(encodeVoiceFrame(engineHello({ version, build, features: VOICE_FEATURES })));
        socket.write(encodeVoiceFrame(statusFrame(INITIAL, VOICE_FEATURES)));
      } else {
        const command = parseCommandFrame(frame, VOICE_FEATURES);
        dispatch(command);
        if (command?.type === 'shutdown') void server.close();
      }
    });
  });
  return { build, handshake, dispatch };
}

async function serveLegacyEngine(f: Awaited<ReturnType<typeof fixture>>, status: VoiceStatus, build?: string) {
  const hellos: number[] = [];
  const commands: VoiceCommand[] = [];
  let stopping: ReturnType<typeof setTimeout> | undefined;
  const server = await serveRawEngine(f, socket => {
    socket.write(encodeVoiceFrame({ type: 'hello', protocol: 1, ...(build === undefined ? {} : { build }) }));
    let ready = false;
    receiveVoiceFrames(socket, frame => {
      if (!ready) {
        const hello = parseClientHello(frame);
        if (!hello) throw new Error('Invalid client hello.');
        hellos.push(hello.protocol);
        if (hello.protocol !== 1) { socket.destroy(); return; }
        ready = true;
        socket.write(encodeVoiceFrame(statusFrame(status, VOICE_FEATURES)));
        return;
      }
      const command = parseCommandFrame(frame, VOICE_FEATURES);
      if (!command) throw new Error('Invalid client command.');
      commands.push(command);
      if (command.type === 'shutdown') {
        socket.end();
        stopping = setTimeout(() => { void server.close(); }, 100);
      }
    });
  });
  cleanup.push(async () => { clearTimeout(stopping); });
  return { hellos, commands };
}

describe('voice control channel', () => {
  it('defaults the delivery setting in older status frames and rejects invalid values', () => {
    const { updates: _, ...settings } = UPDATE.settings!;
    const read = (wireSettings: object) => parseStatusFrame({ type: 'status', status: { ...UPDATE, settings: wireSettings } }, VOICE_FEATURES);
    const immediate = { ...UPDATE, settings: { ...settings, updates: 'immediate' } };
    expect(read(settings)).toEqual(immediate);
    expect(read(immediate.settings)).toEqual(immediate);
    for (const updates of ['later', false, null]) expect(read({ ...settings, updates })).toBeUndefined();
  });

  it('reads settings choices and a pinned language, and rejects invalid settings commands', () => {
    const choices = { models: [{ model: 'openai-codex/gpt-live', label: 'GPT-Live', available: true, voices: ['alloy'], defaultVoice: 'alloy' }],
      languages: [{ id: 'bg', label: 'Bulgarian' }] };
    const status = { ...UPDATE, settings: { ...UPDATE.settings!, language: 'bg' as const }, choices };
    expect(parseStatusFrame({ type: 'status', status }, VOICE_FEATURES)).toEqual(status);
    expect(parseStatusFrame({ type: 'status', status: { ...status, settings: { ...status.settings, language: 'Bulgarian' } } }, VOICE_FEATURES)).toBeUndefined();
    expect(parseStatusFrame({ type: 'status', status: { ...status, choices: { ...choices, models: [{ ...choices.models[0], token: 'x' }] } } }, VOICE_FEATURES)).toBeUndefined();
    expect(commandFrame({ type: 'settings', settings: { key: 'f8' } }, VOICE_FEATURES).command).toEqual({ type: 'settings', settings: { key: 'f8' } });
    for (const settings of [{}, { language: 'xx' }, { voice: 3 }, { updates: 'later' }, { key: 8 }]) {
      expect(() => commandFrame({ type: 'settings', settings } as VoiceCommand, VOICE_FEATURES)).toThrow('Invalid voice control command.');
    }
  });

  it.each([1, 2] as const)('accepts a pipelined protocol %i hello and commands after readiness', async protocol => {
    const f = await fixture();
    await f.serve(Promise.resolve());
    const raw = await openRawClient(f.endpoint.path);
    const hello = protocol === 1 ? { type: 'hello', protocol } : clientHello(VOICE_FEATURES);
    const commands: VoiceCommand[] = [{ type: 'window', focused: true }, { type: 'call.start' }];
    raw.write(Buffer.concat([encodeVoiceFrame(hello), ...commands.map(command => encodeVoiceFrame(commandFrame(command, VOICE_FEATURES)))]));
    await waitFor(() => expect(f.engine.dispatch.mock.calls.flat()).toEqual(commands));
    expect(raw.destroyed).toBe(false);
  });

  it('bounds pipelined commands while startup readiness is pending', async () => {
    const f = await fixture();
    const startup = Promise.withResolvers<void>();
    await f.serve(startup.promise);
    const raw = await openRawClient(f.endpoint.path);
    raw.write(Buffer.concat([encodeVoiceFrame(clientHello(VOICE_FEATURES)),
      ...Array.from({ length: 33 }, () => encodeVoiceFrame(commandFrame({ type: 'call.start' }, VOICE_FEATURES)))]));
    await waitFor(() => expect(raw.destroyed).toBe(true));
    startup.resolve();
    expect(f.engine.dispatch).not.toHaveBeenCalled();
  });

  it('retains pipelined commands until startup readiness completes', async () => {
    const f = await fixture();
    const startup = Promise.withResolvers<void>();
    await f.serve(startup.promise);
    const raw = await openRawClient(f.endpoint.path);
    raw.write(Buffer.concat([encodeVoiceFrame(clientHello(VOICE_FEATURES)),
      encodeVoiceFrame(commandFrame({ type: 'call.start' }, VOICE_FEATURES))]));
    await waitFor(() => expect(raw.frames).toHaveLength(2));
    expect(f.engine.dispatch).not.toHaveBeenCalled();
    startup.resolve();
    await waitFor(() => expect(f.engine.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'call.start' }));
    expect(raw.destroyed).toBe(false);
  });

  it('round-trips an initial snapshot, later statuses and every command', async () => {
    const f = await fixture();
    expect(await connectVoiceApp({ agentDir: f.agentDir })).toBeUndefined();
    const server = await f.serve();
    const client = await f.connect();
    expect(client.status()).toEqual(INITIAL);
    expect(client.protocol).toBe(2);
    expect(client.version).toBe(VOICE_APP_VERSION);
    expect(client.build).toBe(VOICE_BUILD);
    expect(client.features).toEqual(VOICE_FEATURES);
    expect(server.clients()).toBe(1);

    const updates = vi.fn();
    const stop = client.onStatus(updates);
    f.update(UPDATE);
    await waitFor(() => expect(updates).toHaveBeenCalledExactlyOnceWith(UPDATE));
    expect(client.status()).toEqual(UPDATE);
    stop();
    f.update(INITIAL);
    await waitFor(() => expect(client.status()).toEqual(INITIAL));
    expect(updates).toHaveBeenCalledTimes(1);

    const commands: VoiceCommand[] = [
      { type: 'key', action: 'down' }, { type: 'key', action: 'up' }, { type: 'key', action: 'tap' }, { type: 'key', action: 'cancel' },
      { type: 'window', focused: true }, { type: 'window', focused: false },
      { type: 'call.start' }, { type: 'mute', muted: true }, { type: 'mute', muted: false }, { type: 'call.end' },
      { type: 'focus', session: 'one' }, { type: 'focus' },
      { type: 'settings', settings: { model: 'openai-codex/gpt-live', voice: null, language: 'bg', updates: 'immediate' } },
      { type: 'settings', settings: { language: null } }, { type: 'shutdown' },
    ];
    for (const command of commands) client.dispatch(command);
    await waitFor(() => expect(f.engine.dispatch).toHaveBeenCalledTimes(commands.length));
    expect(vi.mocked(f.engine.dispatch).mock.calls).toEqual(commands.map(command => [command]));
  });

  it('negotiates protocol 2 features and filters initial and broadcast statuses per connection', async () => {
    const f = await fixture();
    f.update(CONFIGURED);
    await f.serve();
    const full = await f.connect();
    const raw = await openRawClient(f.endpoint.path);
    const features = ['window', 'settings'] as const;
    raw.write(encodeVoiceFrame(clientHello(features)));
    await waitFor(() => expect(raw.frames).toHaveLength(3));
    expect(parseEngineGreeting(raw.frames[0])).toEqual({ protocol: 1, build: `${VOICE_BUILD}-window` });
    expect(parseEngineHello(raw.frames[1])).toEqual({ protocol: 2, version: VOICE_APP_VERSION, build: VOICE_BUILD, features: VOICE_FEATURES });

    const filtered = (status: VoiceStatus) => {
      const { language: _, updates: __, ...settings } = status.settings!;
      return { type: 'status', status: { ...status, settings, choices: { models: status.choices!.models } } };
    };
    expect(raw.frames[2]).toEqual(filtered(CONFIGURED));
    expect(parseStatusFrame(raw.frames[2], features)).toEqual({ ...CONFIGURED,
      settings: { ...CONFIGURED.settings, language: undefined, updates: 'immediate' }, choices: { models: CONFIGURED.choices!.models, languages: [] } });
    const next = { ...CONFIGURED, notice: 'Updated' };
    f.update(next);
    await waitFor(() => expect(raw.frames).toHaveLength(4));
    expect(raw.frames[3]).toEqual(filtered(next));
    expect(full.status()).toEqual(next);
  });

  it('keeps the protocol 1 greeting and full status for the Mac app and accepts its commands', async () => {
    const f = await fixture();
    f.update(CONFIGURED);
    await f.serve();
    const raw = await openRawClient(f.endpoint.path);
    await waitFor(() => expect(raw.frames).toHaveLength(1));
    expect(raw.frames[0]).toEqual({ type: 'hello', protocol: 1, build: `${VOICE_BUILD}-window` });
    raw.write('{"type":"hello","protocol":1,"build":"felan-mac/1.2.3"}\n');
    await waitFor(() => expect(raw.frames).toHaveLength(2));
    expect(raw.frames[1]).toEqual({ type: 'status', status: CONFIGURED });
    const commands: VoiceCommand[] = [{ type: 'window', focused: true },
      { type: 'settings', settings: { voice: 'alloy', language: 'bg', updates: 'after-you-speak' } }];
    for (const command of commands) raw.write(encodeVoiceFrame(commandFrame(command, VOICE_FEATURES)));
    await waitFor(() => expect(vi.mocked(f.engine.dispatch).mock.calls).toEqual(commands.map(command => [command])));
    f.update(UPDATE);
    await waitFor(() => expect(raw.frames).toHaveLength(3));
    expect(raw.frames[2]).toEqual({ type: 'status', status: UPDATE });
  });

  it('sends levels only to connections that negotiated them, never to protocol 1 clients', async () => {
    const f = await fixture();
    const server = await f.serve();
    const client = await f.connect();
    const levels = vi.fn();
    const stopped = vi.fn();
    client.onLevel(levels);
    client.onLevel(stopped)();
    const legacy = await openRawClient(f.endpoint.path);
    legacy.write(HELLO);
    const older = await openRawClient(f.endpoint.path);
    older.write(encodeVoiceFrame(clientHello(['window', 'settings', 'language', 'updates', 'mute'])));
    await waitFor(() => expect(server.clients()).toBe(3));
    f.level({ input: 0.5, output: 0 });
    f.level({ input: 0, output: 0 });
    f.update(UPDATE);
    await waitFor(() => {
      expect(client.status()).toEqual(UPDATE);
      for (const raw of [legacy, older]) expect(raw.frames.at(-1)).toEqual({ type: 'status', status: UPDATE });
    });
    expect(levels.mock.calls).toEqual([[{ input: 0.5, output: 0 }], [{ input: 0, output: 0 }]]);
    expect(stopped).not.toHaveBeenCalled();
    expect(legacy.frames.map(frame => (frame as { type: string }).type)).toEqual(['hello', 'status', 'status']);
    expect(older.frames.map(frame => (frame as { type: string }).type)).toEqual(['hello', 'hello', 'status', 'status']);
  });

  it('still disconnects a protocol 1 client that sends a command from a later feature', async () => {
    const f = await fixture();
    const server = await f.serve();
    const raw = await openRawClient(f.endpoint.path);
    raw.write(HELLO);
    await waitFor(() => expect(server.clients()).toBe(1));
    const closed = once(raw, 'close');
    raw.write(encodeVoiceFrame({ type: 'command', command: { type: 'mute', muted: true } }));
    await closed;
    expect(f.engine.dispatch).not.toHaveBeenCalled();
  });

  it('flushes a mismatch frame and closes for a protocol 3 client', async () => {
    const f = await fixture();
    const server = await f.serve();
    const raw = await openRawClient(f.endpoint.path);
    const closed = once(raw, 'close');
    raw.write('{"type":"hello","protocol":3}\n');
    await closed;
    expect(raw.frames).toEqual([{ type: 'hello', protocol: 1, build: `${VOICE_BUILD}-window` }, { type: 'mismatch', supported: VOICE_PROTOCOLS }]);
    expect(server.clients()).toBe(0);
    expect(f.engine.dispatch).not.toHaveBeenCalled();
  });

  it('releases mismatched connection slots when clients keep their write sides open', async () => {
    const f = await fixture();
    const server = await f.serve();
    for (let index = 0; index < 64; index++) {
      const raw = await openRawClient(f.endpoint.path, true);
      const ended = once(raw, 'end');
      raw.write('{"type":"hello","protocol":3}\n');
      await ended;
      expect(raw.frames.at(-1)).toEqual({ type: 'mismatch', supported: VOICE_PROTOCOLS });
    }
    expect((await f.connect()).status()).toEqual(INITIAL);
    expect(server.clients()).toBe(1);
  }, 15_000);

  it.each([
    { type: 'window', focused: true }, { type: 'settings', settings: { voice: 'alloy' } },
    { type: 'settings', settings: { language: 'bg' } }, { type: 'settings', settings: { updates: 'immediate' } }, { type: 'mute', muted: true },
  ])('disconnects a client that sends the unshared command $type with $settings', async command => {
    const f = await fixture();
    const server = await f.serve();
    const kept = await f.connect();
    const raw = await openRawClient(f.endpoint.path);
    const features: VoiceFeature[] = command.type === 'settings' && !('voice' in command.settings) ? ['settings'] : [];
    raw.write(encodeVoiceFrame(clientHello(features)));
    await waitFor(() => expect(server.clients()).toBe(2));
    const closed = once(raw, 'close');
    raw.write(encodeVoiceFrame({ type: 'command', command }));
    await closed;
    await waitFor(() => expect(server.clients()).toBe(1));
    expect(f.engine.dispatch).not.toHaveBeenCalled();
    f.update(UPDATE);
    await waitFor(() => expect(kept.status()).toEqual(UPDATE));
  });

  it('uses the engine feature list for protocol 2 instead of its build suffix', async () => {
    const f = await fixture();
    const features = ['settings'] as const;
    const commands: VoiceCommand[] = [];
    await serveRawEngine(f, socket => {
      socket.write(encodeVoiceFrame(engineGreeting(VOICE_BUILD)));
      let ready = false;
      receiveVoiceFrames(socket, frame => {
        if (!ready) {
          expect(parseClientHello(frame)).toEqual({ protocol: 2, features: VOICE_FEATURES });
          ready = true;
          socket.write(encodeVoiceFrame(engineHello({ version: 'test-version', build: VOICE_BUILD, features })));
          socket.write(encodeVoiceFrame(statusFrame(CONFIGURED, features)));
        } else {
          const command = parseCommandFrame(frame, features);
          if (!command) throw new Error('Invalid client command.');
          commands.push(command);
        }
      });
    });
    const client = await f.connect();
    expect(client).toMatchObject({ protocol: 2, version: 'test-version', build: VOICE_BUILD, features });
    expect(client.status().settings).not.toHaveProperty('language');
    expect(client.status().settings?.updates).toBe('immediate');
    expect(client.status().choices?.languages).toEqual([]);
    client.dispatch({ type: 'window', focused: true });
    client.dispatch({ type: 'key', action: 'cancel' });
    await waitFor(() => expect(commands).toEqual([{ type: 'key', action: 'cancel' }]));
    expect(() => client.dispatch({ type: 'settings', settings: { language: 'bg' } })).toThrow('The connected Felan Voice does not support this settings command.');
    expect(() => client.dispatch({ type: 'mute', muted: true })).toThrow('The connected Felan Voice does not support this mute command.');
  });

  it('reports an engine protocol mismatch without reconnecting through the legacy path', async () => {
    const f = await fixture();
    const accepts = vi.fn();
    await serveRawEngine(f, socket => {
      accepts();
      socket.write('{"type":"hello","protocol":3}\n');
      receiveVoiceFrames(socket, () => socket.end('{"type":"mismatch","supported":[3]}\n'));
    });
    await expect(connectVoiceApp({ agentDir: f.agentDir })).rejects.toMatchObject({
      constructor: VoiceProtocolMismatchError, supported: [3], message: 'The running Felan Voice speaks protocol 3. Run felan voice restart.',
    });
    expect(accepts).toHaveBeenCalledOnce();
  });

  it('reconnects to an idle legacy engine, shuts it down and waits until nothing listens', async () => {
    const f = await fixture();
    const legacy = await serveLegacyEngine(f, INITIAL, VOICE_BUILD);
    expect(await connectVoiceApp({ agentDir: f.agentDir })).toBeUndefined();
    expect(legacy.hellos).toEqual([2, 1]);
    expect(legacy.commands).toEqual([{ type: 'shutdown' }]);
    expect(await connectVoiceApp({ agentDir: f.agentDir })).toBeUndefined();
  });

  it.each(['older', 'older-window', undefined])('keeps a legacy call with build %s and derives its window support', async build => {
    const f = await fixture();
    const legacy = await serveLegacyEngine(f, CONFIGURED, build);
    const client = await f.connect();
    const window = build?.endsWith('-window') === true;
    expect(legacy.hellos).toEqual([2, 1]);
    expect(client).toMatchObject({ protocol: 1, version: undefined, build,
      features: [...(window ? ['window'] : []), 'settings', 'language', 'updates'] });
    expect(client.status()).toEqual(CONFIGURED);
    expect(() => client.dispatch({ type: 'mute', muted: true })).toThrow('The connected Felan Voice does not support this mute command.');
    const commands: VoiceCommand[] = [{ type: 'window', focused: true }, { type: 'key', action: 'cancel' }, { type: 'focus', session: 'legacy-call' }];
    for (const command of commands) client.dispatch(command);
    await waitFor(() => expect(legacy.commands).toEqual(window ? commands : commands.slice(2)));
  });

  it('tracks multiple clients and closing one never stops the engine', async () => {
    const f = await fixture();
    const server = await f.serve();
    const counts = vi.fn();
    const stop = server.onClients(counts);
    const first = await f.connect();
    const second = await f.connect();
    expect(counts.mock.calls).toEqual([[1], [2]]);

    await first.close();
    await waitFor(() => expect(server.clients()).toBe(1));
    expect(counts.mock.calls).toEqual([[1], [2], [1]]);
    expect(f.engine.close).not.toHaveBeenCalled();
    f.update(UPDATE);
    await waitFor(() => expect(second.status()).toEqual(UPDATE));

    stop();
    await second.close();
    await waitFor(() => expect(server.clients()).toBe(0));
    expect(counts.mock.calls).toEqual([[1], [2], [1]]);
    await f.connect();
    await server.close();
    expect(f.listeners()).toBe(0);
    expect(f.engine.close).not.toHaveBeenCalled();
  });

  it('flushes background focus and call commands before closing the connection', async () => {
    const f = await fixture();
    await f.serve();
    const client = await f.connect();
    client.dispatch({ type: 'focus', session: 'work' });
    client.dispatch({ type: 'call.start' });
    await client.close();
    await waitFor(() => expect(f.engine.dispatch.mock.calls.flat()).toEqual([{ type: 'focus', session: 'work' }, { type: 'call.start' }]));
  });

  it('inspects an idle older build without replacing it', async () => {
    const f = await fixture();
    const older = await serveVoiceControl(f.engine, { agentDir: f.agentDir, build: 'older' });
    cleanup.push(older.close);
    expect(await isVoiceAppListening(f.agentDir)).toBe(true);
    const client = await connectVoiceApp({ agentDir: f.agentDir, replaceStale: false });
    expect(client?.build).toBe('older');
    expect(client?.status().phase).toBe('off');
    await client?.close();
    expect(f.engine.dispatch).not.toHaveBeenCalled();
    await older.close();
    expect(await isVoiceAppListening(f.agentDir)).toBe(false);
  });

  it('terminates only the PID from an owned control lock, including the short socket path fallback', async () => {
    const f = await fixture(true);
    await f.serve();
    if (process.platform === 'win32') {
      expect(() => terminateVoiceApp(f.agentDir)).toThrow('available only on POSIX');
      return;
    }
    const lock = join(f.endpoint.directory!, 'control.lock');
    const current = (await readdir(lock))[0]!;
    await rename(join(lock, current), join(lock, '424242-.launch-test'));
    const kill = vi.spyOn(process, 'kill').mockReturnValue(true);
    expect(terminateVoiceApp(f.agentDir)).toBe(424242);
    expect(kill).toHaveBeenCalledExactlyOnceWith(424242, 'SIGTERM');
    await rename(join(lock, '424242-.launch-test'), join(lock, current));
  });

  it('rejects unsafe lock directories and malformed lock tokens without signalling', async () => {
    const f = await fixture();
    if (process.platform === 'win32') {
      expect(() => terminateVoiceApp(f.agentDir)).toThrow('available only on POSIX');
      return;
    }
    const kill = vi.spyOn(process, 'kill').mockReturnValue(true);
    expect(terminateVoiceApp(f.agentDir)).toBeUndefined();
    await mkdir(f.endpoint.directory!, { mode: 0o700 });
    const lock = join(f.endpoint.directory!, 'control.lock');
    await mkdir(lock, { mode: 0o700 });
    await writeFile(join(lock, 'invalid-token'), '');
    expect(() => terminateVoiceApp(f.agentDir)).toThrow('Invalid voice control lock');
    await chmod(lock, 0o777);
    expect(() => terminateVoiceApp(f.agentDir)).toThrow('Unsafe voice control lock');
    expect(kill).not.toHaveBeenCalled();
  });

  it('only forwards aggregate window focus changes across clients and disconnects', async () => {
    const f = await fixture();
    const server = await f.serve();
    const first = await f.connect();
    const second = await f.connect();
    const dispatch = vi.mocked(f.engine.dispatch);
    const focused = { type: 'window', focused: true } as const;
    const blurred = { type: 'window', focused: false } as const;
    const changes = () => dispatch.mock.calls.map(([command]) => command).filter(command => command.type === 'window');

    async function report(client: VoiceEngineHandle, ...states: boolean[]) {
      for (const state of states) client.dispatch(state ? focused : blurred);
      const marker = { type: 'focus', session: String(dispatch.mock.calls.length) } as const;
      client.dispatch(marker);
      await waitFor(() => expect(dispatch).toHaveBeenLastCalledWith(marker));
    }

    expect(dispatch).not.toHaveBeenCalled();
    await report(first, false, true, true);
    await report(second, true, true);
    await report(first, false, false);
    expect(changes()).toEqual([focused]);

    await report(second, false, false);
    expect(changes()).toEqual([focused, blurred]);

    await report(first, true);
    await report(second, true);
    await first.close();
    await waitFor(() => expect(server.clients()).toBe(1));
    expect(changes()).toEqual([focused, blurred, focused]);

    await second.close();
    await waitFor(() => expect(server.clients()).toBe(0));
    expect(changes()).toEqual([focused, blurred, focused, blurred]);
  });

  it.each(['close', 'invalid frame'])('releases a held key once on disconnect by %s', async reason => {
    const f = await fixture();
    const server = await f.serve();
    const other = await f.connect();
    const raw = await openRawClient(f.endpoint.path);
    raw.write(HELLO);
    const down = { type: 'key', action: 'down' } as const;
    raw.write(encodeVoiceFrame(commandFrame(down, VOICE_FEATURES)));
    await waitFor(() => expect(f.engine.dispatch).toHaveBeenCalledExactlyOnceWith(down));

    await other.close();
    await waitFor(() => expect(server.clients()).toBe(1));
    expect(f.engine.dispatch).toHaveBeenCalledExactlyOnceWith(down);

    if (reason === 'close') raw.end();
    else raw.write('{\n');
    await waitFor(() => expect(server.clients()).toBe(0));
    expect(vi.mocked(f.engine.dispatch).mock.calls).toEqual([[down], [{ type: 'key', action: 'up' }]]);
  });

  it.each([
    { name: 'releasing the key', actions: ['down', 'up'] },
    { name: 'cancelling the key', actions: ['down', 'cancel'] },
    { name: 'tapping the key', actions: ['tap'] },
  ] as const)('does not send a key up on disconnect after $name', async ({ actions }) => {
    const f = await fixture();
    const server = await f.serve();
    const client = await f.connect();
    const commands = actions.map(action => ({ type: 'key', action }) as const);
    for (const command of commands) client.dispatch(command);
    await waitFor(() => expect(f.engine.dispatch).toHaveBeenCalledTimes(commands.length));

    await client.close();
    await waitFor(() => expect(server.clients()).toBe(0));
    expect(vi.mocked(f.engine.dispatch).mock.calls).toEqual(commands.map(command => [command]));
  });

  it('reports a lost engine with a final off status, but not after the handle closes itself', async () => {
    const f = await fixture();
    const server = await f.serve();
    const kept = await f.connect();
    const own = await f.connect();
    f.update(UPDATE);
    await waitFor(() => expect(kept.status()).toEqual(UPDATE));
    const statuses = vi.fn();
    kept.onStatus(statuses);
    const levels = vi.fn();
    kept.onLevel(levels);
    own.onLevel(levels);
    const ownLost = vi.fn();
    void own.lost.then(ownLost);
    await own.close();
    const lost = vi.fn();
    void kept.lost.then(lost);
    await server.close();
    await waitFor(() => expect(lost).toHaveBeenCalledOnce());
    const stopped = { ...UPDATE, phase: 'off', mode: 'idle', micMuted: true, error: 'The voice engine stopped.' };
    expect(statuses).toHaveBeenLastCalledWith(stopped);
    expect(levels).toHaveBeenCalledExactlyOnceWith({ input: 0, output: 0 });
    expect(kept.status()).toEqual(stopped);
    expect(ownLost).not.toHaveBeenCalled();
  });

  it('replaces a different build of the same version once its call ends', async () => {
    const f = await fixture();
    const build = `${VOICE_APP_VERSION}+${VOICE_BUILD.endsWith('+1') ? 2 : 1}`;
    const older = await serveVoiceControl(f.engine, { agentDir: f.agentDir, build });
    cleanup.push(older.close);
    vi.mocked(f.engine.dispatch).mockImplementation(command => { if (command.type === 'shutdown') void older.close(); });
    f.update({ ...INITIAL, phase: 'listening', mode: 'call', micMuted: false });
    const inCall = await connectVoiceApp({ agentDir: f.agentDir });
    expect(inCall?.build).toBe(build);
    inCall?.dispatch({ type: 'window', focused: true });
    inCall?.dispatch({ type: 'key', action: 'cancel' });
    inCall?.dispatch({ type: 'focus', session: 'older-session' });
    await waitFor(() => expect(vi.mocked(f.engine.dispatch).mock.calls).toEqual([
      [{ type: 'window', focused: true }], [{ type: 'key', action: 'cancel' }], [{ type: 'focus', session: 'older-session' }],
    ]));
    await inCall?.close();
    vi.mocked(f.engine.dispatch).mockClear();

    f.update(INITIAL);
    expect(await connectVoiceApp({ agentDir: f.agentDir })).toBeUndefined();
    expect(f.engine.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'shutdown' });
    const current = await f.serve();
    const client = await f.connect();
    expect(client.build).toBe(VOICE_BUILD);
    expect(current.clients()).toBe(1);
  });

  it.each(['0.0.0', `${VOICE_APP_VERSION.split('-')[0]}-0`])('stops idle engine %s when the installed version is newer', async version => {
    const f = await fixture();
    const engine = await serveIdleEngine(f, version);
    expect(await connectVoiceApp({ agentDir: f.agentDir })).toBeUndefined();
    expect(engine.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'shutdown' });
  });

  it.each([`${NEXT_VOICE_MAJOR}.0.0`, `${NEXT_VOICE_MAJOR}.0.0-rc.1`, 'unknown'])('keeps idle engine %s when it is not known to be older', async version => {
    const f = await fixture();
    const engine = await serveIdleEngine(f, version);
    const client = await f.connect();
    expect(client).toMatchObject({ version, build: engine.build });
    expect(client.status()).toEqual(INITIAL);
    expect(engine.dispatch).not.toHaveBeenCalled();
  });

  it('rejects concurrent and later listeners, then allows a restart', async () => {
    const f = await fixture();
    const results = await Promise.allSettled([f.serve(), f.serve()]);
    expect(results.filter(result => result.status === 'fulfilled')).toHaveLength(1);
    expect(results.find(result => result.status === 'rejected')).toMatchObject({ reason: expect.any(VoiceAlreadyRunningError) });
    const client = await f.connect();
    await expect(f.serve()).rejects.toBeInstanceOf(VoiceAlreadyRunningError);
    expect(client.status()).toEqual(INITIAL);
    const owner = results.find(result => result.status === 'fulfilled')!.value;
    await owner.close();
    await f.serve();
    await f.connect();
  });

  it('preserves a live endpoint and recovers after a listener process crashes', async () => {
    const f = await fixture();
    if (f.endpoint.directory) await mkdir(f.endpoint.directory, { mode: 0o700 });
    const child = spawn(process.execPath, ['-e', `
      require('node:net').createServer(socket => socket.resume())
        .listen(process.argv[1], () => process.stdout.write('ready\\n'));
    `, f.endpoint.path], { stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true });
    const exited = new Promise<void>(resolve => child.once('close', () => resolve()));
    cleanup.push(async () => {
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
      await exited;
    });
    let diagnostics = '';
    child.stderr.on('data', chunk => { diagnostics += chunk; });
    const started = once(child.stdout, 'data').then(([chunk]) => String(chunk).trim());
    expect(await Promise.race([started, exited.then(() => diagnostics)])).toBe('ready');
    await expect(f.serve()).rejects.toBeInstanceOf(VoiceAlreadyRunningError);
    if (f.endpoint.directory) {
      const lock = join(f.endpoint.directory, 'control.lock');
      await mkdir(lock, { mode: 0o700 });
      await writeFile(join(lock, `${child.pid}-.launch-test`), '');
    }
    child.kill('SIGKILL');
    await exited;
    if (f.endpoint.directory) expect((await lstat(f.endpoint.path)).isSocket()).toBe(true);
    expect(await connectVoiceApp({ agentDir: f.agentDir })).toBeUndefined();
    await f.serve();
    expect((await f.connect()).status()).toEqual(INITIAL);
  }, 15_000);

  it('uses the platform endpoint and keeps the long-path Unix fallback private', async () => {
    const f = await fixture(true);
    const hash = createHash('sha256').update(f.agentDir).digest('hex').slice(0, 16);
    if (process.platform === 'win32') {
      expect(f.endpoint.path).toBe(`\\\\.\\pipe\\felan-voice-${hash}`);
    } else {
      expect(f.endpoint.directory).toBe(join(tmpdir(), `fv-${hash}`));
    }
    await f.serve();
    if (f.endpoint.directory) expect((await lstat(f.endpoint.directory)).mode & 0o777).toBe(0o700);
    expect((await f.connect()).status()).toEqual(INITIAL);
  });

  it.runIf(process.platform !== 'win32')('never unlinks an ordinary file at the Unix socket path', async () => {
    const f = await fixture();
    expect(f.endpoint.path).toBe(join(f.agentDir, 'voice', 'control.sock'));
    await mkdir(dirname(f.endpoint.path), { mode: 0o700 });
    await writeFile(f.endpoint.path, 'keep');
    await expect(f.serve()).rejects.toThrow('must be an owned Unix socket');
    await expect(connectVoiceApp({ agentDir: f.agentDir })).rejects.toThrow('must be an owned Unix socket');
    expect(await readFile(f.endpoint.path, 'utf8')).toBe('keep');
  });

  it.each([
    { title: 'missing hello', hello: false, frame: '{"type":"command","command":{"type":"shutdown"}}\n' },
    { title: 'missing protocol 2 features', hello: false, frame: '{"type":"hello","protocol":2}\n' },
    { title: 'invalid JSON', hello: true, frame: '{\n' },
    { title: 'invalid UTF-8', hello: true, frame: Buffer.from([0xff, 10]) },
    { title: 'unknown command', hello: true, frame: '{"type":"command","command":{"type":"other"}}\n' },
    { title: 'extra command field', hello: true, frame: '{"type":"command","command":{"type":"call.end","session":"one"}}\n' },
    { title: 'invalid command field', hello: true, frame: '{"type":"command","command":{"type":"key","action":false}}\n' },
    { title: 'missing window focus', hello: true, frame: '{"type":"command","command":{"type":"window"}}\n' },
    { title: 'non-boolean window focus', hello: true, frame: '{"type":"command","command":{"type":"window","focused":"true"}}\n' },
    { title: 'extra window field', hello: true, frame: '{"type":"command","command":{"type":"window","focused":true,"session":"one"}}\n' },
    { title: 'oversized unterminated frame', hello: true, frame: Buffer.alloc(256 * 1024, 'x') },
  ])('disconnects only the client with $title', async ({ hello, frame }) => {
    const f = await fixture();
    const server = await f.serve();
    const client = await f.connect();
    const raw = await openRawClient(f.endpoint.path);
    if (hello) {
      raw.write(HELLO);
      await waitFor(() => expect(server.clients()).toBe(2));
    }
    raw.write(frame);
    await waitFor(() => expect(raw.destroyed).toBe(true));
    expect(f.engine.dispatch).not.toHaveBeenCalled();
    await waitFor(() => expect(server.clients()).toBe(1));
    f.update(UPDATE);
    await waitFor(() => expect(client.status()).toEqual(UPDATE));
  }, 15_000);

  it('counts frame bytes and accepts a fragmented command exactly at the limit', async () => {
    const f = await fixture();
    await f.serve();
    const socket = await openRawClient(f.endpoint.path);
    const encode = (session: string) => Buffer.from(JSON.stringify({ type: 'command', command: { type: 'focus', session } }) + '\n');
    const session = 'é' + 'x'.repeat(256 * 1024 - encode('é').length);
    const frame = encode(session);
    expect(frame.length).toBe(256 * 1024);
    const split = frame.indexOf(0xc3) + 1;
    socket.write(HELLO + frame.subarray(0, split - 1).toString());
    socket.write(frame.subarray(split - 1, split));
    socket.write(frame.subarray(split));
    await waitFor(() => expect(f.engine.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'focus', session }));
  });

  it('rejects a valid hello followed by a malformed status', async () => {
    const f = await fixture();
    await serveRawEngine(f, socket => {
      socket.write(encodeVoiceFrame(engineGreeting(VOICE_BUILD)));
      receiveVoiceFrames(socket, () => {
        socket.write(encodeVoiceFrame(engineHello({ version: VOICE_APP_VERSION, build: VOICE_BUILD, features: VOICE_FEATURES })));
        socket.write('{"type":"status","status":{"phase":"listening"}}\n');
      });
    });
    await expect(connectVoiceApp({ agentDir: f.agentDir })).rejects.toThrow('Invalid voice control frame');
  });
});

async function hostFixture(f: Awaited<ReturnType<typeof fixture>>) {
  if (f.endpoint.directory) await mkdir(f.endpoint.directory, { mode: 0o700 });
    const cli = join(f.agentDir, 'fixture-cli.cjs');
    await writeFile(cli, `
      const { writeSync } = require('node:fs');
      const sockets = new Set();
      const server = require('node:net').createServer(socket => {
        sockets.add(socket);
        socket.on('close', () => sockets.delete(socket));
        socket.on('error', () => {});
        socket.setEncoding('utf8');
        socket.write(${JSON.stringify(JSON.stringify(engineGreeting(VOICE_BUILD)) + '\n')});
        let received = '';
        socket.on('data', chunk => {
          received += chunk;
          let newline;
          while ((newline = received.indexOf('\\n')) !== -1) {
            const frame = JSON.parse(received.slice(0, newline));
            received = received.slice(newline + 1);
            if (frame.type === 'hello' && frame.protocol === 2) {
              socket.write(${JSON.stringify(JSON.stringify(engineHello({ version: VOICE_APP_VERSION, build: VOICE_BUILD, features: VOICE_FEATURES })) + '\n'
                + JSON.stringify(statusFrame(INITIAL, VOICE_FEATURES)) + '\n')});
            } else if (frame.command?.type === 'shutdown') {
              server.close();
              for (const client of sockets) client.end();
            }
          }
        });
      });
      writeSync(1, process.argv.slice(2).join(' ') + '\\n');
      writeSync(2, process.env.FELAN_AGENT_DIR + '\\n');
      server.on('error', error => process.exit(error.code === 'EADDRINUSE' ? 2 : 1));
      server.listen(${JSON.stringify(f.endpoint.path)}, () => { writeSync(3, Buffer.from([1])); require('node:fs').closeSync(3); });
      setTimeout(() => process.exit(0), 10_000).unref();
    `);
  return cli;
}

describe('ensureVoiceApp', () => {
  it('starts the host detached through its readiness pipe with the selected agent dir and appends both logs', async () => {
    const f = await fixture();
    const logPath = join(f.agentDir, 'logs', 'voice.log');
    await mkdir(dirname(logPath), { mode: 0o700 });
    await writeFile(logPath, 'old log\n', { mode: 0o600 });
    const cli = await hostFixture(f);
    const client = await ensureVoiceApp({ agentDir: f.agentDir, entrypoint: cli, args: ['--daemon-runtime', '/selected-runtime'] });
    cleanup.push(async () => { client.dispatch({ type: 'shutdown' }); await client.close(); });
    expect(client.status()).toEqual(INITIAL);
    expect(await readFile(logPath, 'utf8')).toBe(`old log\n--daemon-runtime /selected-runtime\n${f.agentDir}\n`);
    client.dispatch({ type: 'shutdown' });
    await vi.waitFor(async () => {
      const stillRunning = await connectVoiceApp({ agentDir: f.agentDir, timeoutMs: 3_000 });
      await stillRunning?.close();
      expect(stillRunning).toBeUndefined();
    }, { timeout: 5_000 });
  }, 15_000);

  it('reuses an existing listener without starting the supplied entrypoint', async () => {
    const f = await fixture();
    await f.serve();
    const client = await ensureVoiceApp({ agentDir: f.agentDir, entrypoint: join(f.agentDir, 'does-not-exist.js') });
    cleanup.push(() => client.close());
    expect(client.status()).toEqual(INITIAL);
  });

  it('connects once to a newer idle engine without launching the host', async () => {
    const f = await fixture();
    const engine = await serveIdleEngine(f, `${NEXT_VOICE_MAJOR}.0.0`);
    vi.mocked(spawn).mockImplementation(() => { throw new Error('The host must not start.'); });
    const client = await ensureVoiceApp({ agentDir: f.agentDir, entrypoint: join(f.agentDir, 'does-not-exist.js') });
    cleanup.push(() => client.close());
    expect(client.build).toBe(engine.build);
    expect(engine.handshake).toHaveBeenCalledOnce();
    expect(engine.dispatch).not.toHaveBeenCalled();
    expect(spawn).not.toHaveBeenCalled();
  });

  it('names the log path when the child exits before readiness', async () => {
    const f = await fixture();
    const cli = join(f.agentDir, 'failed.cjs');
    await writeFile(cli, 'process.exit(1);');
    await expect(ensureVoiceApp({ agentDir: f.agentDir, entrypoint: cli }))
      .rejects.toThrow(`Felan Voice could not start. See ${join(f.agentDir, 'logs', 'voice.log')}.`);
  });

  it('reports the readiness deadline and detaches the launch channel', async () => {
    const f = await fixture();
    const channel = new PassThrough();
    const child = Object.assign(new EventEmitter(), { stdio: [null, null, null, channel], unref: vi.fn() });
    const spawned = Promise.withResolvers<void>();
    vi.mocked(spawn).mockImplementationOnce(() => { spawned.resolve(); return child as unknown as ReturnType<typeof spawn>; });
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const pending = expect(ensureVoiceApp({ agentDir: f.agentDir, entrypoint: 'fixture.js' }))
      .rejects.toThrow(`Felan Voice did not become ready within 10000 ms. See ${join(f.agentDir, 'logs', 'voice.log')}.`);
    // The probe for an existing app is real I/O on a Windows pipe, so the readiness timer starts only after spawn.
    await spawned.promise;
    await vi.advanceTimersByTimeAsync(10_000);
    await pending;
    expect(channel.destroyed).toBe(true);
    expect(child.unref).toHaveBeenCalledOnce();
  });

  it('connects both front ends when two detached children race to start', async () => {
    const f = await fixture();
    const cli = await hostFixture(f);
    const clients = await Promise.all([ensureVoiceApp({ agentDir: f.agentDir, entrypoint: cli }),
      ensureVoiceApp({ agentDir: f.agentDir, entrypoint: cli })]);
    for (const client of clients) cleanup.push(async () => { client.dispatch({ type: 'shutdown' }); await client.close(); });
    expect(clients.map(client => client.status())).toEqual([INITIAL, INITIAL]);
    clients[0]!.dispatch({ type: 'shutdown' });
    await Promise.all(clients.map(client => client.lost));
  }, 15_000);

});

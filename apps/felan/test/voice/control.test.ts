import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { lstat, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createConnection, createServer, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { VoiceCommand, VoiceEngineHandle, VoiceStatus } from '../../src/voice/contracts.js';
import { voiceEndpoint } from '../../src/voice/control/endpoint.js';
import { connectVoiceControl, ensureVoiceEngine, serveVoiceControl, VoiceAlreadyRunningError } from '../../src/voice/control/index.js';
import { commandFrame, readStatus, VOICE_BUILD } from '../../src/voice/control/protocol.js';

const HELLO = '{"type":"hello","protocol":1}\n';
const INITIAL: VoiceStatus = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [] };
const UPDATE: VoiceStatus = {
  phase: 'speaking', mode: 'call', micMuted: false, focus: 'one', notice: 'ready',
  settings: { provider: 'openai-codex', model: 'gpt-live', key: 'f8', voice: 'alloy', updates: 'after-you-speak' },
  sessions: [{ session: 'one', title: 'Session', state: 'working', detail: 'Details' }],
  captions: [{ id: 'one', text: 'Hi 👋\nHello', speaker: 'felan', final: true }],
};

const cleanup: Array<() => Promise<unknown>> = [];
afterEach(async () => {
  vi.unstubAllEnvs();
  while (cleanup.length) await cleanup.pop()!();
});

function engineFixture() {
  let current = INITIAL;
  const listeners = new Set<(status: VoiceStatus) => void>();
  const engine: VoiceEngineHandle = {
    status: () => current,
    onStatus(listener) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    dispatch: vi.fn(),
    close: vi.fn(async () => {}),
  };
  return {
    engine,
    update(status: VoiceStatus) { current = status; for (const listener of listeners) listener(status); },
    listeners: () => listeners.size,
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
    async serve() {
      const server = await serveVoiceControl(mock.engine, { agentDir });
      cleanup.push(server.close);
      return server;
    },
    async connect() {
      const client = await connectVoiceControl({ agentDir });
      if (!client) throw new Error('Expected voice engine to be listening.');
      cleanup.push(() => client.close());
      return client;
    },
  };
}

function waitFor(assertion: () => void) {
  return vi.waitFor(assertion, { timeout: 5_000 });
}

async function openRawClient(path: string) {
  const socket = createConnection(path);
  socket.on('error', () => {});
  socket.resume();
  const closed = new Promise<void>(resolve => socket.once('close', () => resolve()));
  cleanup.push(async () => { socket.destroy(); await closed; });
  await once(socket, 'connect');
  return socket;
}

describe('voice control channel', () => {
  it('defaults the delivery setting in older status frames and rejects invalid values', () => {
    const { updates: _, ...settings } = UPDATE.settings!;
    const read = (wireSettings: object) => readStatus({ type: 'status', status: { ...UPDATE, settings: wireSettings } });
    const immediate = { ...UPDATE, settings: { ...settings, updates: 'immediate' } };
    expect(read(settings)).toEqual(immediate);
    expect(read(immediate.settings)).toEqual(immediate);
    for (const updates of ['later', false, null]) expect(read({ ...settings, updates })).toBeUndefined();
  });

  it('reads settings choices and a pinned language, and rejects invalid settings commands', () => {
    const choices = { models: [{ model: 'openai-codex/gpt-live', label: 'GPT-Live', available: true, voices: ['alloy'], defaultVoice: 'alloy' }],
      languages: [{ id: 'bg', label: 'Bulgarian' }] };
    const status = { ...UPDATE, settings: { ...UPDATE.settings!, language: 'bg' as const }, choices };
    expect(readStatus({ type: 'status', status })).toEqual(status);
    expect(readStatus({ type: 'status', status: { ...status, settings: { ...status.settings, language: 'Bulgarian' } } })).toBeUndefined();
    expect(readStatus({ type: 'status', status: { ...status, choices: { ...choices, models: [{ ...choices.models[0], token: 'x' }] } } })).toBeUndefined();
    for (const settings of [{}, { language: 'xx' }, { voice: 3 }, { updates: 'later' }, { key: 'f8' }]) {
      expect(() => commandFrame({ type: 'settings', settings } as VoiceCommand)).toThrow('Invalid voice control command.');
    }
  });

  it('round-trips an initial snapshot, later statuses and every command', async () => {
    const f = await fixture();
    expect(await connectVoiceControl({ agentDir: f.agentDir })).toBeUndefined();
    const server = await f.serve();
    const client = await f.connect();
    expect(client.status()).toEqual(INITIAL);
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
      { type: 'call.start' }, { type: 'call.end' }, { type: 'focus', session: 'one' }, { type: 'focus' },
      { type: 'settings', settings: { model: 'openai-codex/gpt-live', voice: null, language: 'bg', updates: 'immediate' } },
      { type: 'settings', settings: { language: null } }, { type: 'shutdown' },
    ];
    for (const command of commands) client.dispatch(command);
    await waitFor(() => expect(f.engine.dispatch).toHaveBeenCalledTimes(commands.length));
    expect(vi.mocked(f.engine.dispatch).mock.calls).toEqual(commands.map(command => [command]));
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
    raw.write(commandFrame(down));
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
    const ownLost = vi.fn();
    void own.lost.then(ownLost);
    await own.close();
    const lost = vi.fn();
    void kept.lost.then(lost);
    await server.close();
    await waitFor(() => expect(lost).toHaveBeenCalledOnce());
    const stopped = { ...UPDATE, phase: 'off', mode: 'idle', micMuted: true, error: 'The voice engine stopped.' };
    expect(statuses).toHaveBeenLastCalledWith(stopped);
    expect(kept.status()).toEqual(stopped);
    expect(ownLost).not.toHaveBeenCalled();
  });

  it('replaces an idle engine from another build and keeps one that is in a call', async () => {
    const f = await fixture();
    const older = await serveVoiceControl(f.engine, { agentDir: f.agentDir, build: 'older' });
    cleanup.push(older.close);
    vi.mocked(f.engine.dispatch).mockImplementation(command => { if (command.type === 'shutdown') void older.close(); });
    f.update({ ...INITIAL, phase: 'listening', mode: 'call', micMuted: false });
    const inCall = await connectVoiceControl({ agentDir: f.agentDir });
    expect(inCall?.build).toBe('older');
    inCall?.dispatch({ type: 'window', focused: true });
    inCall?.dispatch({ type: 'key', action: 'cancel' });
    inCall?.dispatch({ type: 'focus', session: 'older-session' });
    await vi.waitFor(() => expect(f.engine.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'focus', session: 'older-session' }));
    await inCall?.close();
    vi.mocked(f.engine.dispatch).mockClear();

    f.update(INITIAL);
    expect(await connectVoiceControl({ agentDir: f.agentDir })).toBeUndefined();
    expect(f.engine.dispatch).toHaveBeenCalledExactlyOnceWith({ type: 'shutdown' });
    const current = await f.serve();
    const client = await f.connect();
    expect(client.build).toBe(VOICE_BUILD);
    expect(current.clients()).toBe(1);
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
    expect(await connectVoiceControl({ agentDir: f.agentDir })).toBeUndefined();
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
    await expect(connectVoiceControl({ agentDir: f.agentDir })).rejects.toThrow('must be an owned Unix socket');
    expect(await readFile(f.endpoint.path, 'utf8')).toBe('keep');
  });

  it.each([
    { title: 'missing hello', hello: false, frame: '{"type":"command","command":{"type":"shutdown"}}\n' },
    { title: 'wrong protocol', hello: false, frame: '{"type":"hello","protocol":2}\n' },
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
    if (f.endpoint.directory) await mkdir(f.endpoint.directory, { mode: 0o700 });
    const sockets = new Set<Socket>();
    const raw = createServer(socket => {
      sockets.add(socket);
      socket.on('error', () => {});
      socket.once('close', () => sockets.delete(socket));
      socket.write(HELLO + '{"type":"status","status":{"phase":"listening"}}\n');
    });
    raw.listen(f.endpoint.path);
    await once(raw, 'listening');
    cleanup.push(async () => {
      for (const socket of sockets) socket.destroy();
      await new Promise<void>(resolve => raw.close(() => resolve()));
    });
    await expect(connectVoiceControl({ agentDir: f.agentDir })).rejects.toThrow('Invalid voice control frame');
  });
});

describe('ensureVoiceEngine', () => {
  it('spawns with the override, waits for status and then reuses that listener', async () => {
    const f = await fixture();
    const cli = join(f.agentDir, 'fixture-cli.js');
    vi.stubEnv('FELAN_CLI', cli);
    const launch = vi.fn(() => { void f.serve(); });
    const client = await ensureVoiceEngine({ agentDir: f.agentDir, spawn: launch });
    cleanup.push(() => client.close());
    expect(launch).toHaveBeenCalledExactlyOnceWith(process.execPath, [cli, 'voice', '--background'], join(f.agentDir, 'logs', 'voice.log'));
    expect(client.status()).toEqual(INITIAL);

    const second = await ensureVoiceEngine({ agentDir: f.agentDir, spawn: launch });
    cleanup.push(() => second.close());
    expect(second.status()).toEqual(INITIAL);
    expect(launch).toHaveBeenCalledTimes(1);
  }, 15_000);

  it('starts the CLI in the background with the selected agent dir and appends both logs', async () => {
    const f = await fixture();
    if (f.endpoint.directory) await mkdir(f.endpoint.directory, { mode: 0o700 });
    const logPath = join(f.agentDir, 'logs', 'voice.log');
    await mkdir(dirname(logPath), { mode: 0o700 });
    await writeFile(logPath, 'old log\n', { mode: 0o600 });
    const cli = join(f.agentDir, 'fixture-cli.cjs');
    await writeFile(cli, `
      const { writeSync } = require('node:fs');
      const server = require('node:net').createServer(socket => {
        socket.on('error', () => {});
        socket.setEncoding('utf8');
        let received = '';
        socket.on('data', chunk => {
          received += chunk;
          if (received.startsWith(${JSON.stringify(HELLO)})) {
            received = received.slice(${HELLO.length});
            socket.write(${JSON.stringify(JSON.stringify({ type: 'hello', protocol: 1, build: VOICE_BUILD }) + '\n' + JSON.stringify({ type: 'status', status: INITIAL }) + '\n')});
          }
          if (received.includes('"type":"shutdown"')) {
            server.close();
            socket.end();
          }
        });
      });
      writeSync(1, process.argv.slice(2).join(' ') + '\\n');
      writeSync(2, process.env.FELAN_AGENT_DIR + '\\n');
      server.listen(${JSON.stringify(f.endpoint.path)});
      setTimeout(() => process.exit(0), 10_000).unref();
    `);
    vi.stubEnv('FELAN_CLI', cli);
    const client = await ensureVoiceEngine({ agentDir: f.agentDir });
    cleanup.push(() => client.close());
    expect(client.status()).toEqual(INITIAL);
    expect(await readFile(logPath, 'utf8')).toBe(`old log\nvoice --background\n${f.agentDir}\n`);
    client.dispatch({ type: 'shutdown' });
    await vi.waitFor(async () => {
      const stillRunning = await connectVoiceControl({ agentDir: f.agentDir, timeoutMs: 3_000 });
      await stillRunning?.close();
      expect(stillRunning).toBeUndefined();
    }, { timeout: 5_000 });
  }, 15_000);

  it('reports the log path if startup times out', async () => {
    const f = await fixture();
    const launch = vi.fn<(command: string, args: string[], logPath: string) => void>();
    await expect(ensureVoiceEngine({ agentDir: f.agentDir, spawn: launch, timeoutMs: 50 }))
      .rejects.toThrow(`Voice engine did not become ready within 50 ms. See ${join(f.agentDir, 'logs', 'voice.log')}.`);
    expect(launch).toHaveBeenCalledOnce();
    expect(launch.mock.calls[0]?.[1]).toEqual([expect.stringMatching(/[/\\]cli\.js$/), 'voice', '--background']);
  });
});

import { unlinkSync } from 'node:fs';
import { createConnection, createServer, type Socket } from 'node:net';
import { encodeVoiceFrame, engineGreeting, engineHello, legacyFeatures, levelFrame, mismatchFrame, parseClientHello, parseCommandFrame,
  sharedFeatures, statusFrame, VOICE_FEATURES, VOICE_PROTOCOLS, type VoiceFeature } from '@felan-ai/voice-protocol';
import { VOICE_APP_VERSION } from '../version.js';
import type { VoiceCommand, VoiceEngineHandle, VoiceLevel, VoiceStatus } from '../contracts.js';
import { checkVoiceDirectory, hasErrorCode, isMissingListener, voiceEndpoint, voiceSocketStat } from './endpoint.js';
import { claimUnixListener, VoiceAlreadyRunningError } from './ownership.js';
import { HANDSHAKE_TIMEOUT_MS, receiveVoiceFrames, sendVoiceFrame, VOICE_BUILD } from './protocol.js';

const MAX_CONNECTIONS = 64;
const MAX_PENDING_COMMANDS = 32;

function hasListener(path: string): Promise<boolean> {
  return new Promise((resolve, reject) => {
    const socket = createConnection(path);
    const timer = setTimeout(() => {
      reject(new Error('Timed out checking the existing voice control listener.'));
      socket.destroy();
    }, HANDSHAKE_TIMEOUT_MS);
    socket.once('connect', () => { resolve(true); socket.destroy(); });
    socket.once('error', error => { if (isMissingListener(error)) resolve(false); else reject(error); });
    socket.once('close', () => clearTimeout(timer));
  });
}

async function removeStaleSocket(path: string): Promise<void> {
  const before = voiceSocketStat(path);
  if (!before) return;
  if (await hasListener(path)) throw new VoiceAlreadyRunningError();
  const current = voiceSocketStat(path);
  if (!current) return;
  if (current.dev !== before.dev || current.ino !== before.ino) throw new Error('Voice control socket changed during recovery.');
  unlinkSync(path);
}

export interface VoiceControlServer {
  close(): Promise<void>;
  clients(): number;
  onClients(listener: (count: number) => void): () => void;
}

export async function serveVoiceControl(engine: VoiceEngineHandle, options: { agentDir: string; build?: string; ready?: Promise<void> }): Promise<VoiceControlServer> {
  const build = options.build ?? VOICE_BUILD;
  const greeting = engineGreeting(build);
  const greetingFrame = encodeVoiceFrame(greeting);
  const hello = encodeVoiceFrame(engineHello({ version: VOICE_APP_VERSION, build, features: VOICE_FEATURES }));
  const { path, directory } = voiceEndpoint(options.agentDir);
  if (directory) checkVoiceDirectory(directory, true);
  const release = directory ? claimUnixListener(directory) : undefined;
  const sockets = new Set<Socket>();
  const ready = new Map<Socket, readonly VoiceFeature[]>();
  const focusedSockets = new Set<Socket>();
  const listeners = new Set<(count: number) => void>();
  let unsubscribe: readonly (() => void)[] = [];
  let closing: Promise<void> | undefined;
  const server = createServer(accept);

  function notify(): void {
    for (const listener of [...listeners]) {
      try { listener(ready.size); } catch { /* Observers must not take down the listener. */ }
    }
  }

  function setWindowFocus(socket: Socket, focused: boolean): void {
    const wasFocused = focusedSockets.size > 0;
    if (focused) focusedSockets.add(socket);
    else focusedSockets.delete(socket);
    const anyFocused = focusedSockets.size > 0;
    if (wasFocused !== anyFocused) engine.dispatch({ type: 'window', focused: anyFocused });
  }

  function accept(socket: Socket): void {
    socket.on('error', () => socket.destroy());
    if (closing || sockets.size >= MAX_CONNECTIONS) { socket.destroy(); return; }
    sockets.add(socket);
    let keyDown = false;
    let mismatched = false;
    let handshaking: readonly VoiceFeature[] | undefined;
    const pending: VoiceCommand[] = [];
    const timer = setTimeout(() => socket.destroy(), HANDSHAKE_TIMEOUT_MS);
    socket.once('close', () => {
      sockets.delete(socket);
      clearTimeout(timer);
      if (keyDown) engine.dispatch({ type: 'key', action: 'up' });
      setWindowFocus(socket, false);
      if (ready.delete(socket)) notify();
    });
    function dispatch(command: VoiceCommand): void {
      if (command.type === 'window') { setWindowFocus(socket, command.focused); return; }
      if (command.type === 'key' && command.action !== 'tap') keyDown = command.action === 'down';
      engine.dispatch(command);
    }
    sendVoiceFrame(socket, greetingFrame);
    receiveVoiceFrames(socket, frame => {
      if (mismatched) return;
      let features = ready.get(socket);
      if (!features) {
        if (handshaking) {
          const command = parseCommandFrame(frame, handshaking);
          if (!command || pending.length >= MAX_PENDING_COMMANDS) throw new Error('Invalid or excessive pending voice control commands.');
          pending.push(command);
          return;
        }
        const client = parseClientHello(frame);
        if (!client) throw new Error('Expected voice control hello.');
        if ('unsupported' in client) {
          mismatched = true;
          clearTimeout(timer);
          sendVoiceFrame(socket, encodeVoiceFrame(mismatchFrame(VOICE_PROTOCOLS)));
          socket.end(() => socket.destroy());
          return;
        }
        features = client.protocol === 1 ? legacyFeatures(greeting.build) : sharedFeatures(VOICE_FEATURES, client.features);
        if (client.protocol === 2) sendVoiceFrame(socket, hello);
        const shared = features;
        const complete = () => {
          if (closing || socket.destroyed) return;
          sendVoiceFrame(socket, encodeVoiceFrame(statusFrame(engine.status(), shared)));
          clearTimeout(timer);
          ready.set(socket, shared);
          notify();
          for (const command of pending.splice(0)) dispatch(command);
        };
        if (options.ready) {
          handshaking = shared;
          void options.ready.then(complete).catch(() => socket.destroy());
        } else complete();
        return;
      }
      const command = parseCommandFrame(frame, features);
      // Unknown or malformed commands are protocol violations, not engine input.
      if (!command) throw new Error('Invalid voice control command.');
      dispatch(command);
    });
  }

  function broadcast(status: VoiceStatus): void {
    if (!ready.size) return;
    const frames = new Map<string, Uint8Array>();
    try {
      for (const [socket, features] of ready) {
        const key = features.join(',');
        let frame = frames.get(key);
        if (!frame) { frame = encodeVoiceFrame(statusFrame(status, features)); frames.set(key, frame); }
        sendVoiceFrame(socket, frame);
      }
    } catch { for (const socket of ready.keys()) socket.destroy(); }
  }

  function broadcastLevel(level: VoiceLevel): void {
    const frame = encodeVoiceFrame(levelFrame(level));
    for (const [socket, features] of ready) if (features.includes('levels')) sendVoiceFrame(socket, frame);
  }

  function close(): Promise<void> {
    return closing ??= new Promise<void>((resolve, reject) => {
      for (const socket of sockets) socket.destroy();
      if (server.listening) server.close(error => { if (error) reject(error); else resolve(); });
      else resolve();
    }).finally(() => {
      listeners.clear();
      try { for (const dispose of unsubscribe) dispose(); } finally { release?.(); }
    });
  }

  try {
    if (directory) await removeStaleSocket(path);
    await new Promise<void>((resolve, reject) => {
      server.once('error', reject);
      server.listen({ path, exclusive: true }, () => { server.off('error', reject); resolve(); });
    });
    server.on('error', () => { void close().catch(() => {}); });
    unsubscribe = [engine.onStatus(broadcast), engine.onLevel(broadcastLevel)];
  } catch (error) {
    await close();
    if (hasErrorCode(error, 'EADDRINUSE') || (!directory && hasErrorCode(error, 'EACCES') && await hasListener(path))) {
      throw new VoiceAlreadyRunningError();
    }
    throw error;
  }

  return {
    close,
    clients: () => ready.size,
    onClients(listener) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
}

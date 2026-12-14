import { unlinkSync } from 'node:fs';
import { createConnection, createServer, type Socket } from 'node:net';
import type { VoiceEngineHandle, VoiceStatus } from '../contracts.js';
import { checkVoiceDirectory, hasErrorCode, isMissingListener, voiceEndpoint, voiceSocketStat } from './endpoint.js';
import { claimUnixListener, VoiceAlreadyRunningError } from './ownership.js';
import { engineHello, HANDSHAKE_TIMEOUT_MS, readCommand, readHello, receiveVoiceFrames, sendVoiceFrame, statusFrame, VOICE_BUILD } from './protocol.js';

const MAX_CONNECTIONS = 64;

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

export async function serveVoiceControl(engine: VoiceEngineHandle, options: { agentDir: string; build?: string }): Promise<VoiceControlServer> {
  const hello = engineHello(options.build ?? VOICE_BUILD);
  const { path, directory } = voiceEndpoint(options.agentDir);
  if (directory) checkVoiceDirectory(directory, true);
  const release = directory ? claimUnixListener(directory) : undefined;
  const sockets = new Set<Socket>();
  const ready = new Set<Socket>();
  const focusedSockets = new Set<Socket>();
  const listeners = new Set<(count: number) => void>();
  let unsubscribe: (() => void) | undefined;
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
    const timer = setTimeout(() => socket.destroy(), HANDSHAKE_TIMEOUT_MS);
    socket.once('close', () => {
      sockets.delete(socket);
      clearTimeout(timer);
      if (keyDown) engine.dispatch({ type: 'key', action: 'up' });
      setWindowFocus(socket, false);
      if (ready.delete(socket)) notify();
    });
    sendVoiceFrame(socket, hello);
    receiveVoiceFrames(socket, frame => {
      if (!ready.has(socket)) {
        if (!readHello(frame)) throw new Error('Expected voice control hello (protocol 1).');
        sendVoiceFrame(socket, statusFrame(engine.status()));
        clearTimeout(timer);
        ready.add(socket);
        notify();
        return;
      }
      const command = readCommand(frame);
      // Unknown or malformed commands are protocol violations, not engine input.
      if (!command) throw new Error('Invalid voice control command.');
      if (command.type === 'window') {
        setWindowFocus(socket, command.focused);
        return;
      }
      if (command.type === 'key' && command.action !== 'tap') keyDown = command.action === 'down';
      engine.dispatch(command);
    });
  }

  function broadcast(status: VoiceStatus): void {
    if (!ready.size) return;
    let frame: Buffer;
    try { frame = statusFrame(status); }
    catch { for (const socket of ready) socket.destroy(); return; }
    for (const socket of ready) sendVoiceFrame(socket, frame);
  }

  function close(): Promise<void> {
    return closing ??= new Promise<void>((resolve, reject) => {
      for (const socket of sockets) socket.destroy();
      if (server.listening) server.close(error => { if (error) reject(error); else resolve(); });
      else resolve();
    }).finally(() => {
      listeners.clear();
      try { unsubscribe?.(); } finally { release?.(); }
    });
  }

  try {
    if (directory) await removeStaleSocket(path);
    await new Promise<void>((resolve, reject) => {
      server.once('error', reject);
      server.listen({ path, exclusive: true }, () => { server.off('error', reject); resolve(); });
    });
    server.on('error', () => { void close().catch(() => {}); });
    unsubscribe = engine.onStatus(broadcast);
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

import { createConnection } from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';
import type { VoiceEngineHandle, VoiceStatus } from '../contracts.js';
import { checkVoiceDirectory, isMissingListener, voiceEndpoint, voiceSocketStat } from './endpoint.js';
import { commandFrame, HANDSHAKE_TIMEOUT_MS, HELLO, readHello, readStatus, receiveVoiceFrames, sendVoiceFrame, supportsWindowCommands, VOICE_BUILD } from './protocol.js';

const STALE_SHUTDOWN_MS = 5_000;

export interface RemoteVoiceEngine extends VoiceEngineHandle {
  /** Settles when the engine goes away without this handle closing it, after a final `off` status. */
  readonly lost: Promise<void>;
  /** Undefined for engines that predate build reporting. */
  readonly build: string | undefined;
}

/**
 * Connects to this user's engine. An idle engine from another build is shut down and reported as absent, so callers
 * start a current one; an engine from another build that is in a call is kept until the call ends.
 */
export async function connectVoiceControl(options: { agentDir: string; timeoutMs?: number }): Promise<RemoteVoiceEngine | undefined> {
  const engine = await connectEngine(options);
  if (!engine || engine.build === VOICE_BUILD || engine.status().phase !== 'off') return engine;
  engine.dispatch({ type: 'shutdown' });
  await Promise.race([engine.lost, delay(STALE_SHUTDOWN_MS)]);
  await engine.close();
  const deadline = performance.now() + STALE_SHUTDOWN_MS;
  while (await listening(options.agentDir)) {
    if (performance.now() >= deadline) throw new Error('A voice engine from another Felan build did not stop.');
    await delay(50);
  }
  return undefined;
}

function listening(agentDir: string): Promise<boolean> {
  const { path, directory } = voiceEndpoint(agentDir);
  if (directory && !voiceSocketStat(path)) return Promise.resolve(false);
  return new Promise(resolve => {
    const socket = createConnection(path);
    socket.setTimeout(1_000, () => { resolve(true); socket.destroy(); });
    socket.once('connect', () => { resolve(true); socket.destroy(); });
    socket.once('error', error => resolve(!isMissingListener(error)));
  });
}

async function connectEngine(options: { agentDir: string; timeoutMs?: number }): Promise<RemoteVoiceEngine | undefined> {
  const { path, directory } = voiceEndpoint(options.agentDir);
  if (directory && (!checkVoiceDirectory(directory, false) || !voiceSocketStat(path))) return undefined;

  return new Promise((resolve, reject) => {
    let connected = false;
    let hello: { build?: string } | undefined;
    let current: VoiceStatus | undefined;
    let closing = false;
    let markLost!: () => void;
    const lost = new Promise<void>(done => { markLost = done; });
    const listeners = new Set<(status: VoiceStatus) => void>();
    const publish = (status: VoiceStatus) => {
      current = status;
      for (const listener of [...listeners]) {
        try { listener(status); } catch { /* Observers must not take down the connection. */ }
      }
    };
    const socket = createConnection(path);
    const timeoutMs = options.timeoutMs ?? HANDSHAKE_TIMEOUT_MS;
    const timer = setTimeout(() => socket.destroy(new Error(`Voice control handshake timed out after ${timeoutMs} ms.`)), timeoutMs);
    const disconnected = new Promise<void>(done => socket.once('close', () => {
      clearTimeout(timer);
      if (current && !closing) {
        publish({ ...current, phase: 'off', mode: 'idle', micMuted: true, error: 'The voice engine stopped.' });
        markLost();
      }
      listeners.clear();
      if (!current) reject(new Error('Voice control disconnected before the initial status.'));
      done();
    }));

    socket.once('connect', () => { connected = true; sendVoiceFrame(socket, HELLO); });
    socket.on('error', error => {
      if (current) return;
      if (!connected && isMissingListener(error)) resolve(undefined);
      else reject(error);
    });

    receiveVoiceFrames(socket, frame => {
      if (!hello) {
        hello = readHello(frame);
        if (!hello) throw new Error('Expected voice control hello (protocol 1).');
        return;
      }
      const status = readStatus(frame);
      if (!status) throw new Error('Invalid voice control status.');
      if (!current) {
        current = status;
        clearTimeout(timer);
        const windowCommands = supportsWindowCommands(hello.build);
        resolve({
          lost,
          build: hello.build,
          status: () => current!,
          onStatus(listener) {
            if (!socket.destroyed) listeners.add(listener);
            return () => { listeners.delete(listener); };
          },
          dispatch(command) {
            if (!windowCommands && (command.type === 'window' || command.type === 'key' && command.action === 'cancel')) return;
            if (!socket.destroyed) sendVoiceFrame(socket, commandFrame(command));
          },
          close() { closing = true; socket.destroy(); return disconnected; },
        });
      } else publish(status);
    });
  });
}

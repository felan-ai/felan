import { createConnection } from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';
import { clientHello, commandFrame, encodeVoiceFrame, legacyClientHello, legacyFeatures, parseEngineGreeting, parseEngineHello,
  parseLevelFrame, parseStatusFrame, sharedFeatures, VOICE_FEATURES, type VoiceFeature } from '@felan-ai/voice-protocol';
import type { VoiceEngineHandle, VoiceLevel, VoiceStatus } from '../contracts.js';
import { checkVoiceDirectory, hasErrorCode, isMissingListener, voiceEndpoint, voiceSocketStat } from '../runtime/endpoint.js';
import { HANDSHAKE_TIMEOUT_MS, receiveVoiceFrames, sendVoiceFrame, VOICE_BUILD } from '../runtime/protocol.js';

export { ensureVoiceApp, voiceLogPath, type EnsureVoiceAppOptions } from './ensure.js';
export { terminateVoiceApp } from './lifecycle.js';
export { VOICE_BUILD } from '../version.js';
export type { VoiceEngineHandle, VoiceCaption, VoiceChoices, VoiceCommand, VoiceKeyAction, VoiceLanguage, VoiceLevel, VoiceSessionState,
  VoiceSessionSummary, VoiceSettings, VoiceSettingsUpdate, VoiceStatus, VoiceUpdateDelivery } from '../contracts.js';
export { PENDING_UPDATES_NOTICE, voiceKeyLabel } from '../contracts.js';
export { defaultVoiceKey, configuredVoiceKey, resolveVoiceSettings, voiceSettingsFromConfig } from '../runtime/settings.js';
export { voiceChoices, voiceLanguageLabel } from '../engine/settings.js';
export { stripVoiceRequest } from '../sessions/voice-request.js';

const STALE_SHUTDOWN_MS = 5_000;
const RETRY_LEGACY = Symbol('legacy voice engine');

interface VoiceConnection {
  readonly protocol: 1 | 2;
  readonly version: string | undefined;
  readonly build: string | undefined;
  /** An older engine lacks `mute` and `levels`. Dispatching `mute` to it throws. */
  readonly features: readonly VoiceFeature[];
}

export interface RemoteVoiceEngine extends VoiceEngineHandle, VoiceConnection {
  /** Settles when the engine goes away without this handle closing it, after a final `off` status. */
  readonly lost: Promise<void>;
}

/**
 * Connects to this user's engine. Reports an idle engine as absent after shutting it down if it uses protocol 1,
 * is an older version, or is a different build of the same version. Keeps active calls and newer versions.
 * Set replaceStale to false for inspection and explicit lifecycle commands.
 */
export async function connectVoiceApp(options: { agentDir: string; timeoutMs?: number; replaceStale?: boolean }): Promise<RemoteVoiceEngine | undefined> {
  let connection = await connectEngine(options);
  // Engines from builds before protocol 2 need this fallback. The next release deletes it.
  if (connection === RETRY_LEGACY) connection = await connectEngine(options, true);
  if (connection === RETRY_LEGACY) throw new Error('Voice control legacy handshake failed.');
  const engine = connection;
  if (!engine || options.replaceStale === false || engine.status().phase !== 'off' || !isStaleVoiceBuild(engine)) return engine;
  engine.dispatch({ type: 'shutdown' });
  let timer: ReturnType<typeof setTimeout> | undefined;
  try { await Promise.race([engine.lost, new Promise<void>(resolve => { timer = setTimeout(resolve, STALE_SHUTDOWN_MS); })]); }
  finally { clearTimeout(timer); }
  await engine.close();
  const deadline = performance.now() + STALE_SHUTDOWN_MS;
  while (await isVoiceAppListening(options.agentDir)) {
    if (performance.now() >= deadline) throw new Error('A voice engine from another Felan build did not stop.');
    await delay(50);
  }
  return undefined;
}

function isStaleVoiceBuild(engine: VoiceConnection): boolean {
  if (engine.protocol === 1) return true;
  const build = /^(.+)\+(-?\d+)$/u;
  const installed = build.exec(VOICE_BUILD), running = build.exec(engine.build ?? '');
  if (!installed || !running || running[0] !== engine.build) return false;
  const order = compareVersions(installed[1]!, running[1]!);
  return order === 1 || order === 0 && installed[2] !== running[2];
}

function compareVersions(candidate: string, current: string): -1 | 0 | 1 | undefined {
  const semver = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([\da-zA-Z-]+(?:\.[\da-zA-Z-]+)*))?(?:\+[\da-zA-Z-]+(?:\.[\da-zA-Z-]+)*)?$/u;
  const next = semver.exec(candidate), previous = semver.exec(current);
  if (!next || next[0] !== candidate || !previous || previous[0] !== current) return undefined;
  const nextPre = next[4]?.split('.') ?? [], previousPre = previous[4]?.split('.') ?? [];
  if ([...nextPre, ...previousPre].some(part => /^0\d+$/u.test(part))) return undefined;
  for (let index = 1; index <= 3; index++) {
    if (next[index] !== previous[index]) return BigInt(next[index]!) > BigInt(previous[index]!) ? 1 : -1;
  }
  if (!nextPre.length || !previousPre.length) return nextPre.length === previousPre.length ? 0 : nextPre.length ? -1 : 1;
  for (let index = 0; index < nextPre.length; index++) {
    const left = nextPre[index]!, right = previousPre[index];
    if (right === undefined) return 1;
    if (left === right) continue;
    const leftNumeric = /^\d+$/u.test(left), rightNumeric = /^\d+$/u.test(right);
    if (leftNumeric && rightNumeric) return BigInt(left) > BigInt(right) ? 1 : -1;
    if (leftNumeric !== rightNumeric) return leftNumeric ? -1 : 1;
    return left > right ? 1 : -1;
  }
  return nextPre.length === previousPre.length ? 0 : -1;
}

export function isVoiceAppListening(agentDir: string): Promise<boolean> {
  const { path, directory } = voiceEndpoint(agentDir);
  if (directory && (!checkVoiceDirectory(directory, false) || !voiceSocketStat(path))) return Promise.resolve(false);
  return new Promise(resolve => {
    const socket = createConnection(path);
    socket.setTimeout(1_000, () => { resolve(true); socket.destroy(); });
    socket.once('connect', () => { resolve(true); socket.destroy(); });
    socket.once('error', error => resolve(!isMissingListener(error)));
  });
}

export class VoiceProtocolMismatchError extends Error {
  constructor(readonly supported: readonly number[]) {
    super(`The running Felan Voice speaks protocol ${supported.join(', ') || 'unknown'}. Run felan voice restart.`);
  }
}

async function connectEngine(options: { agentDir: string; timeoutMs?: number }, legacy = false): Promise<RemoteVoiceEngine | typeof RETRY_LEGACY | undefined> {
  const { path, directory } = voiceEndpoint(options.agentDir);
  if (directory && (!checkVoiceDirectory(directory, false) || !voiceSocketStat(path))) return undefined;

  return new Promise((resolve, reject) => {
    let connected = false;
    let greeting: ReturnType<typeof parseEngineGreeting>;
    let connection: VoiceConnection | undefined;
    let failure: Error | undefined;
    let current: VoiceStatus | undefined;
    let closing = false;
    let markLost!: () => void;
    const lost = new Promise<void>(done => { markLost = done; });
    const listeners = new Set<(status: VoiceStatus) => void>();
    const levelListeners = new Set<(level: VoiceLevel) => void>();
    const notify = <T>(observers: ReadonlySet<(value: T) => void>, value: T) => {
      for (const observer of [...observers]) {
        try { observer(value); } catch { /* Observers must not take down the connection. */ }
      }
    };
    const publish = (status: VoiceStatus) => {
      current = status;
      notify(listeners, status);
    };
    const socket = createConnection(path);
    const timeoutMs = options.timeoutMs ?? HANDSHAKE_TIMEOUT_MS;
    const timer = setTimeout(() => socket.destroy(new Error(`Voice control handshake timed out after ${timeoutMs} ms.`)), timeoutMs);
    const disconnected = new Promise<void>(done => socket.once('close', () => {
      clearTimeout(timer);
      if (current && !closing) {
        notify(levelListeners, { input: 0, output: 0 });
        publish({ ...current, phase: 'off', mode: 'idle', micMuted: true, error: 'The voice engine stopped.' });
        markLost();
      }
      listeners.clear();
      levelListeners.clear();
      if (!current) {
        if (!legacy && greeting && !connection && (!failure || hasErrorCode(failure, 'ECONNRESET'))) resolve(RETRY_LEGACY);
        else if (!connected && failure && isMissingListener(failure)) resolve(undefined);
        else reject(failure ?? new Error('Voice control disconnected before the initial status.'));
      }
      done();
    }));

    socket.once('connect', () => { connected = true; });
    socket.on('error', error => { failure = error; });

    receiveVoiceFrames(socket, frame => {
      if (!greeting) {
        greeting = parseEngineGreeting(frame);
        if (!greeting) throw new Error('Expected voice control greeting.');
        sendVoiceFrame(socket, encodeVoiceFrame(legacy ? legacyClientHello() : clientHello(VOICE_FEATURES)));
        if (legacy) connection = { protocol: 1, version: undefined, build: greeting.build, features: legacyFeatures(greeting.build) };
        return;
      }
      if (!connection) {
        const hello = parseEngineHello(frame);
        if (!hello) throw new Error('Expected voice control engine hello (protocol 2).');
        if ('mismatch' in hello) {
          socket.destroy(new VoiceProtocolMismatchError(hello.supported));
          return;
        }
        connection = { ...hello, features: sharedFeatures(VOICE_FEATURES, hello.features) };
        return;
      }
      const { protocol, version, build, features } = connection;
      const level = current && features.includes('levels') ? parseLevelFrame(frame) : undefined;
      if (level) { notify(levelListeners, level); return; }
      const status = parseStatusFrame(frame, features);
      if (!status) throw new Error('Invalid voice control status.');
      if (!current) {
        current = status;
        clearTimeout(timer);
        resolve({
          lost,
          protocol, version, build, features,
          status: () => current!,
          onStatus(listener) {
            if (!socket.destroyed) listeners.add(listener);
            return () => { listeners.delete(listener); };
          },
          onLevel(listener) {
            if (!socket.destroyed) levelListeners.add(listener);
            return () => { levelListeners.delete(listener); };
          },
          dispatch(command) {
            if (!features.includes('window') && (command.type === 'window' || protocol === 1 && command.type === 'key' && command.action === 'cancel')) return;
            if (!socket.destroyed) sendVoiceFrame(socket, encodeVoiceFrame(commandFrame(command, features)));
          },
          close() { closing = true; socket.end(() => socket.destroy()); return disconnected; },
        });
      } else publish(status);
    });
  });
}

import { setTimeout as delay } from 'node:timers/promises';
import { accepted, createDaemonClient } from '../acp/daemon-session.js';
import { clientConfigurationRoot, getClientAgentDir } from '../client-application.js';
import type { SessionClient } from '../client/client.js';
import { uiText } from '../client/ui.js';
import { createAudioPeer } from './audio.js';
import { createVoiceBroker } from './broker.js';
import { voiceSettingsFromConfig, type VoiceEngineHandle, type VoiceSettingsUpdate } from './contracts.js';
import { applyVoiceSettingsUpdate, resolveVoiceSettings } from './settings.js';
import { connectVoiceControl, serveVoiceControl, VoiceAlreadyRunningError, type RemoteVoiceEngine, type VoiceControlServer } from './control/index.js';
import { createVoiceEngine } from './engine/index.js';
import { createVoiceKeys } from './keys.js';
import { createVoiceSessions, VOICE_INTERACTION_KINDS } from './sessions/index.js';

const IDLE_TIMEOUT = 5 * 60_000;
const STARTUP_TIMEOUT = 10_000;
const SIGNALS = ['SIGINT', 'SIGTERM'] as const;

export interface RunVoiceOptions {
  readonly agentDir?: string;
  readonly daemonRuntime?: string;
  readonly background?: boolean;
  readonly call?: boolean;
  readonly focus?: string;
  readonly writeError?: (line: string) => void;
  readonly signalSource?: {
    on(signal: typeof SIGNALS[number], listener: () => void): unknown;
    off(signal: typeof SIGNALS[number], listener: () => void): unknown;
  };
}

export async function runVoice(options: RunVoiceOptions): Promise<number> {
  const agentDir = options.agentDir ?? getClientAgentDir();
  const daemonTarget = { agentDir, ...(options.daemonRuntime ? { daemonRuntime: options.daemonRuntime } : {}) };
  const controlTarget = { agentDir: clientConfigurationRoot(daemonTarget) };
  const signalSource = options.signalSource ?? process;
  const writeError = options.writeError ?? (line => process.stderr.write(`${line}\n`));
  const log = (line: string) => writeError(uiText(line).replace(/\s+/gu, ' ').trim());
  const lifetime = new AbortController();
  const { signal } = lifetime;
  let client: SessionClient | undefined;
  let engine: VoiceEngineHandle | undefined;
  let remote: RemoteVoiceEngine | undefined;
  let control: VoiceControlServer | undefined;

  const closeClient = () => {
    const daemon = client;
    client = undefined;
    daemon?.close();
  };
  const stop = () => {
    lifetime.abort();
    if (!engine) closeClient();
  };
  for (const name of SIGNALS) signalSource.on(name, stop);

  try {
    try {
      const daemon = client = await createDaemonClient(daemonTarget, 'headless', [...VOICE_INTERACTION_KINDS]);
      signal.throwIfAborted();
      const startupError = (error: unknown): never => { signal.throwIfAborted(); throw error; };
      await daemon.connect().catch(startupError);
      signal.throwIfAborted();
      if (!daemon.capabilities?.operations.includes('host.voice.connect')) {
        log('This Felan daemon has no voice support. Update Felan.');
        return 1;
      }
      const voiceModels = async () => accepted(await daemon.request('host.voice.models', {})).models;
      const loadSettings = async () => {
        const config = accepted(await daemon.request('config.get', { scope: 'global' })).values.voice;
        return voiceSettingsFromConfig(config) ?? resolveVoiceSettings(config, await voiceModels());
      };
      const saveSettings = async (update: VoiceSettingsUpdate) => {
        const config = accepted(await daemon.request('config.get', { scope: 'global' })).values.voice;
        const voice = applyVoiceSettingsUpdate(config, await voiceModels(), update);
        accepted(await daemon.request('config.set', { scope: 'global', values: { voice } }));
      };
      let settings;
      try { settings = await loadSettings(); } catch (error) {
        signal.throwIfAborted();
        log(error instanceof Error ? error.message : String(error));
        return 1;
      }
      signal.throwIfAborted();

      engine = remote = await connectVoiceControl(controlTarget);
      signal.throwIfAborted();
      if (!engine) {
        const sessions = createVoiceSessions({ client: daemon });
        const local = engine = createVoiceEngine({ settings, loadSettings, voiceModels, saveSettings, sessions, broker: createVoiceBroker(daemon),
          createPeer: createAudioPeer, keys: createVoiceKeys, ...(options.background ? { log } : {}) });
        try {
          control = await serveVoiceControl({ ...local, dispatch(command) {
            if (command.type === 'shutdown') stop();
            else if (!signal.aborted) local.dispatch(command);
          } }, controlTarget);
        } catch (error) {
          if (!(error instanceof VoiceAlreadyRunningError)) throw error;
          await local.close();
          engine = undefined;
          engine = remote = await connectAfterRace(controlTarget.agentDir, signal);
          if (!engine) throw error;
        }
      }
      signal.throwIfAborted();
      if (!control) {
        if (options.background) return 0;
        closeClient();
      }
      const start = (handle: VoiceEngineHandle) => {
        if (options.focus !== undefined) handle.dispatch({ type: 'focus', session: options.focus });
        if (options.call) handle.dispatch({ type: 'call.start' });
      };
      if (control && options.background) {
        start(engine);
        await waitInBackground(engine, control, signal, log);
      } else {
        // Even the terminal that owns the engine must join the server's per-connection focus tracking.
        const handle = remote ??= await connectVoiceControl(controlTarget);
        signal.throwIfAborted();
        if (!handle) throw new Error('Could not connect to the voice control listener.');
        void handle.lost.then(() => {
          if (signal.aborted) return;
          log('The voice engine stopped.');
          stop();
        });
        const { runVoiceTerminal } = await import('./terminal/index.js');
        await runVoiceTerminal(handle, signal, () => start(handle), { agentDir: controlTarget.agentDir });
      }
      return 0;
    } finally {
      try {
        try { if (remote !== engine) await remote?.close(); }
        finally { await engine?.close(); }
      }
      finally {
        try { await control?.close(); }
        finally { closeClient(); }
      }
    }
  } catch (error) {
    if (signal.aborted && error === signal.reason) return 0;
    log(error instanceof Error ? error.message : String(error));
    return 1;
  } finally {
    for (const name of SIGNALS) signalSource.off(name, stop);
  }
}

async function connectAfterRace(agentDir: string, signal: AbortSignal): Promise<RemoteVoiceEngine | undefined> {
  const deadline = performance.now() + STARTUP_TIMEOUT;
  for (;;) {
    signal.throwIfAborted();
    const remaining = Math.ceil(deadline - performance.now());
    if (remaining <= 0) return undefined;
    const engine = await connectVoiceControl({ agentDir, timeoutMs: remaining });
    if (engine) return engine;
    await delay(Math.min(50, remaining), undefined, { signal }).catch(error => { signal.throwIfAborted(); throw error; });
  }
}

async function waitInBackground(engine: VoiceEngineHandle, control: VoiceControlServer, signal: AbortSignal,
  log: (line: string) => void): Promise<void> {
  let resolve!: () => void;
  const finished = new Promise<void>(done => { resolve = done; });
  let timer: ReturnType<typeof setTimeout> | undefined;
  let previousError: string | undefined;
  const check = () => {
    const status = engine.status();
    if (status.error && status.error !== previousError) log(status.error);
    previousError = status.error;
    if (status.phase === 'off' && control.clients() === 0) {
      timer ??= setTimeout(() => {
        timer = undefined;
        if (engine.status().phase === 'off' && control.clients() === 0) resolve();
      }, IDLE_TIMEOUT);
    } else { clearTimeout(timer); timer = undefined; }
  };
  const unsubscribe = engine.onStatus(check);
  const unsubscribeClients = control.onClients(check);
  signal.addEventListener('abort', resolve, { once: true });
  try {
    if (!signal.aborted) { check(); await finished; }
  } finally {
    unsubscribe();
    unsubscribeClients();
    signal.removeEventListener('abort', resolve);
    clearTimeout(timer);
  }
}

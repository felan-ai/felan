import type { OperationResult } from '@felan-ai/session-protocol';
import type { VoiceCommand, VoiceEngineHandle, VoiceLevel, VoiceSettingsUpdate, VoiceStatus } from '../contracts.js';
import { createVoiceEngine } from '../engine/index.js';
import { createAudioPeer } from '../media/audio.js';
import { createVoiceKeys } from '../media/keys.js';
import { createVoiceSessions, VOICE_INTERACTION_KINDS } from '../sessions/index.js';
import type { VoiceSessionClient } from '../sessions/client.js';
import { stripControls } from '../sessions/text.js';
import { accepted, createVoiceBroker, type VoiceRequest } from './broker.js';
import { serveVoiceControl, type VoiceControlServer } from './server.js';
import { applyVoiceSettingsUpdate, resolveVoiceSettings, voiceSettingsFromConfig } from './settings.js';
import { openVoiceSettingsStore } from './settings-store.js';

export { VOICE_INTERACTION_KINDS } from '../sessions/index.js';
export { VoiceAlreadyRunningError } from './ownership.js';

export interface VoiceDaemonClient extends VoiceSessionClient {
  connect(): Promise<unknown>;
  close(): void;
  readonly status: 'disconnected' | 'connecting' | 'ready' | 'incompatible' | 'blocked' | 'closed';
  readonly reconnection?: { readonly attempt: number; readonly retryAt: number } | undefined;
  readonly capabilities: Pick<OperationResult<'hello'>, 'operations'> | undefined;
  subscribe(listener: () => void): () => void;
  request: VoiceRequest;
}

export interface VoiceAppHost {
  /** The client must attach only. It must never launch the session daemon. */
  createSessionClient(interactionKinds: readonly string[]): VoiceDaemonClient | Promise<VoiceDaemonClient>;
  newRequestId(): string;
  readLegacySettings?(): Promise<unknown>;
}

export interface RunVoiceAppOptions {
  readonly agentDir: string;
  readonly host: VoiceAppHost;
  readonly log: (line: string) => void;
  readonly signal?: AbortSignal;
  readonly onReady?: () => void;
}

const WAITING = 'Waiting for the session daemon.';
const UNSUPPORTED = 'This Felan daemon has no voice support. Update Felan.';
const OFF: VoiceStatus = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [] };

export async function runVoiceApp(options: RunVoiceAppOptions): Promise<void> {
  const listeners = new Set<(status: VoiceStatus) => void>();
  const levelListeners = new Set<(level: VoiceLevel) => void>();
  const log = (line: string) => options.log(stripControls(line).replace(/[\p{Cc}\p{Cf}\s]+/gu, ' ').trim());
  let engine: VoiceEngineHandle | undefined;
  let server: VoiceControlServer | undefined;
  let store: Awaited<ReturnType<typeof openVoiceSettingsStore>>;
  let client: VoiceDaemonClient | undefined;
  let unsubscribe: (() => void) | undefined;
  let unsubscribeEngine: readonly (() => void)[] = [];
  let retry: ReturnType<typeof setTimeout> | undefined;
  let delay = 250;
  let connecting = false;
  let initializing = false;
  let initialized: Promise<void> | undefined;
  let ready = false;
  let stopped = false;
  let notice: string | undefined = WAITING;
  let focus: Extract<VoiceCommand, { type: 'focus' }> | undefined;
  let window: Extract<VoiceCommand, { type: 'window' }> | undefined;
  let finish!: () => void;
  let fail!: (error: unknown) => void;
  const finished = new Promise<void>((resolve, reject) => { finish = resolve; fail = reject; });
  let markReady!: () => void;
  const readiness = new Promise<void>(resolve => { markReady = resolve; });
  const stop = () => { stopped = true; finish(); };
  const status = () => ({ ...(engine?.status() ?? OFF), ...(notice ? { notice } : {}) });
  const publish = () => { for (const listener of listeners) listener(status()); };
  const supported = () => client?.status === 'ready' && client.capabilities?.operations.includes('host.voice.connect');
  const usable = () => {
    if (!supported()) throw new Error(client?.status === 'ready' ? UNSUPPORTED : WAITING);
    return client!;
  };
  const voiceModels = async () => accepted(await usable().request('host.voice.models', {})).models;
  const loadSettings = async () => {
    const config = store.read();
    const settings = voiceSettingsFromConfig(config) ?? resolveVoiceSettings(config, await voiceModels());
    notice = undefined;
    return settings;
  };
  const saveSettings = async (update: VoiceSettingsUpdate) => {
    const config = store.read();
    const voice = applyVoiceSettingsUpdate(config, await voiceModels(), update);
    await store.save(voice);
  };

  function dispatch(command: VoiceCommand): void {
    if (command.type === 'shutdown') { stop(); return; }
    if (stopped) return;
    if (command.type === 'focus') focus = command;
    if (command.type === 'window') window = command;
    if (!supported() && (command.type === 'call.start' || command.type === 'key' || command.type === 'settings')) return;
    engine?.dispatch(command);
  }

  function schedule(): void {
    if (stopped || retry || connecting || client?.reconnection || client?.status === 'connecting') return;
    retry = setTimeout(() => {
      retry = undefined;
      if (!client?.reconnection && client?.status !== 'connecting' && client?.status !== 'ready') void connect();
    }, delay);
    delay = Math.min(delay * 2, 5_000);
  }

  async function initialize(): Promise<void> {
    if (initializing || engine || stopped || !client) return;
    initializing = true;
    try {
      let settings;
      try { settings = await loadSettings(); }
      catch (error) {
        if (stopped) return;
        notice = stripControls(error instanceof Error ? error.message : String(error)).replace(/[\p{Cc}\p{Cf}\s]+/gu, ' ').trim();
        log(notice);
      }
      if (stopped || !supported()) return;
      const sessions = createVoiceSessions({ client, cwd: process.cwd() });
      engine = createVoiceEngine({ ...(settings ? { settings } : {}), loadSettings, voiceModels, saveSettings, sessions,
        broker: createVoiceBroker(client.request.bind(client), options.host.newRequestId.bind(options.host)),
        createPeer: createAudioPeer, ...(process.platform === 'darwin' ? { keys: createVoiceKeys } : {}), log,
        ...(server ? { frontEnds: { count: server.clients, onChange: server.onClients } } : {}) });
      unsubscribeEngine = [engine.onStatus(publish), engine.onLevel(level => { for (const listener of levelListeners) listener(level); })];
      if (focus) engine.dispatch(focus);
      if (window) engine.dispatch(window);
    } finally {
      initializing = false;
      publish();
      if (!stopped && supported() && !engine) void initialize();
    }
  }

  function changed(): void {
    if (stopped || !client) return;
    if (client.status === 'ready') {
      if (!ready) {
        ready = true;
        delay = 250;
        clearTimeout(retry);
        retry = undefined;
        notice = supported() ? undefined : UNSUPPORTED;
        if (supported()) initialized = initialize();
      }
    } else {
      if (ready) engine?.dispatch({ type: 'call.end' });
      ready = false;
      notice = WAITING;
      if (client.reconnection || client.status === 'connecting') { clearTimeout(retry); retry = undefined; }
      schedule();
    }
    publish();
  }

  async function connect(): Promise<void> {
    if (stopped || !client || connecting) return;
    connecting = true;
    try { await client.connect(); }
    catch { /* The listener remains available while the session daemon is absent. */ }
    finally { connecting = false; changed(); }
  }

  options.signal?.addEventListener('abort', stop, { once: true });
  try {
    if (options.signal?.aborted) return;
    const control: VoiceEngineHandle = {
      status, dispatch,
      onStatus(listener) { listeners.add(listener); return () => { listeners.delete(listener); }; },
      onLevel(listener) { levelListeners.add(listener); return () => { levelListeners.delete(listener); }; },
      close: async () => { stop(); },
    };
    server = await serveVoiceControl(control, { agentDir: options.agentDir, ready: readiness });
    if (stopped) return;
    store = await openVoiceSettingsStore({ agentDir: options.agentDir, log,
      ...(options.host.readLegacySettings ? { readLegacySettings: options.host.readLegacySettings.bind(options.host) } : {}) });
    if (stopped) return;
    client = await options.host.createSessionClient(VOICE_INTERACTION_KINDS);
    if (stopped) return;
    unsubscribe = client.subscribe(changed);
    // The launcher may send --call as soon as it sees readiness. Finish the first connection attempt before acknowledging it.
    void connect().then(async () => {
      await initialized;
      if (!stopped) { markReady(); options.onReady?.(); }
    }).catch(fail);
    await finished;
  } finally {
    stopped = true;
    options.signal?.removeEventListener('abort', stop);
    clearTimeout(retry);
    unsubscribe?.();
    for (const dispose of unsubscribeEngine) dispose();
    const closing = engine?.close();
    client?.close();
    try { await closing; }
    finally { await server?.close(); listeners.clear(); }
  }
}

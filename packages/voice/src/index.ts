import { READY_TIMEOUT_MS, spawnVoiceHelper, subscribe, type VoiceHelperProcess } from './helper-process.js';
import {
  MAX_DEVICE_ID_BYTES, MAX_MESSAGE_BYTES, PROTOCOL_VERSION, parseHelperEvent, withinBytes,
  type Command, type HelperEvent, type VoiceHelperDevices, type VoiceHelperLevel, type VoiceHelperState,
} from './protocol.js';

export { resolveVoiceHelperBinary, VoiceHelperUnavailableError } from './helper-process.js';
export { startVoiceKeyMonitor, type VoiceKeyMonitor } from './key-monitor.js';
export type { VoiceHelperDevice, VoiceHelperLevel, VoiceHelperState, VoiceKeyAction, VoiceKeyMonitorStatus } from './protocol.js';

const COMMAND_TIMEOUT_MS = 5_000;
const OFFER_TIMEOUT_MS = 15_000;
const CONNECT_TIMEOUT_MS = 15_000;

export interface VoiceHelper {
  listDevices(): Promise<VoiceHelperDevices>;
  createOffer(options?: { microphone?: string; speaker?: string; inputMuted?: boolean }): Promise<string>;
  applyAnswer(sdp: string): Promise<void>;
  setInputMuted(muted: boolean): void;
  setSpeakerSuppressed(suppressed: boolean): void;
  send(event: Readonly<Record<string, unknown>>): void;
  onEvent(listener: (event: unknown) => void): () => void;
  onState(listener: (state: VoiceHelperState) => void): () => void;
  onPlayback(listener: (active: boolean) => void): () => void;
  /** About 10 levels per second during a call. Silence is reported once, not repeated. */
  onLevel(listener: (level: VoiceHelperLevel) => void): () => void;
  stop(): Promise<void>;
  close(): Promise<void>;
}

export async function startVoiceHelper(options?: {
  binaryPath?: string;
  env?: NodeJS.ProcessEnv;
  onLog?: (line: string) => void;
}): Promise<VoiceHelper> {
  const env = { ...process.env, ...options?.env };
  const helper = new NativeVoiceHelper(options?.binaryPath, env, options?.onLog);
  try {
    await helper.waitUntilReady();
    return helper;
  } catch (error) {
    await helper.close().catch(() => undefined);
    throw error;
  }
}

interface PendingReply<T> {
  resolve: (value: T) => void;
  reject: (error: Error) => void;
}

interface ReplySlot<T> {
  name: string;
  pending?: PendingReply<T>;
}

function replySlot<T = undefined>(name: string): ReplySlot<T> {
  return { name };
}

class NativeVoiceHelper implements VoiceHelper {
  private readonly replies = {
    ready: replySlot('ready'),
    devices: replySlot<VoiceHelperDevices>('devices'),
    offer: replySlot<string>('offer'),
    connected: replySlot('connected'),
    stopped: replySlot('stopped'),
  };
  private readonly eventListeners = new Set<(event: unknown) => void>();
  private readonly stateListeners = new Set<(state: VoiceHelperState) => void>();
  private readonly playbackListeners = new Set<(active: boolean) => void>();
  private readonly levelListeners = new Set<(level: VoiceHelperLevel) => void>();
  private readonly process: VoiceHelperProcess;
  private ready = false;
  private state: VoiceHelperState | undefined;
  private failure: Error | undefined;
  private closing: Promise<void> | undefined;

  constructor(binaryPath: string | undefined, env: NodeJS.ProcessEnv, onLog?: (line: string) => void) {
    this.process = spawnVoiceHelper({
      args: [], binaryPath, env, parse: parseHelperEvent,
      receive: (event) => this.receive(event), abort: (error) => this.abort(error),
      ...(onLog ? { onLog } : {}),
    });
  }

  waitUntilReady(): Promise<void> {
    return this.request(this.replies.ready, READY_TIMEOUT_MS);
  }

  listDevices(): Promise<VoiceHelperDevices> {
    return this.request(this.replies.devices, COMMAND_TIMEOUT_MS, { type: 'list_devices' });
  }

  async createOffer({ microphone, speaker, inputMuted }: {
    microphone?: string; speaker?: string; inputMuted?: boolean;
  } = {}): Promise<string> {
    if ((microphone !== undefined && !withinBytes(microphone, MAX_DEVICE_ID_BYTES))
      || (speaker !== undefined && !withinBytes(speaker, MAX_DEVICE_ID_BYTES))) {
      throw new Error('Voice helper device IDs must be strings of at most 512 bytes');
    }
    return this.request(this.replies.offer, OFFER_TIMEOUT_MS, {
      type: 'start',
      ...(microphone !== undefined ? { microphone } : {}),
      ...(speaker !== undefined ? { speaker } : {}),
      ...(inputMuted !== undefined ? { input_muted: inputMuted } : {}),
    });
  }

  async applyAnswer(sdp: string): Promise<void> {
    if (!withinBytes(sdp, MAX_MESSAGE_BYTES)) throw new Error('Voice helper SDP must be a string of at most 64 KiB');
    if (this.failure) throw this.failure;
    if (this.state === 'failed' || this.state === 'closed') throw new Error(`Felan voice helper call ${this.state}`);
    await this.request(this.replies.connected, CONNECT_TIMEOUT_MS, { type: 'apply_answer', sdp });
  }

  setInputMuted(muted: boolean): void {
    this.write({ type: 'set_input_muted', muted });
  }

  setSpeakerSuppressed(suppressed: boolean): void {
    this.write({ type: 'set_speaker_suppressed', suppressed });
  }

  send(event: Readonly<Record<string, unknown>>): void {
    let message: string | undefined;
    try { message = JSON.stringify(event); } catch { throw new Error('Voice helper event is not serializable'); }
    if (!withinBytes(message, MAX_MESSAGE_BYTES) || !message.startsWith('{')) {
      throw new Error('Voice helper events must be JSON objects of at most 64 KiB');
    }
    this.write({ type: 'send_data', message });
  }

  onEvent(listener: (event: unknown) => void): () => void {
    return subscribe(this.eventListeners, listener);
  }

  onState(listener: (state: VoiceHelperState) => void): () => void {
    return subscribe(this.stateListeners, listener);
  }

  onPlayback(listener: (active: boolean) => void): () => void {
    return subscribe(this.playbackListeners, listener);
  }

  onLevel(listener: (level: VoiceHelperLevel) => void): () => void {
    return subscribe(this.levelListeners, listener);
  }

  async stop(): Promise<void> {
    if (!this.failure) await this.request(this.replies.stopped, COMMAND_TIMEOUT_MS, { type: 'stop' });
  }

  close(): Promise<void> {
    return this.terminate(new Error('Felan voice helper closed'), 'closed', true);
  }

  private request<T>(slot: ReplySlot<T>, milliseconds: number, command?: Command): Promise<T> {
    if (this.failure) return Promise.reject(this.failure);
    if (slot.pending) return Promise.reject(new Error(`Felan voice helper already awaiting ${slot.name}`));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.abort(new Error(`Felan voice helper did not report ${slot.name} within ${milliseconds} ms`));
      }, milliseconds);
      const cleanup = () => {
        clearTimeout(timer);
        delete slot.pending;
      };
      slot.pending = {
        resolve: (value) => { cleanup(); resolve(value); },
        reject: (error: Error) => { cleanup(); reject(error); },
      };
      if (command) {
        try { this.write(command); } catch (error) {
          cleanup();
          reject(error);
        }
      }
    });
  }

  private write(command: Command): void {
    if (this.failure) throw this.failure;
    this.process.write(command);
  }

  private receive(event: HelperEvent): void {
    if (!this.ready && event.type !== 'ready' && event.type !== 'error') {
      this.abort(new Error('Felan voice helper did not send ready first'));
      return;
    }
    switch (event.type) {
      case 'ready':
        if (this.ready) this.abort(new Error('Felan voice helper sent ready twice'));
        else if (event.version !== PROTOCOL_VERSION) {
          this.abort(new Error(`Unsupported Felan voice helper protocol version ${event.version}; expected ${PROTOCOL_VERSION}`));
        } else {
          this.ready = true;
          this.replies.ready.pending?.resolve(undefined);
        }
        break;
      case 'devices': this.replies.devices.pending?.resolve({ inputs: event.inputs, outputs: event.outputs }); break;
      case 'offer': this.replies.offer.pending?.resolve(event.sdp); break;
      case 'state':
        if (event.state === 'connected') this.replies.connected.pending?.resolve(undefined);
        if (event.state === 'failed' || event.state === 'closed') {
          this.replies.connected.pending?.reject(new Error(`Felan voice helper call ${event.state}`));
        }
        this.emitState(event.state);
        break;
      case 'data': for (const listener of this.eventListeners) listener(event.message); break;
      case 'playback': for (const listener of this.playbackListeners) listener(event.active); break;
      case 'level': for (const listener of this.levelListeners) listener({ input: event.input, output: event.output }); break;
      case 'error': this.rejectPending(new Error(event.message)); break;
      case 'stopped': this.replies.stopped.pending?.resolve(undefined); break;
    }
  }

  private emitState(state: VoiceHelperState): void {
    if (state === this.state) return;
    this.state = state;
    for (const listener of this.stateListeners) listener(state);
  }

  private rejectPending(error: Error): void {
    for (const slot of Object.values(this.replies)) slot.pending?.reject(error);
  }

  private abort(error: Error): void {
    void this.terminate(error, 'failed', false).catch(() => undefined);
  }

  private terminate(error: Error, state: VoiceHelperState, graceful: boolean): Promise<void> {
    if (this.closing) return this.closing;
    this.failure = error;
    this.closing = this.process.close(graceful);
    this.rejectPending(error);
    this.emitState(state);
    this.eventListeners.clear();
    this.stateListeners.clear();
    this.playbackListeners.clear();
    this.levelListeners.clear();
    return this.closing;
  }
}

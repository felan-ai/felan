import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { readLines } from './lines.js';
import {
  MAX_DEVICE_ID_BYTES, MAX_LINE_BYTES, MAX_MESSAGE_BYTES, PROTOCOL_VERSION, parseHelperEvent, withinBytes,
  type Command, type HelperEvent, type VoiceHelperDevices, type VoiceHelperState,
} from './protocol.js';

export type { VoiceHelperDevice, VoiceHelperState } from './protocol.js';

const READY_TIMEOUT_MS = 5_000;
const COMMAND_TIMEOUT_MS = 5_000;
const OFFER_TIMEOUT_MS = 15_000;
const CONNECT_TIMEOUT_MS = 15_000;
const SHUTDOWN_TIMEOUT_MS = 2_000;
const KILL_TIMEOUT_MS = 1_000;
const MAX_LOG_LINE_BYTES = 8 * 1024;

export class VoiceHelperUnavailableError extends Error {
  override name = 'VoiceHelperUnavailableError';
}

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
  stop(): Promise<void>;
  close(): Promise<void>;
}

function bundledBinary(platform: string, arch: string): string | undefined {
  if (!/^[a-z0-9]+$/u.test(platform) || !/^[a-z0-9]+$/u.test(arch)) return undefined;
  const filename = platform === 'win32' ? 'felan-voice-helper.exe' : 'felan-voice-helper';
  const path = join(import.meta.dirname, '..', 'bin', `${platform}-${arch}`, filename);
  return existsSync(path) ? path : undefined;
}

export function resolveVoiceHelperBinary(platform: string = process.platform, arch: string = process.arch): string | undefined {
  return process.env.FELAN_VOICE_HELPER || bundledBinary(platform, arch);
}

export async function startVoiceHelper(options?: {
  binaryPath?: string;
  env?: NodeJS.ProcessEnv;
  onLog?: (line: string) => void;
}): Promise<VoiceHelper> {
  const env = { ...process.env, ...options?.env };
  const binary = options?.binaryPath ?? (env.FELAN_VOICE_HELPER || bundledBinary(process.platform, process.arch));
  if (!binary) throw new VoiceHelperUnavailableError(`No Felan voice helper for ${process.platform}-${process.arch}`);

  const child = spawn(binary, [], { env, windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] });
  const helper = new NativeVoiceHelper(child, options?.onLog);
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

function subscribe<T>(listeners: Set<(value: T) => void>, listener: (value: T) => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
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
  private readonly exited: Promise<void>;
  private ready = false;
  private state: VoiceHelperState | undefined;
  private failure: Error | undefined;
  private closing: Promise<void> | undefined;

  constructor(private readonly child: ChildProcessWithoutNullStreams, onLog?: (line: string) => void) {
    this.exited = new Promise((resolve) => child.once('close', () => resolve()));
    child.once('exit', (code, signal) => this.abort(new Error(`Felan voice helper exited (${signal ?? code ?? 'unknown'})`)));
    child.on('error', (error: NodeJS.ErrnoException) => this.abort(error.code === 'ENOENT'
      ? new VoiceHelperUnavailableError('Felan voice helper executable was not found', { cause: error })
      : error));
    child.stdin.on('error', () => this.abort(new Error('Felan voice helper input closed')));
    child.stdout.on('error', () => this.abort(new Error('Felan voice helper output closed')));
    child.stderr.on('error', () => {});
    const decoder = new TextDecoder('utf-8', { fatal: true });
    readLines(child.stdout, MAX_LINE_BYTES, (line) => {
      if (this.failure) return;
      let event: HelperEvent;
      try {
        event = parseHelperEvent(decoder.decode(line));
      } catch {
        this.abort(new Error('Invalid Felan voice helper event'));
        return;
      }
      this.receive(event);
    }, () => this.abort(new Error('Felan voice helper emitted an oversized event')));
    if (onLog) readLines(child.stderr, MAX_LOG_LINE_BYTES, (line) => onLog(line.toString('utf8').replace(/\r$/u, '')));
    else child.stderr.resume();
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
    const input = this.child.stdin;
    const line = `${JSON.stringify(command)}\n`;
    if (!input.writable || input.writableLength + Buffer.byteLength(line) > MAX_LINE_BYTES) {
      const error = new Error('Felan voice helper input is unavailable or backpressured');
      this.abort(error);
      throw error;
    }
    input.write(line);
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
    this.closing = this.reap(graceful);
    this.rejectPending(error);
    this.emitState(state);
    this.eventListeners.clear();
    this.stateListeners.clear();
    this.playbackListeners.clear();
    return this.closing;
  }

  private async reap(graceful: boolean): Promise<void> {
    if (graceful && this.child.stdin.writable) {
      this.child.stdin.end(`${JSON.stringify({ type: 'shutdown' })}\n`);
      if (await this.waitForExit(SHUTDOWN_TIMEOUT_MS)) return;
    }
    if (this.child.pid !== undefined) this.child.kill();
    if (await this.waitForExit(KILL_TIMEOUT_MS)) return;
    if (this.child.pid !== undefined) this.child.kill('SIGKILL');
    if (!await this.waitForExit(KILL_TIMEOUT_MS)) throw new Error('Felan voice helper did not exit after being killed');
  }

  private async waitForExit(milliseconds: number): Promise<boolean> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      return await Promise.race([
        this.exited.then(() => true),
        new Promise<false>((resolve) => { timer = setTimeout(resolve, milliseconds, false); }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  }
}

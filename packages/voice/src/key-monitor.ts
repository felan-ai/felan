import { READY_TIMEOUT_MS, spawnVoiceHelper, subscribe, type VoiceHelperProcess } from './helper-process.js';
import { PROTOCOL_VERSION, parseVoiceKeyEvent, type VoiceKeyAction, type VoiceKeyEvent, type VoiceKeyMonitorStatus } from './protocol.js';

export interface VoiceKeyMonitor {
  arm(armed: boolean): void;
  onKey(listener: (action: VoiceKeyAction) => void): () => void;
  onStatus(listener: (status: VoiceKeyMonitorStatus) => void): () => void;
  readonly status: VoiceKeyMonitorStatus | undefined;
  close(): Promise<void>;
}

export async function startVoiceKeyMonitor(options?: { binaryPath?: string }): Promise<VoiceKeyMonitor> {
  const monitor = new NativeVoiceKeyMonitor(options?.binaryPath);
  try {
    await monitor.waitUntilReady();
    return monitor;
  } catch (error) {
    await monitor.close().catch(() => undefined);
    throw error;
  }
}

class NativeVoiceKeyMonitor implements VoiceKeyMonitor {
  private readonly process: VoiceHelperProcess;
  private readonly keys = new Set<(action: VoiceKeyAction) => void>();
  private readonly statuses = new Set<(status: VoiceKeyMonitorStatus) => void>();
  private ready = false;
  private readyReply: ((error?: Error) => void) | undefined;
  private currentStatus: VoiceKeyMonitorStatus | undefined;
  private closing: Promise<void> | undefined;

  constructor(binaryPath: string | undefined) {
    this.process = spawnVoiceHelper({
      args: ['keys'], binaryPath, parse: parseVoiceKeyEvent,
      receive: (event) => this.receive(event), abort: (error) => this.abort(error),
    });
  }

  get status(): VoiceKeyMonitorStatus | undefined { return this.currentStatus; }

  waitUntilReady(): Promise<void> {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.abort(new Error(`Felan voice helper did not report ready within ${READY_TIMEOUT_MS} ms`));
      }, READY_TIMEOUT_MS);
      this.readyReply = (error) => {
        clearTimeout(timer);
        this.readyReply = undefined;
        if (error) reject(error);
        else resolve();
      };
    });
  }

  arm(armed: boolean): void {
    if (!this.closing) this.process.write({ type: 'arm', armed });
  }

  onKey(listener: (action: VoiceKeyAction) => void): () => void {
    return subscribe(this.keys, listener);
  }

  onStatus(listener: (status: VoiceKeyMonitorStatus) => void): () => void {
    return subscribe(this.statuses, listener);
  }

  close(): Promise<void> {
    if (this.closing) return this.closing;
    this.closing = this.process.close(true);
    this.keys.clear();
    this.statuses.clear();
    return this.closing;
  }

  private receive(event: VoiceKeyEvent): void {
    if (!this.ready && event.type !== 'ready') {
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
          this.readyReply?.();
        }
        break;
      case 'listening': this.emitStatus({ available: true }); break;
      case 'unavailable': this.emitStatus({ available: false, reason: event.reason, message: event.message }); break;
      case 'key': for (const listener of this.keys) listener(event.action); break;
    }
  }

  private emitStatus(status: VoiceKeyMonitorStatus): void {
    this.currentStatus = status;
    for (const listener of this.statuses) listener(status);
  }

  private abort(error: Error): void {
    if (this.closing) return;
    this.closing = this.process.close(false);
    void this.closing.catch(() => undefined);
    this.readyReply?.(error);
    this.emitStatus({ available: false, reason: 'failed', message: error.message });
    this.keys.clear();
    this.statuses.clear();
  }
}

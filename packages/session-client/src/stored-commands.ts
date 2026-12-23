import { CLIENT_ROW_LIMITS, PROTOCOL_VERSION, type KnownErrorCode, type RemoteCommand, type Response } from '@felan-ai/session-protocol';
import type { SessionClock } from './clock.js';
import { StoredWireError, type StoredWire, type StoredWireErrorCode, type StoredWireHandlers } from './stored-wire.js';

export interface StoredPendingCommand {
  readonly id: string;
  readonly command: RemoteCommand;
  readonly state: 'sending' | 'pending' | 'claimed';
}

type Pending = { view: StoredPendingCommand; resolve(response: Response): void; cancelRetry?: () => void };
const closeMessage = 'The reader closed before the command outcome was known.';
const expiredMessage = 'The stored command expired.';
const commandError: Record<StoredWireErrorCode, KnownErrorCode> = {
  unauthorized: 'authentication_required', forbidden: 'forbidden', not_found: 'not_found', unsupported: 'unsupported_operation',
  invalid_request: 'invalid_request', conflict: 'request_conflict', not_shared: 'forbidden', host_offline: 'unavailable', limit_reached: 'forbidden',
  rate_limited: 'busy', unavailable: 'unavailable',
};

export function storedWireError(error: unknown): StoredWireError {
  return error instanceof StoredWireError ? error : new StoredWireError('unavailable');
}

export function commandFailure(id: string, code: KnownErrorCode, message: string, retryable = false): Response {
  return { v: PROTOCOL_VERSION, re: id, outcome: code === 'indeterminate' ? 'indeterminate' : 'rejected', error: { code, message, retryable } };
}

export function commandId(now: number): string {
  const bytes = globalThis.crypto.getRandomValues(new Uint8Array(16));
  let timestamp = Math.trunc(now);
  for (let i = 5; i >= 0; i--) { bytes[i] = timestamp % 256; timestamp = Math.floor(timestamp / 256); }
  bytes[6] = (bytes[6]! & 0x0f) | 0x70;
  bytes[8] = (bytes[8]! & 0x3f) | 0x80;
  const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export class StoredCommands {
  private readonly pending = new Map<string, Pending>();
  private readonly notified = new Set<string>();
  private cancelPoll: (() => void) | undefined;
  private polling = false;
  private pollPosition = 0;

  constructor(private readonly wire: StoredWire, private readonly clock: SessionClock, private readonly pollMs: number,
    private readonly retryMs: number, private readonly signal: AbortSignal,
    private readonly changed: (pending: readonly StoredPendingCommand[]) => void) {}

  send(id: string, command: RemoteCommand): Promise<Response> {
    return this.track(id, command, 'sending');
  }

  follow(id: string, command: RemoteCommand): Promise<Response> {
    if (this.signal.aborted) return Promise.resolve(commandFailure(id, 'indeterminate', closeMessage));
    return this.track(id, command, 'pending');
  }

  private track(id: string, command: RemoteCommand, state: 'sending' | 'pending'): Promise<Response> {
    if (this.pending.has(id)) return Promise.resolve(commandFailure(id, 'request_conflict', 'Command ID is already pending.'));
    return new Promise(resolve => {
      const entry: Pending = { view: { id, command, state }, resolve };
      this.pending.set(id, entry);
      this.emit();
      if (state === 'sending') {
        void this.submit(entry, 1);
        this.schedulePoll();
      } else {
        // The notification of a followed command's outcome may have passed before the follow began.
        this.notified.add(id);
        this.poll();
      }
    });
  }

  onOutcome({ id }: Parameters<StoredWireHandlers['outcome']>[0]): void {
    if (!this.pending.has(id)) return;
    this.notified.add(id);
    this.poll();
  }

  close(): void {
    this.clearPoll();
    for (const [id, entry] of this.pending) {
      entry.cancelRetry?.();
      entry.resolve(commandFailure(id, 'indeterminate', closeMessage));
    }
    this.pending.clear();
    this.notified.clear();
  }

  private async submit(entry: Pending, attempt: number): Promise<void> {
    const { id, command } = entry.view;
    if (this.pending.get(id) !== entry || entry.view.state !== 'sending') return;
    delete entry.cancelRetry;
    try {
      await this.wire.send({ id, command }, { signal: this.signal });
      this.mark(entry, 'pending');
    } catch (error) {
      if (this.pending.get(id) !== entry || entry.view.state !== 'sending') return;
      const failure = storedWireError(error);
      if (failure.code === 'unavailable' && attempt < 3) {
        entry.cancelRetry = this.clock.setTimeout(() => { void this.submit(entry, attempt + 1); }, this.retryMs * 2 ** (attempt - 1));
      } else {
        this.finish(entry, failure.code === 'unavailable'
          ? commandFailure(id, 'indeterminate', 'The command may have reached the server.')
          : commandFailure(id, commandError[failure.code], failure.message, failure.code === 'rate_limited' || failure.code === 'host_offline'));
      }
    }
  }

  private mark(entry: Pending, state: 'pending' | 'claimed'): void {
    if (this.pending.get(entry.view.id) !== entry || entry.view.state === state || entry.view.state === 'claimed') return;
    entry.cancelRetry?.();
    delete entry.cancelRetry;
    entry.view = { ...entry.view, state };
    this.emit();
  }

  private finish(entry: Pending, response: Response): void {
    const { id } = entry.view;
    this.pending.delete(id);
    this.notified.delete(id);
    entry.cancelRetry?.();
    if (!this.pending.size) this.clearPoll();
    entry.resolve(response);
    this.emit();
  }

  private emit(): void { this.changed([...this.pending.values()].map(item => item.view)); }

  private clearPoll(): void {
    this.cancelPoll?.();
    this.cancelPoll = undefined;
  }

  private schedulePoll(): void {
    if (!this.pending.size || this.polling || this.cancelPoll) return;
    this.cancelPoll = this.clock.setTimeout(() => this.poll(), this.pollMs);
  }

  private poll(): void {
    if (this.signal.aborted || this.polling || !this.pending.size) return;
    this.clearPoll();
    this.polling = true;
    void this.pollOutcomes().finally(() => {
      this.polling = false;
      if (this.notified.size) this.poll();
      else this.schedulePoll();
    });
  }

  private async pollOutcomes(): Promise<void> {
    const keys = [...this.pending.keys()];
    const position = this.pollPosition % keys.length;
    const notify = [...this.notified];
    const ids = [...new Set([...notify, ...keys.slice(position), ...keys.slice(0, position)])].slice(0, CLIENT_ROW_LIMITS.outcomes);
    this.pollPosition = position + CLIENT_ROW_LIMITS.outcomes;
    for (const id of ids) this.notified.delete(id);
    try {
      const { commands } = await this.wire.outcomes(ids, { signal: this.signal });
      if (this.signal.aborted) return;
      for (const { id, state, outcome } of commands) {
        const entry = this.pending.get(id);
        if (!entry || !ids.includes(id)) continue;
        if (state === 'expired' || outcome?.outcome === 'expired') this.finish(entry, commandFailure(id, 'expired', expiredMessage));
        else if (outcome) this.finish(entry, outcome);
        else if (state === 'pending' || state === 'claimed') this.mark(entry, state);
      }
    } catch { /* The next poll can still recover the outcome. */ }
  }
}

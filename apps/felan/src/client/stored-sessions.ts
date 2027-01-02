import { randomUUID } from 'node:crypto';
import { StoredSessionReader, StoredWireError, WorkspaceClient, WorkspaceError,
  type DatabaseWire, type StoredReaderState, type StoredWire, type StoredWireErrorCode, type WorkspaceTransport } from '@felan-ai/session-client';
import {
  ClientStoredSessionSchema, LIMITS, OperationSchemas, PROTOCOL_VERSION, parseOperationResult, parseRemoteCommand, parseSchema, requestTimestamp, utf8Bytes,
  type HostCapabilities, type KnownErrorCode, type Operation, type OperationParams, type ProtocolError, type ResponseFor, type WorkspaceAccess,
} from '@felan-ai/session-protocol';
import { newRequestId } from './client.js';
import { OWN_DEVICE, type AttachmentState, type Sessions } from './sessions.js';

const remoteOperations = {
  prompt: true, steer: true, follow_up: true, cancel: true, set_model: true, set_thinking: true, compact: true,
  'command.invoke': true, 'interaction.answer': true,
} satisfies Record<Exclude<HostCapabilities['operations'][number], 'sessions.create'>, true>;
const wireCodes: Record<StoredWireErrorCode, KnownErrorCode> = {
  unauthorized: 'authentication_required', forbidden: 'forbidden', not_found: 'not_found', unsupported: 'unsupported_operation',
  invalid_request: 'invalid_request', conflict: 'request_conflict', not_shared: 'forbidden', host_offline: 'unavailable',
  limit_reached: 'forbidden', rate_limited: 'busy', unavailable: 'unavailable',
};
const statuses = {
  opening: 'awaiting_snapshot', live: 'live', recovering: 'recovering', blocked: 'blocked', closed: 'disconnected',
} as const satisfies Record<StoredReaderState['status'], AttachmentState['state']['status']>;

interface Entry {
  attachment: StoredAttachment;
  reader?: StoredSessionReader;
  wire?: StoredSessionWire;
  workspace: AbortController;
}
type StoredSessionWire = StoredWire & Partial<Pick<DatabaseWire, 'workspaceTransport'>>;
type StoredAttachment = AttachmentState & Required<Pick<AttachmentState, 'stored'>>;

export interface StoredSessionsOptions {
  /** False for a client that shows no live text, so that a session's host does not stream text to it. */
  presence?: boolean;
  /**
   * For a client that cannot wait. An open that takes longer fails. A request that takes longer ends as not confirmed,
   * and Felan still delivers its command.
   */
  timeouts?: { openMs: number; requestMs: number };
}

export class StoredSessions implements Sessions {
  private readonly attachments = new Map<string, Entry>();
  private readonly listeners = new Set<() => void>();
  private closed = false;

  /** `supplyWire` runs for each attach, because the connection changes with the signed-in account. */
  constructor(private readonly supplyWire: () => StoredSessionWire | Promise<StoredSessionWire>, private readonly options: StoredSessionsOptions = {}) {}

  async attach(session: string, options?: Parameters<Sessions['attach']>[1]): Promise<ResponseFor<'attach'>> {
    const re = newRequestId();
    if (this.closed) return rejected(re, wireError(new StoredWireError('unavailable'), true));
    if (options?.requirePolicy !== undefined || options?.sessionDir !== undefined) return rejected(re, error('unsupported_operation', OWN_DEVICE));
    try { parseSchema(ClientStoredSessionSchema.properties.session, session); }
    catch { return rejected(re, wireError(new StoredWireError('not_found'), true)); }
    const key = session.toLowerCase();
    if (this.attachments.has(key)) throw new Error('Session already attached');
    const entry: Entry = { workspace: new AbortController(), attachment: freeze({ id: randomUUID(), session, state: { status: 'awaiting_snapshot' },
      stored: { partial: false, unavailable: [], unreadable: { newer: false, invalid: false } } }) };
    this.attachments.set(key, entry);
    const reply = await this.waitForAttach(entry, re, async () => {
      this.emit();
      if (entry.attachment.state.status === 'disconnected') return;
      const wire = await this.supplyWire();
      if (this.attachments.get(key) !== entry || this.closed) return;
      const reader = new StoredSessionReader(this.options.presence === false ? withoutPresence(wire) : wire, key);
      entry.reader = reader;
      entry.wire = wire;
      const update = () => { entry.attachment = view(entry.attachment, reader.state); this.emit(); };
      reader.subscribe(update);
      update();
      reader.setWatching(true);
      await reader.start();
    }, this.options.timeouts?.openMs);
    if (reply.outcome === 'rejected' && this.attachments.get(key) === entry) {
      this.attachments.delete(key);
      this.stop(entry);
    }
    return reply;
  }

  openWorkspace(session: string, access: WorkspaceAccess = 'view'): WorkspaceClient {
    let stream: WorkspaceTransport | undefined;
    return new WorkspaceClient({
      get features() { return stream?.features; },
      connect: (handlers, signal) => {
        const entry = this.attachments.get(session.toLowerCase());
        const state = entry?.reader?.state;
        if (!entry || !state || entry.workspace.signal.aborted) { handlers.state('offline'); return; }
        if (state.readOnly === 'not_shared') { handlers.state('not-shared'); return; }
        if (state.readOnly === 'revoked') { handlers.state('denied'); return; }
        if (state.readOnly === 'closed' || !state.host) { handlers.state('offline'); return; }
        if (!entry.wire?.workspaceTransport) { handlers.state('unsupported'); return; }
        const lifetime = AbortSignal.any([signal, entry.workspace.signal]);
        const transport = entry.wire.workspaceTransport({ session: state.session, capabilities: state.host.capabilities, access });
        stream = transport;
        lifetime.addEventListener('abort', () => { stream = undefined; handlers.state('offline'); }, { once: true });
        transport.connect(handlers, lifetime);
      },
      send: (request, signal) => {
        if (!stream) throw new WorkspaceError('offline', 'The workspace stream is not open.', true);
        return stream.send(request, signal);
      },
    });
  }

  async detach(session: string): Promise<ResponseFor<'detach'>> {
    const key = session.toLowerCase();
    const entry = this.attachments.get(key);
    if (!entry) throw new Error('No attachment');
    this.attachments.delete(key);
    this.stop(entry);
    return accepted(newRequestId(), {});
  }

  detachAll(): void {
    const entries = [...this.attachments.values()];
    this.attachments.clear();
    this.stopAll(entries);
  }

  async retryAttach(session: string): Promise<ResponseFor<'attach'>> {
    const entry = this.attachments.get(session.toLowerCase());
    const reader = entry?.reader;
    if (!entry || !reader || (reader.state.status !== 'blocked' && reader.state.status !== 'recovering')) throw new Error('No blocked attachment to retry');
    return this.waitForAttach(entry, newRequestId(), () => reader.retry());
  }

  readAttachment(session: string): AttachmentState | undefined { return this.attachments.get(session.toLowerCase())?.attachment; }
  operations(session: string): readonly Operation[] {
    const reader = this.attachments.get(session.toLowerCase())?.reader;
    return reader ? [...reader.state.operations, 'session.history'] : [];
  }

  async request<O extends Operation>(op: O, params: OperationParams<O>, options?: { session?: string; id?: string }): Promise<ResponseFor<O>> {
    const remote = Object.hasOwn(remoteOperations, op);
    const re = remote ? (options?.id ?? newRequestId()).toLowerCase() : options?.id ?? randomUUID();
    if (!remote && op !== 'session.history') return rejected(re, error('unsupported_operation', OWN_DEVICE));
    const entry = options?.session === undefined ? undefined : this.attachments.get(options.session.toLowerCase());
    const reader = entry?.reader;
    if (!entry || !reader || reader.state.status === 'closed') return rejected(re, error('unavailable', 'No stored session is attached.'));
    const requestMs = this.options.timeouts?.requestMs;
    if (op === 'session.history') {
      let history: OperationParams<'session.history'>;
      try { history = parseSchema(OperationSchemas['session.history'], params); }
      catch { return rejected(re, error('invalid_request', 'The stored session history request is invalid.')); }
      try {
        const result = await within(requestMs, readHistory(reader, history), () => { throw new StoredWireError('unavailable'); });
        if (!result) return rejected(re, error('resync_required', 'The stored session history has changed.'));
        return accepted(re, parseOperationResult(op, result));
      } catch (cause) { return rejected(re, wireError(cause)); }
    }
    let command: ReturnType<typeof parseRemoteCommand>;
    try {
      requestTimestamp(re);
      if (op === 'compact') {
        const { method, instructions } = params as OperationParams<'compact'>;
        if (method !== undefined && method !== 'summary') return rejected(re, error('invalid_request', 'Stored sessions only support the summary compaction method.'));
        if (typeof instructions === 'string' && (instructions.length === 0 || utf8Bytes(instructions) > LIMITS.instructionsBytes)) {
          return rejected(re, error('invalid_request', `Stored session compaction instructions must be 1 to ${LIMITS.instructionsBytes} bytes.`));
        }
      }
      command = parseRemoteCommand({ op, params, session: reader.state.session });
      if (Object.keys(params).some(key => !Object.hasOwn(command.params, key))) throw new StoredWireError('invalid_request');
    } catch { return rejected(re, error('invalid_request', `Invalid request for ${op} on a stored session.`)); }
    try {
      const reply = await within(requestMs, reader.send(command, { id: re }), (): Awaited<ReturnType<StoredSessionReader['send']>> => ({
        v: PROTOCOL_VERSION, re, outcome: 'indeterminate',
        error: error('indeterminate', 'The device that runs this session has not confirmed the request yet.'),
      }));
      return reply.outcome === 'accepted' ? accepted(reply.re, parseOperationResult(op, reply.result)) : reply;
    } catch {
      return { v: PROTOCOL_VERSION, re, outcome: 'indeterminate', error: error('indeterminate', 'The stored command outcome could not be read.') };
    }
  }

  subscribe(listener: () => void): () => void { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    try { this.stopAll([...this.attachments.values()]); }
    finally { this.listeners.clear(); }
  }

  private stopAll(entries: readonly Entry[]): void {
    const failures: unknown[] = [];
    for (const entry of entries) {
      try { this.stop(entry); } catch (cause) { failures.push(cause); }
    }
    if (failures.length) throw new AggregateError(failures, 'Stored sessions could not be closed.');
  }

  private waitForAttach(entry: Entry, re: string, start: () => Promise<void>, timeoutMs?: number): Promise<ResponseFor<'attach'>> {
    return new Promise(resolve => {
      let settled = false;
      const finish = (response: ResponseFor<'attach'>) => { settled = true; clearTimeout(timer); unsubscribe(); resolve(response); };
      const timer = timeoutMs === undefined ? undefined
        : setTimeout(() => finish(rejected(re, error('unavailable', 'The stored session took too long to open.', true))), timeoutMs);
      const reply = () => {
        const { id, state: { status, snapshot } } = entry.attachment;
        return status === 'live' && snapshot ? accepted(re, { attachmentId: id, snapshot: structuredClone(snapshot) })
          : rejected(re, wireError(new StoredWireError(entry.reader?.state.error ?? 'unavailable'), true));
      };
      const unsubscribe = this.subscribe(() => {
        const { status } = entry.attachment.state;
        if (!settled && (status === 'live' || status === 'blocked' || status === 'disconnected')) finish(reply());
      });
      // The reader retries transient failures without blocking. An explicit open or retry still needs a reply to its first read.
      const run = async () => { await start(); if (!settled) finish(reply()); };
      void run().catch(cause => { if (!settled) finish(rejected(re, wireError(cause, true))); });
    });
  }

  private stop(entry: Entry): void {
    entry.workspace.abort();
    if (entry.reader) entry.reader.close();
    else {
      entry.attachment = freeze({ ...entry.attachment, state: { status: 'disconnected' }, stored: { ...entry.attachment.stored, readOnly: 'closed' } });
      this.emit();
    }
  }

  private emit(): void {
    for (const listener of [...this.listeners]) { try { listener(); } catch { /* Observers cannot interrupt the reader. */ } }
  }
}

/** Settles with `late()` when `work` takes longer than the client can wait. `work` keeps running. */
function within<T>(ms: number | undefined, work: Promise<T>, late: () => T): Promise<T> {
  if (ms === undefined) return work;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => { try { resolve(late()); } catch (cause) { reject(cause); } }, ms);
    work.then(resolve, reject).finally(() => clearTimeout(timer));
  });
}

/** The reader reads again on a timer only while it watches, so it keeps watching and the wire leaves the announcement out. */
function withoutPresence(wire: StoredWire): StoredWire {
  return {
    open: (session, options) => wire.open(session, options),
    rowsAfter: (session, after, options) => wire.rowsAfter(session, after, options),
    rowsBefore: (session, before, options) => wire.rowsBefore(session, before, options),
    archive: (session, before, options) => wire.archive(session, before, options),
    send: (request, options) => wire.send(request, options),
    outcomes: (ids, options) => wire.outcomes(ids, options),
    subscribe(session, handlers) {
      const subscription = wire.subscribe(session, handlers);
      return { close: () => subscription.close(), setWatching() {} };
    },
  };
}

function view({ id, session }: StoredAttachment, { status, snapshot, error: code, host, readOnly, partial, unavailable, unreadable }: StoredReaderState): StoredAttachment {
  const blocked = status === 'blocked' ? wireError(new StoredWireError(code ?? 'unavailable'), true) : undefined;
  return freeze({ id, session, binding: id, state: { status: statuses[status], ...(snapshot ? { snapshot } : {}) },
    ...(blocked ? { blocked: { kind: 'attach_failed', outcome: 'rejected', code: blocked.code, message: blocked.message } } : {}),
    stored: { ...(host ? { host: { name: host.name, kind: host.kind, status: host.status,
      ...(host.capabilities.workspace ? { workspace: host.capabilities.workspace } : {}) } } : {}),
      ...(readOnly ? { readOnly } : {}), partial, unavailable, unreadable } });
}

async function readHistory(reader: StoredSessionReader, { cursor, limit, revision, branch }: OperationParams<'session.history'>) {
  // An older stored page is bounded by an immutable row sequence, not by the current revision.
  if (cursor !== undefined) return reader.history({ cursor, ...(limit === undefined ? {} : { limit }) });
  const history = reader.state.snapshot?.history;
  if (!history) throw new StoredWireError('unavailable');
  if (revision !== history.revision || branch !== history.branch) return undefined;
  // Only the reader can map a message to its stored sequence. A cursor cannot be made for a slice of the current page.
  if (limit !== undefined && limit < history.entries.length) throw new StoredWireError('invalid_request', 'Read the current stored history page from the snapshot.');
  return history;
}

function error(code: KnownErrorCode, message: string, retryable = false): ProtocolError { return { code, message, retryable }; }
function wireError(cause: unknown, attaching = false): ProtocolError {
  const failure = cause instanceof StoredWireError ? cause : new StoredWireError('unavailable');
  let code = wireCodes[failure.code];
  if (attaching && (code === 'busy' || code === 'invalid_request' || code === 'request_conflict')) code = 'unavailable';
  return error(code, failure.message, code === 'unavailable' || code === 'busy');
}
function rejected(re: string, problem: ProtocolError) { return { v: PROTOCOL_VERSION, re, outcome: 'rejected' as const, error: problem }; }
function accepted<T>(re: string, result: T) { return { v: PROTOCOL_VERSION, re, outcome: 'accepted' as const, result }; }

function freeze<T>(value: T): T {
  if (value !== null && typeof value === 'object' && !Object.isFrozen(value)) {
    for (const child of Object.values(value)) freeze(child);
    Object.freeze(value);
  }
  return value;
}

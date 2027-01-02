import {
  WORKSPACE_REPOSITORIES_FEATURE, parseWorkspaceParams, parseWorkspaceResult, type WorkspaceEvent, type WorkspaceEventData, type WorkspaceEventName,
  type WorkspaceMethod, type WorkspaceParams, type WorkspaceRequest, type WorkspaceResponse, type WorkspaceResult,
} from '@felan-ai/session-protocol';
import { systemClock, type SessionClock } from './clock.js';
import { commandId } from './stored-commands.js';

export type WorkspaceState = 'connecting' | 'ready' | 'offline' | 'busy' | 'replaced' | 'access-off' | 'not-shared' | 'unsupported' | 'denied';

export interface WorkspaceTransportHandlers {
  state(state: WorkspaceState): void;
  frame(frame: WorkspaceResponse | WorkspaceEvent): void;
}

export interface WorkspaceTransport {
  readonly features?: readonly string[] | undefined;
  connect(handlers: WorkspaceTransportHandlers, signal: AbortSignal): void;
  send(request: WorkspaceRequest, signal: AbortSignal): void | Promise<void>;
}

export class WorkspaceError extends Error {
  constructor(public readonly code: string, message: string, public readonly retryable: boolean) {
    super(message);
    this.name = 'WorkspaceError';
  }
}

export interface WorkspaceClientOptions {
  clock?: SessionClock;
  requestTimeoutMs?: number;
}

type Pending = { method: WorkspaceMethod; resolve(response: WorkspaceResponse): void; reject(error: WorkspaceError): void };
type TerminalData = WorkspaceEventData<'terminal.data'>;
interface TerminalAttachment {
  id: string;
  offset: number;
  observedEnd: number;
  listener(data: TerminalData): void;
  read: Promise<WorkspaceResult<'terminal.read'>> | undefined;
}

function notify<T>(listener: (value: T) => void, value: T): void {
  try { listener(value); } catch { /* A listener does not own the stream. */ }
}

function unavailable(state: WorkspaceState): WorkspaceError {
  return new WorkspaceError(state, 'The workspace stream is not ready.', state === 'connecting' || state === 'offline' || state === 'busy');
}

export class WorkspaceClient {
  readonly #clock: SessionClock;
  readonly #requestTimeoutMs: number;
  readonly #pending = new Map<string, Pending>();
  readonly #events = new Set<(event: WorkspaceEvent) => void>();
  readonly #states = new Set<(state: WorkspaceState) => void>();
  readonly #terminals = new Set<TerminalAttachment>();
  #state: WorkspaceState = 'offline';
  #connection: AbortController | undefined;

  constructor(private readonly transport: WorkspaceTransport, options: WorkspaceClientOptions = {}) {
    this.#clock = options.clock ?? systemClock;
    this.#requestTimeoutMs = options.requestTimeoutMs ?? 15_000;
    if (!Number.isSafeInteger(this.#requestTimeoutMs) || this.#requestTimeoutMs < 1 || this.#requestTimeoutMs > 2_147_483_647) {
      throw new RangeError('Invalid workspace request timeout.');
    }
  }

  get state(): WorkspaceState { return this.#state; }
  get features(): readonly string[] { return this.transport.features ?? []; }

  connect(): void {
    if (this.#connection) return;
    const connection = new AbortController();
    this.#connection = connection;
    this.#setState('connecting');
    if (this.#connection !== connection) return;
    try {
      this.transport.connect({
        state: state => { if (this.#connection === connection) this.#setState(state); },
        frame: frame => { if (this.#connection === connection && this.state === 'ready') this.#receive(frame); },
      }, connection.signal);
    } catch { if (this.#connection === connection) this.close(); }
  }

  close(): void {
    const connection = this.#connection;
    this.#connection = undefined;
    connection?.abort();
    this.#setState('offline');
  }

  onState(listener: (state: WorkspaceState) => void): () => void {
    this.#states.add(listener);
    return () => { this.#states.delete(listener); };
  }

  on<E extends WorkspaceEventName>(name: E, listener: (data: WorkspaceEventData<E>) => void): () => void {
    const deliver = (event: WorkspaceEvent) => {
      if (event.event === name) listener(event.data as WorkspaceEventData<E>);
    };
    this.#events.add(deliver);
    return () => { this.#events.delete(deliver); };
  }

  attachTerminal(id: string, listener: (data: TerminalData) => void, { offset = 0 }: { offset?: number } = {}): () => void {
    if (!Number.isSafeInteger(offset) || offset < 0) throw new RangeError('Invalid terminal offset.');
    const terminal: TerminalAttachment = { id, listener, offset, observedEnd: offset, read: undefined };
    this.#terminals.add(terminal);
    this.#readTerminal(terminal);
    return () => { this.#terminals.delete(terminal); };
  }

  async call<M extends WorkspaceMethod>(method: M, params: WorkspaceParams<M>): Promise<WorkspaceResult<M>> {
    if (this.state !== 'ready') throw unavailable(this.state);
    const id = commandId(this.#clock.now());
    let request: WorkspaceRequest;
    try {
      const parsed = parseWorkspaceParams(method, params);
      request = { type: 'request', id, method, params: method === 'terminal.write' ? { ...parsed, inlineOutput: true } : parsed } as WorkspaceRequest;
    } catch { throw new WorkspaceError('invalid_request', 'Invalid workspace request.', false); }
    if ((request.method === 'git.repositories' || (request.method.startsWith('git.') && 'repository' in request.params)) &&
        !this.features.includes(WORKSPACE_REPOSITORIES_FEATURE)) {
      throw new WorkspaceError('unsupported_operation', 'The host does not support selecting a workspace repository.', false);
    }
    const response = await new Promise<WorkspaceResponse>((resolve, reject) => {
      const abort = new AbortController();
      const cancel = this.#clock.setTimeout(() => {
        pending.reject(new WorkspaceError('timeout', 'The workspace request timed out.', true));
      }, this.#requestTimeoutMs);
      const finish = () => {
        if (this.#pending.get(id) !== pending) return false;
        this.#pending.delete(id);
        cancel();
        return true;
      };
      const pending: Pending = {
        method,
        resolve: value => {
          if (!finish()) return;
          if (value.method === 'terminal.write' && value.outcome === 'accepted' && value.output) {
            this.#receive({ type: 'event', event: 'terminal.data', data: value.output });
          }
          resolve(value);
        },
        reject: error => { if (finish()) { abort.abort(); reject(error); } },
      };
      this.#pending.set(id, pending);
      const failed = (error: unknown) => pending.reject(error instanceof WorkspaceError ? error : unavailable('offline'));
      try { void Promise.resolve(this.transport.send(request, abort.signal)).catch(failed); }
      catch (error) { failed(error); }
    });
    if (response.outcome === 'rejected') throw new WorkspaceError(response.error.code, response.error.message, response.error.retryable);
    try { return parseWorkspaceResult(method, response.result); }
    catch { throw new WorkspaceError('invalid_response', 'Invalid workspace response.', false); }
  }

  #setState(state: WorkspaceState): void {
    if (this.#state === state) return;
    this.#state = state;
    if (state !== 'ready') {
      for (const terminal of this.#terminals) terminal.read = undefined;
      for (const request of this.#pending.values()) request.reject(unavailable(state));
    }
    for (const listener of [...this.#states]) {
      if (this.#state !== state) return;
      if (this.#states.has(listener)) notify(listener, state);
    }
    if (this.#state === 'ready') for (const terminal of this.#terminals) this.#readTerminal(terminal);
  }

  #receive(frame: WorkspaceResponse | WorkspaceEvent): void {
    if (frame.type === 'response') {
      const pending = this.#pending.get(frame.re);
      if (pending?.method === frame.method) pending.resolve(frame);
      return;
    }
    if (frame.event === 'terminal.data') {
      for (const terminal of [...this.#terminals]) {
        if (terminal.id !== frame.data.id || !this.#terminals.has(terminal)) continue;
        terminal.observedEnd = Math.max(terminal.observedEnd, frame.data.offset + frame.data.data.length);
        if (frame.data.offset <= terminal.offset) this.#writeTerminal(terminal, frame.data.offset, frame.data.data);
        if (terminal.observedEnd > terminal.offset) this.#readTerminal(terminal);
      }
    }
    for (const listener of [...this.#events]) if (this.#events.has(listener)) notify(listener, frame);
  }

  #readTerminal(terminal: TerminalAttachment): void {
    if (this.state !== 'ready' || terminal.read || !this.#terminals.has(terminal)) return;
    const observed = terminal.observedEnd;
    const read = this.call('terminal.read', { id: terminal.id });
    terminal.read = read;
    void read.then(snapshot => {
      if (terminal.read !== read || !this.#terminals.has(terminal)) return;
      // The protocol sends a scrollback snapshot, so the viewer discards the portion it already rendered.
      if (snapshot?.id === terminal.id) this.#writeTerminal(terminal, snapshot.offset, snapshot.output);
      if (terminal.read !== read) return;
      terminal.read = undefined;
      if (terminal.observedEnd > observed && terminal.observedEnd > terminal.offset) this.#readTerminal(terminal);
    }, () => { if (terminal.read === read) terminal.read = undefined; });
  }

  #writeTerminal(terminal: TerminalAttachment, offset: number, output: string): void {
    const start = Math.max(terminal.offset, offset);
    const data = output.slice(start - offset);
    if (!data) return;
    terminal.offset = start + data.length;
    notify(terminal.listener, { id: terminal.id, offset: start, data });
  }
}

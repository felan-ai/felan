import {
  CLIENT_API_PATHS, CLIENT_DATABASE_FUNCTIONS, clientSessionArchivePath, parseClientCommandAccepted, parseClientCommandError,
  parseClientCommandOutcomes, parseClientCommandRequest, parseClientOpenSession, parseClientRowsAfter, parseClientRowsBefore,
  parseClientSessionArchive, parseSchema, parseWorkspaceStreamToken, PROTOCOL_VERSION, WORKSPACE_STREAM_PATHS, WorkspaceStreamTokenRequestSchema,
  type ClientCommandOutcomes, type ClientCommandRequest, type ClientDatabaseFunctionArgs,
} from '@felan-ai/session-protocol';
import { retryDelay, systemClock, type SessionClock, type SessionRetryOptions } from './clock.js';
import { DatabaseChannels, type DatabaseWireChannel, type DatabaseWireRealtime } from './database-channel.js';
import { commandFailure } from './stored-commands.js';
import { StoredWireError, type StoredWire, type StoredWireErrorCode, type StoredWireHandlers } from './stored-wire.js';
import type { WorkspaceTransport } from './workspace-client.js';
import { workspaceChannelConfig, WorkspaceRealtimeTransport, type DatabaseWorkspaceOptions, type WorkspaceStreamOptions } from './workspace-realtime.js';

export type { DatabaseWireChannel } from './database-channel.js';

type DatabaseFunction = keyof ClientDatabaseFunctionArgs;
export interface DatabaseWireClient<Channel extends DatabaseWireChannel = DatabaseWireChannel> extends DatabaseWireRealtime<Channel> {
  // The caller supplies RPC credentials through the client's accessToken callback. setAuth only updates Realtime.
  rpc<Name extends DatabaseFunction>(name: Name, params: ClientDatabaseFunctionArgs[Name]):
    PromiseLike<{ data: unknown; error: unknown; status?: number }>;
}

export interface DatabaseWireToken {
  token: string;
  refreshAt: number;
  expiresAt: number;
}

export interface DatabaseWireTokenSource {
  databaseToken(options?: { force?: boolean }): Promise<DatabaseWireToken>;
  accessToken(options?: { force?: boolean }): Promise<string>;
}

export interface DatabaseWireOptions<Channel extends DatabaseWireChannel = DatabaseWireChannel> {
  database: DatabaseWireClient<Channel>;
  api: { origin: string; fetch: typeof fetch };
  tokens: DatabaseWireTokenSource;
  workspaceStream?: WorkspaceStreamOptions;
  clock?: SessionClock;
  retry?: SessionRetryOptions;
  requestTimeoutMs?: number;
  maxReplyBytes?: number;
}

const sqlStateErrors: Partial<Record<string, StoredWireErrorCode>> = {
  PT400: 'invalid_request', PT401: 'unauthorized', PT403: 'forbidden', PT404: 'not_found', PT410: 'not_found',
  PT409: 'conflict', PT426: 'unsupported', PT429: 'rate_limited',
};

function databaseError(error: unknown, status?: number): StoredWireError {
  if (status !== undefined && status >= 500) return new StoredWireError('unavailable');
  const code = error && typeof error === 'object' && 'code' in error ? error.code : undefined;
  if (typeof code === 'string' && /^PT\d{3}$/u.test(code)) {
    return new StoredWireError(sqlStateErrors[code] ?? 'unavailable');
  }
  if (status === 401 || code === 'PGRST301' || code === 'PGRST302' || code === 'PGRST303') return new StoredWireError('unauthorized');
  if (status === 404 || code === 'PGRST202') return new StoredWireError('unsupported');
  return new StoredWireError('unavailable');
}

function apiError(body: unknown, status: number): StoredWireError {
  try {
    const { code, message } = parseClientCommandError(body);
    return new StoredWireError(code === 'unsupported_schema' || code === 'unsupported_operation' ? 'unsupported' : code, message);
  } catch { return new StoredWireError(status === 404 ? 'unsupported' : 'unavailable'); }
}

/** One unreadable outcome must not hide the outcomes of the other commands, or leave its own command pending forever. */
function parseOutcomes(value: unknown): ClientCommandOutcomes {
  try { return parseClientCommandOutcomes(value); }
  catch (error) {
    const commands = value && typeof value === 'object' && 'commands' in value ? value.commands : undefined;
    if (!Array.isArray(commands)) throw error;
    return { commands: commands.flatMap((command: unknown) => {
      try { return parseClientCommandOutcomes({ commands: [command] }).commands; }
      catch { return unreadableOutcome(command); }
    }) };
  }
}

function unreadableOutcome(value: unknown): ClientCommandOutcomes['commands'] {
  if (!value || typeof value !== 'object' || !('outcome' in value) || !('state' in value) || value.state !== 'completed') return [];
  const { outcome, ...row } = value;
  try {
    const { commands: [command] } = parseClientCommandOutcomes({ commands: [{ ...row, state: 'claimed' }] });
    const accepted = !!outcome && typeof outcome === 'object' && 'outcome' in outcome && outcome.outcome === 'accepted'
      && 're' in outcome && outcome.re === command!.id;
    return [{ ...command!, state: 'completed', outcome: accepted
      // The host accepted the command. The consumer that reads the result reports that it cannot.
      ? { v: PROTOCOL_VERSION, re: command!.id, outcome: 'accepted', result: ('result' in outcome ? outcome.result : null) as never }
      : commandFailure(command!.id, 'indeterminate', 'The result was unreadable') }];
  } catch { return []; }
}

function apiOrigin(value: string): string {
  try {
    const url = new URL(value);
    if (!/^https?:\/\/[^/?#@]+\/?$/iu.test(value) || /[\\\s\u0000-\u001f\u007f]/u.test(value)) throw new Error();
    return url.origin;
  } catch { throw new StoredWireError('unavailable'); }
}

function parseRequest<T>(parse: () => T): T {
  try { return parse(); }
  catch { throw new StoredWireError('invalid_request'); }
}

function cancelBody(response: Response): void {
  void response.body?.cancel().catch(() => {});
}

async function readJson(response: Response, maxBytes: number, signal: AbortSignal): Promise<unknown> {
  if (Number(response.headers.get('content-length')) > maxBytes) {
    cancelBody(response);
    throw new StoredWireError('unavailable');
  }
  if (!response.body) return;
  const reader = response.body.getReader();
  const cancel = () => { void reader.cancel().catch(() => {}); };
  signal.addEventListener('abort', cancel, { once: true });
  const decoder = new TextDecoder('utf-8', { fatal: true });
  let text = '';
  let bytes = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      signal.throwIfAborted();
      if (done) break;
      bytes += value.byteLength;
      if (bytes > maxBytes) throw new StoredWireError('unavailable');
      try { text += decoder.decode(value, { stream: true }); }
      catch { cancel(); return; }
    }
    try { return JSON.parse(text + decoder.decode()) as unknown; } catch { return; }
  } catch (error) {
    cancel();
    throw error;
  } finally {
    signal.removeEventListener('abort', cancel);
    reader.releaseLock();
  }
}

async function untilAborted<T>(signal: AbortSignal, run: () => Promise<T>): Promise<T> {
  signal.throwIfAborted();
  let stop = () => {};
  const aborted = new Promise<never>((_, reject) => {
    stop = () => reject(signal.reason);
    signal.addEventListener('abort', stop, { once: true });
  });
  try { return await Promise.race([aborted, run()]); }
  finally { signal.removeEventListener('abort', stop); }
}

export class DatabaseWire<Channel extends DatabaseWireChannel = DatabaseWireChannel> implements StoredWire {
  readonly #origin: string;
  readonly #clock: SessionClock;
  readonly #retry: SessionRetryOptions;
  readonly #channels: DatabaseChannels<Channel>;
  readonly #requestTimeoutMs: number;
  readonly #maxReplyBytes: number;
  #auth = Promise.resolve();
  #token: DatabaseWireToken | undefined;
  #subscriptions = 0;
  #cancelRefresh: (() => void) | undefined;
  #refreshAttempt = 0;

  constructor(private readonly options: DatabaseWireOptions<Channel>) {
    this.#origin = apiOrigin(options.api.origin);
    this.#clock = options.clock ?? systemClock;
    this.#retry = options.retry ?? {};
    this.#requestTimeoutMs = options.requestTimeoutMs ?? 15_000;
    this.#maxReplyBytes = options.maxReplyBytes ?? 16 * 1024 * 1024;
    if (!Number.isSafeInteger(this.#requestTimeoutMs) || this.#requestTimeoutMs < 1 || this.#requestTimeoutMs > 2_147_483_647
      || !Number.isSafeInteger(this.#maxReplyBytes) || this.#maxReplyBytes < 1) throw new StoredWireError('unavailable');
    this.#channels = new DatabaseChannels(options.database, () => this.#authorize(), this.#clock, this.#retry);
  }

  open(session: string, { limit, signal }: { limit: number; signal?: AbortSignal }) {
    return this.#rpc(CLIENT_DATABASE_FUNCTIONS.open, { p_session: session, p_limit: limit }, data => {
      const reply = parseClientOpenSession(data);
      if (reply.session.session.toLowerCase() !== session.toLowerCase()) throw new StoredWireError('unavailable');
      return reply;
    }, signal);
  }

  rowsAfter(session: string, after: number, { limit, signal }: { limit: number; signal?: AbortSignal }) {
    return this.#rpc(CLIENT_DATABASE_FUNCTIONS.rowsAfter, { p_session: session, p_after: after, p_limit: limit },
      data => parseClientRowsAfter(data, session, after), signal);
  }

  rowsBefore(session: string, before: number, { limit, signal }: { limit: number; signal?: AbortSignal }) {
    return this.#rpc(CLIENT_DATABASE_FUNCTIONS.rowsBefore, { p_session: session, p_before: before, p_limit: limit },
      data => parseClientRowsBefore(data, session, before), signal);
  }

  outcomes(ids: readonly string[], options?: { signal?: AbortSignal }) {
    return this.#rpc(CLIENT_DATABASE_FUNCTIONS.outcomes, { p_ids: [...ids] }, parseOutcomes, options?.signal);
  }

  async archive(session: string, before: number, { limit, signal }: { limit: number; signal?: AbortSignal }) {
    signal?.throwIfAborted();
    const path = parseRequest(() => clientSessionArchivePath(session, { before, limit }));
    return this.#http(path, { method: 'GET' }, data => parseClientSessionArchive(data, session, before), signal);
  }

  async send(request: ClientCommandRequest, options?: { signal?: AbortSignal }) {
    options?.signal?.throwIfAborted();
    const body = parseRequest(() => JSON.stringify(parseClientCommandRequest(request)));
    return this.#http(CLIENT_API_PATHS.commands, { method: 'POST', body }, parseClientCommandAccepted, options?.signal);
  }

  renewWorkspaceStreamToken(channel: string, signal?: AbortSignal) {
    const body = parseRequest(() => JSON.stringify(parseSchema(WorkspaceStreamTokenRequestSchema, { channel })));
    return this.#http(WORKSPACE_STREAM_PATHS.viewerToken, { method: 'POST', body }, parseWorkspaceStreamToken, signal);
  }

  subscribe(session: string, handlers: StoredWireHandlers) {
    const release = this.#retainSubscription();
    const subscription = this.#channels.subscribe(session, handlers);
    return {
      setWatching: subscription.setWatching,
      close: () => {
        subscription.close();
        release();
      },
    };
  }

  workspaceTransport(options: DatabaseWorkspaceOptions): WorkspaceTransport {
    return new WorkspaceRealtimeTransport(this, async (topic, signal) => {
      await this.#authorize(false, signal);
      signal.throwIfAborted();
      const channel = this.options.database.channel(topic, workspaceChannelConfig());
      const release = this.#retainSubscription();
      return { channel, close: () => {
        release();
        void Promise.resolve().then(() => this.options.database.removeChannel(channel)).catch(() => {});
      } };
    }, options, this.#clock, this.#retry, this.options.workspaceStream);
  }

  #retainSubscription(): () => void {
    if (++this.#subscriptions === 1) this.#scheduleRefresh();
    let active = true;
    return () => {
      if (!active) return;
      active = false;
      if (--this.#subscriptions === 0) {
        this.#cancelRefresh?.();
        this.#cancelRefresh = undefined;
        this.#refreshAttempt = 0;
      }
    };
  }

  #authorize(force = false, signal?: AbortSignal): Promise<void> {
    const pending = this.#auth.catch(() => {}).then(async () => {
      signal?.throwIfAborted();
      const token = await this.options.tokens.databaseToken(force ? { force: true } : undefined);
      signal?.throwIfAborted();
      if (typeof token.token !== 'string' || !token.token || !Number.isFinite(token.refreshAt) || !Number.isFinite(token.expiresAt)
        || token.refreshAt > token.expiresAt || token.expiresAt <= this.#clock.now()) throw new StoredWireError('unavailable');
      const previous = this.#token;
      if (token.token !== previous?.token) await this.options.database.realtime.setAuth(token.token);
      this.#token = token;
      if (token.refreshAt !== previous?.refreshAt) {
        this.#refreshAttempt = 0;
        this.#scheduleRefresh();
      }
    });
    this.#auth = pending;
    return pending;
  }

  #scheduleRefresh(delay?: number): void {
    this.#cancelRefresh?.();
    this.#cancelRefresh = undefined;
    if (this.#subscriptions === 0 || !this.#token) return;
    const remaining = this.#token.refreshAt - this.#clock.now();
    const lead = Math.min(1_000, Math.max(1, Math.floor(remaining / 2)));
    this.#cancelRefresh = this.#clock.setTimeout(() => {
      this.#cancelRefresh = undefined;
      void this.#authorize(true).catch(() => {}).then(() => {
        if (!this.#cancelRefresh && this.#subscriptions > 0) this.#scheduleRefresh(retryDelay(this.#refreshAttempt++, this.#retry));
      });
    }, Math.min(2_147_483_647, Math.max(0, delay ?? remaining - lead)));
  }

  #rpc<Name extends DatabaseFunction, T>(name: Name, args: ClientDatabaseFunctionArgs[Name], parse: (data: unknown) => T, caller?: AbortSignal): Promise<T> {
    return this.#request(caller, async (force, signal) => {
      await this.#authorize(force, signal);
      signal.throwIfAborted();
      const { data, error, status } = await this.options.database.rpc(name, args);
      if (error != null || (status !== undefined && status >= 400)) throw databaseError(error, status);
      return parse(data);
    });
  }

  #http<T>(path: string, request: { method: 'GET' | 'POST'; body?: string }, parse: (data: unknown) => T, caller?: AbortSignal): Promise<T> {
    return this.#request(caller, async (force, signal) => {
      const token = await this.options.tokens.accessToken(force ? { force: true } : undefined);
      signal.throwIfAborted();
      const response = await this.options.api.fetch(`${this.#origin}${path}`, {
        ...request, redirect: 'error', signal,
        headers: { authorization: `Bearer ${token}`, accept: 'application/json',
          ...(request.body === undefined ? {} : { 'content-type': 'application/json' }) },
      });
      if (signal.aborted || response.status === 401 || response.status >= 500) {
        cancelBody(response);
        signal.throwIfAborted();
        throw new StoredWireError(response.status === 401 ? 'unauthorized' : 'unavailable');
      }
      if (path === WORKSPACE_STREAM_PATHS.viewerToken && (response.status === 403 || response.status === 404)) {
        cancelBody(response);
        throw new StoredWireError(response.status === 403 ? 'forbidden' : 'not_found');
      }
      const data = await readJson(response, this.#maxReplyBytes, signal);
      if (!response.ok) throw apiError(data, response.status);
      return parse(data);
    });
  }

  /** One deadline covers the token, the call and its single repeat after an unauthorized reply. */
  async #request<T>(caller: AbortSignal | undefined, run: (force: boolean, signal: AbortSignal) => Promise<T>): Promise<T> {
    const deadline = new AbortController();
    const signal = caller ? AbortSignal.any([caller, deadline.signal]) : deadline.signal;
    const cancel = this.#clock.setTimeout(() => deadline.abort(new StoredWireError('unavailable')), this.#requestTimeoutMs);
    try {
      return await untilAborted(signal, async () => {
        try { return await run(false, signal); }
        catch (error) {
          if (!(error instanceof StoredWireError) || error.code !== 'unauthorized') throw error;
          signal.throwIfAborted();
          return run(true, signal);
        }
      });
    } catch (error) {
      signal.throwIfAborted();
      throw error instanceof StoredWireError ? error : new StoredWireError('unavailable');
    } finally { cancel(); }
  }
}

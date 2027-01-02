import type { SupabaseClientOptions } from '@supabase/supabase-js';
import { DatabaseWire, StoredWireError, type DatabaseWireClient, type DatabaseWireOptions, type DatabaseWorkspaceOptions,
  type DatabaseWireTokenSource, type StoredSubscription, type StoredWire, type StoredWireHandlers, type WorkspaceTransport } from '@felan-ai/session-client';
import { sameAccount, type AccountIdentity } from './account/api.js';
import { FelanAccountError } from './account/error.js';
import type { FelanAccount } from './account/index.js';

interface StoredDatabaseClient extends DatabaseWireClient {
  realtime: DatabaseWireClient['realtime'] & { disconnect(): void };
}

interface StoredConnectionOptions {
  clientFactory?: (url: string, key: string, options: SupabaseClientOptions<'public'>) => StoredDatabaseClient;
  fetch?: typeof fetch;
}

let supabase: Promise<typeof import('@supabase/supabase-js')> | undefined;

async function loadClientFactory() {
  const { createClient } = await (supabase ??= import('@supabase/supabase-js').catch(() => {
    supabase = undefined;
    throw new StoredWireError('unavailable');
  }));
  return createClient;
}

function accountError(error: unknown): StoredWireError {
  if (error instanceof FelanAccountError) {
    switch (error.kind) {
      case 'signed_out': return new StoredWireError('unauthorized');
      case 'unsupported': return new StoredWireError('unsupported');
      case 'denied': return new StoredWireError('forbidden');
      case 'rate_limited': return new StoredWireError('rate_limited');
    }
  }
  return new StoredWireError('unavailable');
}

class ConnectedWire extends DatabaseWire {
  #subscriptions = new Set<StoredSubscription>();

  constructor(private readonly connectionOptions: DatabaseWireOptions & { database: StoredDatabaseClient }, private readonly signal: AbortSignal) {
    super(connectionOptions);
    if (signal.aborted) this.#close();
    else signal.addEventListener('abort', () => this.#close(), { once: true });
  }

  override subscribe(session: string, handlers: StoredWireHandlers): StoredSubscription {
    if (this.signal.aborted) throw new StoredWireError('unauthorized');
    const subscription = super.subscribe(session, handlers);
    const managed = {
      setWatching: subscription.setWatching,
      close: () => { if (this.#subscriptions.delete(managed)) subscription.close(); },
    };
    this.#subscriptions.add(managed);
    return managed;
  }

  override workspaceTransport(options: DatabaseWorkspaceOptions): WorkspaceTransport {
    const transport = super.workspaceTransport(options);
    return {
      get features() { return transport.features; },
      connect: (handlers, signal) => {
        const lifetime = AbortSignal.any([signal, this.signal]);
        if (lifetime.aborted) { handlers.state('offline'); return; }
        transport.connect(handlers, lifetime);
        if (lifetime.aborted) handlers.state('offline');
        else lifetime.addEventListener('abort', () => handlers.state('offline'), { once: true });
      },
      send: (request, signal) => transport.send(request, signal),
    };
  }

  #close(): void {
    for (const subscription of this.#subscriptions) subscription.close();
    try { this.connectionOptions.database.realtime.disconnect(); } catch { /* The transport can fail after subscriptions have already closed. */ }
  }
}

interface Connection {
  identity: AccountIdentity;
  abort: AbortController;
  wire: Promise<ConnectedWire>;
}

export class StoredConnection {
  #connection: Connection | undefined;
  #generation = 0;

  constructor(private readonly account: Pick<FelanAccount, 'current' | 'databaseToken' | 'accessToken'>, private readonly options: StoredConnectionOptions = {}) {}

  async connect(): Promise<StoredWire> {
    const generation = this.#generation;
    const identity = await this.account.current();
    if (generation !== this.#generation) throw new StoredWireError('unauthorized');
    if (this.#connection && !sameAccount(this.#connection.identity, identity)) this.#closeCurrent();
    if (!identity) throw new StoredWireError('unauthorized');
    if (!this.#connection) {
      const abort = new AbortController();
      const wire = this.#open(identity, abort).catch(error => {
        if (this.#connection?.abort === abort) this.#connection = undefined;
        abort.abort();
        throw error;
      });
      this.#connection = { identity, abort, wire };
    }
    return this.#connection.wire;
  }

  async close(): Promise<void> {
    this.#generation++;
    this.#closeCurrent();
  }

  #closeCurrent(): void {
    const connection = this.#connection;
    this.#connection = undefined;
    connection?.abort.abort();
  }

  async #open(identity: AccountIdentity, abort: AbortController): Promise<ConnectedWire> {
    const verifyAccount = async () => {
      if (!abort.signal.aborted && sameAccount(identity, await this.account.current()) && !abort.signal.aborted) return;
      if (this.#connection?.abort === abort) this.#closeCurrent();
      throw new StoredWireError('unauthorized');
    };
    const scoped = async <T>(read: () => Promise<T>): Promise<T> => {
      await verifyAccount();
      let token;
      try { token = await read(); }
      catch (error) { await verifyAccount(); throw accountError(error); }
      await verifyAccount();
      return token;
    };
    const readDatabaseToken = (options?: { force?: boolean }) => scoped(() => this.account.databaseToken(options));
    const { token: initial, supabase: { url, publishableKey } } = await readDatabaseToken();
    const databaseToken = async (options?: { force?: boolean }) => {
      const token = await readDatabaseToken(options);
      if (token.supabase.url !== url || token.supabase.publishableKey !== publishableKey) {
        if (this.#connection?.abort === abort) this.#closeCurrent();
        throw new StoredWireError('unavailable');
      }
      return token;
    };
    const tokens: DatabaseWireTokenSource = { databaseToken, accessToken: options => scoped(() => this.account.accessToken(options)) };
    const createClient: NonNullable<StoredConnectionOptions['clientFactory']> = this.options.clientFactory ?? await loadClientFactory();
    await verifyAccount();
    const fetcher: typeof fetch = (input, init) => {
      const caller = init?.signal ?? (input instanceof Request ? input.signal : undefined);
      const signal = caller ? AbortSignal.any([caller, abort.signal]) : abort.signal;
      signal.throwIfAborted();
      return (this.options.fetch ?? fetch)(input, { ...init, signal, redirect: 'error' });
    };
    // Supabase calls accessToken during construction to seed Realtime before any RPC.
    let initialToken: string | undefined = initial;
    const config: SupabaseClientOptions<'public'> = {
      accessToken: async () => initialToken ?? (await databaseToken()).token,
      auth: { persistSession: false, autoRefreshToken: false, detectSessionInUrl: false },
      realtime: { heartbeatIntervalMs: 25_000 },
      global: { fetch: fetcher },
    };
    try {
      const client = createClient(url, publishableKey, config);
      const wire: ConnectedWire = new ConnectedWire({ database: client, api: { origin: identity.apiUrl, fetch: fetcher }, tokens,
        workspaceStream: {
          createConnection: async (stream, signal) => {
            signal.throwIfAborted();
            await verifyAccount();
            signal.throwIfAborted();
            let token = stream.token;
            const client = createClient(stream.url, stream.key, { ...config, accessToken: async () => token });
            return {
              channel: (topic, options) => client.channel(topic, options),
              removeChannel: channel => client.removeChannel(channel),
              realtime: { setAuth: next => { token = next; return client.realtime.setAuth(next); } },
              close: () => client.realtime.disconnect(),
            };
          },
          renew: (channel, signal) => wire.renewWorkspaceStreamToken(channel, signal),
        },
      }, abort.signal);
      return wire;
    } catch { throw new StoredWireError('unavailable'); }
    finally { initialToken = undefined; }
  }
}

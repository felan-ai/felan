import { isIPv4 } from 'node:net';
import { hostname } from 'node:os';
import {
  CLIENT_API_PATHS, LIMITS, PROTOCOL_VERSION, clientDevicePath, parseClientApiError, parseClientDatabaseTokenRequest,
  parseClientDatabaseTokenResponse, parseClientDevicesPage,
  parseClientSessionsPage, parseClientSignInError, parseClientSignInGrant, parseClientSignInPollRequest,
  parseClientSignInStartRequest, parseClientSignInStartResponse, parseClientSignOutRequest, parseClientTokenError,
  parseClientTokenRefreshRequest, parseClientTokenResponse, type ClientDatabaseTokenResponse, type ClientDevice, type ClientSessionSummary, type ClientSignInGrant,
  type ClientSignInStartRequest, type ClientSignInStartResponse, type HostTokenRequest,
} from '@felan-ai/session-protocol';
import { AccountApi, apiOrigin, parsed, retryAfter, sameAccount, type AccountIdentity, type AccountResponse } from './api.js';
import { FelanAccountError } from './error.js';
import { AccountStore, type StoredSignIn } from './store.js';

export interface FelanAccountOptions {
  agentDir: string;
  client: ClientSignInStartRequest['client'];
  deviceName?: string;
  fetch?: typeof fetch;
  now?: () => number;
  requestTimeoutMs?: number;
}

type SignInResult = Pick<ClientSignInGrant, 'user' | 'machine'>;
const unsupportedStatuses = [404, 405, 501];

interface DatabaseTokenCache extends AccountIdentity {
  token?: ClientDatabaseTokenResponse;
  pending?: Promise<ClientDatabaseTokenResponse> | undefined;
}

export interface PendingSignIn {
  readonly userCode: string;
  readonly verificationUri: string;
  readonly verificationUriComplete: string;
  readonly expiresAt: number;
  wait(): Promise<SignInResult>;
  cancel(): void;
}

export class FelanAccount {
  #store: AccountStore;
  #api: AccountApi;
  #now: () => number;
  #database: DatabaseTokenCache | undefined;

  constructor(private readonly options: FelanAccountOptions) {
    this.#store = new AccountStore(options.agentDir);
    this.#api = new AccountApi(options.fetch ?? fetch, options.requestTimeoutMs ?? 15_000);
    this.#now = options.now ?? Date.now;
  }

  async current(): Promise<{ apiUrl: string; user: ClientSignInGrant['user'] } | undefined> {
    const signIn = await this.#readSignIn();
    return signIn ? { apiUrl: signIn.apiUrl, user: signIn.user } : undefined;
  }

  async accessToken(options: { force?: boolean } = {}): Promise<string> {
    return (await this.#access(options)).accessToken;
  }

  async databaseToken(options: { force?: boolean } = {}): Promise<ClientDatabaseTokenResponse> {
    const previous = this.#database;
    const pending = previous?.pending;
    const signIn = (await this.#store.read())?.signIn;
    this.#forgetChangedSignIn(signIn);
    if (!signIn) throw new FelanAccountError('signed_out');
    const cache = this.#database ??= { apiUrl: signIn.apiUrl, user: { id: signIn.user.id } };
    if (!options.force && cache.token && this.#now() < cache.token.refreshAt) return structuredClone(cache.token);
    // The exchange can finish while this caller reads the sign-in file.
    const exchange = (cache === previous ? pending : undefined)
      ?? (cache.pending ??= this.#exchangeDatabaseToken(cache).finally(() => { cache.pending = undefined; }));
    const token = await exchange;
    if (this.#database !== cache) throw new FelanAccountError('signed_out');
    return structuredClone(token);
  }

  async startSignIn(options: { apiUrl: string; machine?: HostTokenRequest }): Promise<PendingSignIn> {
    const apiUrl = apiOrigin(options.apiUrl);
    const device = await this.#store.locked(async file => file.device);
    const body = parsed(parseClientSignInStartRequest, {
      protocol: PROTOCOL_VERSION, device: { id: device.id, name: this.options.deviceName ?? hostname() },
      client: this.options.client, ...(options.machine ? { machine: options.machine } : {}),
    });
    const response = await this.#api.send(apiUrl, CLIENT_API_PATHS.signInStart, { method: 'POST', body });
    if (response.status !== 200) {
      const code = errorCode(parseClientSignInError, response.body);
      throw new FelanAccountError(unsupportedStatuses.includes(response.status) ? 'unsupported'
        : response.status === 426 || code === 'unsupported_schema' ? 'update_required'
          : response.status === 429 || code === 'rate_limited' ? 'rate_limited' : code === 'access_denied' ? 'denied' : 'unavailable');
    }
    const start = parsed(parseClientSignInStartResponse, response.body);
    if (start.expiresAt <= this.#now()) throw new FelanAccountError('expired');
    const controller = new AbortController();
    let waiting: Promise<SignInResult> | undefined;
    return {
      userCode: start.userCode, verificationUri: start.verificationUri, verificationUriComplete: start.verificationUriComplete, expiresAt: start.expiresAt,
      wait: () => waiting ??= this.#wait(apiUrl, device.id, body.machine !== undefined, start, controller.signal),
      cancel: () => controller.abort(),
    };
  }

  async *sessionPages(limit: number = LIMITS.pageEntries, signal?: AbortSignal): AsyncGenerator<ClientSessionSummary[]> {
    const seen = new Set<string>();
    let cursor: string | undefined;
    for (;;) {
      const query = new URLSearchParams({ limit: String(limit), ...(cursor === undefined ? {} : { cursor }) });
      const response = await this.#authenticated(`${CLIENT_API_PATHS.sessions}?${query}`, signal ? { signal } : {});
      this.#check(response);
      const page = parsed(parseClientSessionsPage, response.body);
      yield page.sessions;
      if (page.cursor === undefined || seen.has(page.cursor)) return;
      seen.add(page.cursor);
      cursor = page.cursor;
    }
  }

  async devices(): Promise<ClientDevice[]> {
    const response = await this.#authenticated(CLIENT_API_PATHS.devices);
    this.#check(response);
    return parsed(parseClientDevicesPage, response.body).devices;
  }

  async deviceId(): Promise<string | undefined> {
    return (await this.#store.read())?.device.id;
  }

  async clearSignIn(): Promise<void> {
    await this.#store.locked(async (file, lock) => {
      await this.#store.write({ version: 1, device: file.device }, lock);
      this.#database = undefined;
    });
  }

  async revokeDevice(id: string, options: { ignoreNotFound?: boolean } = {}): Promise<void> {
    const path = parsed(clientDevicePath, id);
    const response = await this.#authenticated(path, { method: 'DELETE' });
    if (options.ignoreNotFound && response.status === 404) return;
    this.#check(response, 204);
  }

  async signOut(): Promise<void> {
    await this.#store.locked(async (file, lock) => {
      try {
        if (file.signIn) {
          await this.#api.send(file.signIn.apiUrl, CLIENT_API_PATHS.signOut, {
            method: 'POST', body: parsed(parseClientSignOutRequest, { refreshToken: file.signIn.refreshToken }),
          });
        }
      } catch { /* Local sign-out must still remove tokens when the server cannot be reached. */ }
      await this.#store.write({ version: 1, device: file.device }, lock);
      this.#database = undefined;
    });
  }

  async #readSignIn(): Promise<StoredSignIn | undefined> {
    const signIn = (await this.#store.read())?.signIn;
    this.#forgetChangedSignIn(signIn);
    return signIn;
  }

  #forgetChangedSignIn(signIn: StoredSignIn | undefined): void {
    if (this.#database && !sameAccount(this.#database, signIn)) this.#database = undefined;
  }

  async #exchangeDatabaseToken(cache: DatabaseTokenCache): Promise<ClientDatabaseTokenResponse> {
    const body = parsed(parseClientDatabaseTokenRequest, { protocol: PROTOCOL_VERSION });
    const response = await this.#authenticated(CLIENT_API_PATHS.databaseToken, { method: 'POST', body }, cache);
    if (unsupportedStatuses.includes(response.status)) throw new FelanAccountError('unsupported');
    this.#check(response);
    const token = parsed(parseClientDatabaseTokenResponse, response.body);
    const { protocol, hostname } = new URL(token.supabase.url);
    if (protocol === 'http:' && !cache.apiUrl.startsWith('http:') && hostname !== 'localhost' && hostname !== '[::1]'
      && !(isIPv4(hostname) && hostname.startsWith('127.'))) throw new FelanAccountError('unavailable');
    if (token.user.id.toLowerCase() !== cache.user.id.toLowerCase() || token.expiresAt <= this.#now()) throw new FelanAccountError('unavailable');
    const current = await this.#readSignIn();
    if (this.#database !== cache || !sameAccount(cache, current)) throw new FelanAccountError('signed_out');
    cache.token = token;
    return token;
  }

  async #wait(apiUrl: string, deviceId: string, requestedMachine: boolean, start: ClientSignInStartResponse, signal: AbortSignal): Promise<SignInResult> {
    let interval = start.interval * 1_000;
    let delay = interval;
    for (;;) {
      await pause(Math.max(0, Math.min(delay, start.expiresAt - this.#now())), signal);
      if (this.#now() >= start.expiresAt) throw new FelanAccountError('expired');
      let response: AccountResponse;
      try {
        response = await this.#api.send(apiUrl, CLIENT_API_PATHS.signInPoll, {
          method: 'POST', body: parsed(parseClientSignInPollRequest, { deviceCode: start.deviceCode }), signal,
          timeoutMs: Math.min(this.#api.timeoutMs, start.expiresAt - this.#now()),
        });
      } catch (error) {
        if (signal.aborted) throw new FelanAccountError('cancelled');
        if (!(error instanceof FelanAccountError) || error.kind !== 'unavailable') throw error;
        delay = interval;
        continue;
      }
      if (signal.aborted) throw new FelanAccountError('cancelled');
      if (this.#now() >= start.expiresAt) throw new FelanAccountError('expired');
      if (response.status === 200) {
        const grant = parsed(parseClientSignInGrant, response.body);
        if (grant.device.id !== deviceId || grant.expiresAt <= this.#now() || grant.machine && !requestedMachine) throw new FelanAccountError('unavailable');
        await this.#store.locked(async (file, lock) => {
          if (signal.aborted) throw new FelanAccountError('cancelled');
          if (file.device.id !== deviceId) throw new FelanAccountError('unavailable');
          await this.#store.write({ version: 1, device: file.device, signIn: {
            apiUrl, user: grant.user, accessToken: grant.accessToken, expiresAt: grant.expiresAt, refreshToken: grant.refreshToken,
          } }, lock, signal);
          this.#database = undefined;
        });
        return { user: grant.user, ...(grant.machine ? { machine: grant.machine } : {}) };
      }
      const code = errorCode(parseClientSignInError, response.body);
      if (unsupportedStatuses.includes(response.status)) throw new FelanAccountError('unsupported');
      if (response.status === 426) throw new FelanAccountError('update_required');
      const retry = retryAfter(response.headers, this.#now());
      if (response.status < 500) {
        switch (code) {
          case 'authorization_pending': case 'rate_limited': break;
          case 'slow_down': interval += 5_000; break;
          case 'access_denied': throw new FelanAccountError('denied');
          case 'expired_token': throw new FelanAccountError('expired');
          case 'unsupported_schema': throw new FelanAccountError('update_required');
          default: if (response.status !== 429) throw new FelanAccountError('unavailable');
        }
      }
      delay = Math.max(interval, retry ?? 0);
    }
  }

  async #access({ expected, rejected, force }: { expected?: AccountIdentity | undefined; rejected?: StoredSignIn; force?: boolean } = {}): Promise<StoredSignIn> {
    const requireSignIn = (signIn: StoredSignIn | undefined) => {
      if (!signIn || expected && !sameAccount(expected, signIn)) throw new FelanAccountError('signed_out');
      return signIn;
    };
    const stored = requireSignIn(await this.#readSignIn());
    const stale = force ? stored : rejected;
    const reusable = (signIn: StoredSignIn) => signIn.expiresAt - this.#now() >= 60_000 && (!stale
      || signIn.accessToken !== stale.accessToken || signIn.refreshToken !== stale.refreshToken);
    if (reusable(stored)) return stored;
    return this.#store.locked(async (file, lock) => {
      this.#forgetChangedSignIn(file.signIn);
      const signIn = requireSignIn(file.signIn);
      if (reusable(signIn)) return signIn;
      const response = await this.#api.send(signIn.apiUrl, CLIENT_API_PATHS.token, {
        method: 'POST', body: parsed(parseClientTokenRefreshRequest, { refreshToken: signIn.refreshToken }),
      });
      if (response.status !== 200) {
        const code = errorCode(parseClientTokenError, response.body);
        if (response.status >= 500) throw new FelanAccountError('unavailable');
        if (response.status === 426) throw new FelanAccountError('update_required');
        if (code === 'invalid_grant') {
          await this.#store.write({ version: 1, device: file.device }, lock);
          this.#database = undefined;
          throw new FelanAccountError('signed_out');
        }
        throw new FelanAccountError(response.status === 429 || code === 'rate_limited' ? 'rate_limited' : 'unavailable');
      }
      const token = parsed(parseClientTokenResponse, response.body);
      if (token.expiresAt <= this.#now()) throw new FelanAccountError('unavailable');
      const updated = { ...signIn, ...token };
      await this.#store.write({ ...file, signIn: updated }, lock);
      return updated;
    });
  }

  async #authenticated(path: string, options: { method?: string; body?: unknown; signal?: AbortSignal } = {}, expected?: AccountIdentity): Promise<AccountResponse> {
    const signIn = await this.#access({ expected });
    const response = await this.#api.send(signIn.apiUrl, path, { ...options, token: signIn.accessToken });
    if (response.status !== 401) return response;
    const refreshed = await this.#access({ expected: signIn, rejected: signIn });
    return this.#api.send(refreshed.apiUrl, path, { ...options, token: refreshed.accessToken });
  }

  #check(response: AccountResponse, success = 200): void {
    if (response.status === success) return;
    const code = errorCode(parseClientApiError, response.body);
    throw new FelanAccountError(response.status === 426 ? 'update_required' : response.status === 401 || code === 'unauthorized' ? 'signed_out'
      : response.status === 403 || code === 'forbidden' ? 'denied' : response.status === 429 || code === 'rate_limited' ? 'rate_limited' : 'unavailable');
  }
}

function errorCode(parse: (value: unknown) => { code: string }, value: unknown): string | undefined {
  try { return parse(value).code; } catch { return undefined; }
}

function pause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    const cancel = () => { clearTimeout(timer); reject(new FelanAccountError('cancelled')); };
    const timer = setTimeout(() => { signal.removeEventListener('abort', cancel); resolve(); }, ms);
    signal.addEventListener('abort', cancel, { once: true });
    if (signal.aborted) cancel();
  });
}

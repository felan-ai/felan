import { hostname } from 'node:os';
import {
  CLIENT_API_PATHS, LIMITS, PROTOCOL_VERSION, clientDevicePath, parseClientApiError, parseClientDevicesPage,
  parseClientSessionsPage, parseClientSignInError, parseClientSignInGrant, parseClientSignInPollRequest,
  parseClientSignInStartRequest, parseClientSignInStartResponse, parseClientSignOutRequest, parseClientTokenError,
  parseClientTokenRefreshRequest, parseClientTokenResponse, parseHostPairingApproveError, parseHostPairingApproveRequest,
  parseHostPairingApproveResponse, type ClientDevice, type ClientSessionSummary, type ClientSignInGrant,
  type ClientSignInStartRequest, type ClientSignInStartResponse,
} from '@felan-ai/session-protocol';
import { AccountApi, apiOrigin, parsed, retryAfter, type AccountResponse } from './api.js';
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

type SignInResult = { user: ClientSignInGrant['user']; pairingGrant?: NonNullable<ClientSignInGrant['pairing']> };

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

  constructor(private readonly options: FelanAccountOptions) {
    this.#store = new AccountStore(options.agentDir);
    this.#api = new AccountApi(options.fetch ?? fetch, options.requestTimeoutMs ?? 15_000);
    this.#now = options.now ?? Date.now;
  }

  async current(): Promise<{ apiUrl: string; user: ClientSignInGrant['user'] } | undefined> {
    const signIn = (await this.#store.read())?.signIn;
    return signIn ? { apiUrl: signIn.apiUrl, user: signIn.user } : undefined;
  }

  async startSignIn(options: { apiUrl: string; pairing: boolean }): Promise<PendingSignIn> {
    const apiUrl = apiOrigin(options.apiUrl);
    const device = await this.#store.locked(async file => file.device);
    const body = parsed(parseClientSignInStartRequest, {
      protocol: PROTOCOL_VERSION, device: { id: device.id, name: this.options.deviceName ?? hostname() },
      client: this.options.client, pairing: options.pairing,
    });
    const response = await this.#api.send(apiUrl, CLIENT_API_PATHS.signInStart, { method: 'POST', body });
    if (response.status !== 200) {
      const code = errorCode(parseClientSignInError, response.body);
      throw new FelanAccountError([404, 405, 501].includes(response.status) ? 'unsupported'
        : response.status === 426 || code === 'unsupported_schema' ? 'update_required'
          : response.status === 429 || code === 'rate_limited' ? 'rate_limited' : code === 'access_denied' ? 'denied' : 'unavailable');
    }
    const start = parsed(parseClientSignInStartResponse, response.body);
    if (start.expiresAt <= this.#now()) throw new FelanAccountError('expired');
    const controller = new AbortController();
    let waiting: Promise<SignInResult> | undefined;
    return {
      userCode: start.userCode, verificationUri: start.verificationUri, verificationUriComplete: start.verificationUriComplete, expiresAt: start.expiresAt,
      wait: () => waiting ??= this.#wait(apiUrl, device.id, options.pairing, start, controller.signal),
      cancel: () => controller.abort(),
    };
  }

  async approvePairing(options: { userCode: string; grant: string }): Promise<{ teamId: string }> {
    const body = parsed(parseHostPairingApproveRequest, options);
    const response = await this.#authenticated(CLIENT_API_PATHS.pairingApprove, { method: 'POST', body });
    if (response.status === 200) return parsed(parseHostPairingApproveResponse, response.body).host;
    const code = errorCode(parseHostPairingApproveError, response.body);
    throw new FelanAccountError(response.status === 426 ? 'update_required' : response.status === 429 || code === 'rate_limited' ? 'rate_limited'
      : code === 'expired_token' ? 'expired' : response.status === 401 || code === 'unauthorized' ? 'signed_out'
        : code === 'invalid_grant' || code === 'not_found' ? 'denied' : 'unavailable');
  }

  async *sessionPages(): AsyncGenerator<ClientSessionSummary[]> {
    const seen = new Set<string>();
    let cursor: string | undefined;
    for (;;) {
      const query = new URLSearchParams({ limit: String(LIMITS.pageEntries), ...(cursor === undefined ? {} : { cursor }) });
      const response = await this.#authenticated(`${CLIENT_API_PATHS.sessions}?${query}`);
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

  async revokeDevice(id: string): Promise<void> {
    const path = parsed(clientDevicePath, id);
    const response = await this.#authenticated(path, { method: 'DELETE' });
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
    });
  }

  async #wait(apiUrl: string, deviceId: string, pairing: boolean, start: ClientSignInStartResponse, signal: AbortSignal): Promise<SignInResult> {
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
        if (grant.device.id !== deviceId || grant.expiresAt <= this.#now() || grant.pairing && !pairing) throw new FelanAccountError('unavailable');
        await this.#store.locked(async (file, lock) => {
          if (signal.aborted) throw new FelanAccountError('cancelled');
          if (file.device.id !== deviceId) throw new FelanAccountError('unavailable');
          await this.#store.write({ version: 1, device: file.device, signIn: {
            apiUrl, user: grant.user, accessToken: grant.accessToken, expiresAt: grant.expiresAt, refreshToken: grant.refreshToken,
          } }, lock, signal);
        });
        return { user: grant.user, ...(grant.pairing ? { pairingGrant: grant.pairing } : {}) };
      }
      const code = errorCode(parseClientSignInError, response.body);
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

  async #access(rejected?: StoredSignIn): Promise<StoredSignIn> {
    const reusable = (signIn: StoredSignIn) => signIn.expiresAt - this.#now() >= 60_000 && (!rejected
      || signIn.accessToken !== rejected.accessToken || signIn.refreshToken !== rejected.refreshToken || signIn.apiUrl !== rejected.apiUrl);
    const stored = (await this.#store.read())?.signIn;
    if (!stored) throw new FelanAccountError('signed_out');
    if (reusable(stored)) return stored;
    return this.#store.locked(async (file, lock) => {
      const signIn = file.signIn;
      if (!signIn) throw new FelanAccountError('signed_out');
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

  async #authenticated(path: string, options: { method?: string; body?: unknown } = {}): Promise<AccountResponse> {
    const signIn = await this.#access();
    const response = await this.#api.send(signIn.apiUrl, path, { ...options, token: signIn.accessToken });
    if (response.status !== 401) return response;
    const refreshed = await this.#access(signIn);
    if (refreshed.apiUrl !== signIn.apiUrl || refreshed.user.id !== signIn.user.id) throw new FelanAccountError('signed_out');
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

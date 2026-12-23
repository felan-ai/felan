import { FelanAccountError } from './error.js';

export interface AccountIdentity { apiUrl: string; user: { id: string } }

export function sameAccount(left: AccountIdentity, right: AccountIdentity | undefined): boolean {
  return left.apiUrl === right?.apiUrl && left.user.id.toLowerCase() === right.user.id.toLowerCase();
}

export function apiOrigin(value: string): string {
  try {
    const url = new URL(value);
    if (!['http:', 'https:'].includes(url.protocol) || !url.hostname || url.username || url.password
      || url.pathname !== '/' || value.includes('?') || value.includes('#') || value.includes('fln_pat_')
      || /[\\\s\u0000-\u001f\u007f-\u009f]/u.test(value)) throw new Error();
    return url.origin;
  } catch { throw new FelanAccountError('unavailable'); }
}

export function parsed<T, V>(parse: (value: V) => T, value: V): T {
  try { return parse(value); }
  catch { throw new FelanAccountError('unavailable'); }
}

export interface AccountResponse { status: number; headers: Headers; body: unknown }

export class AccountApi {
  constructor(private readonly fetcher: typeof fetch, readonly timeoutMs: number) {
    if (!Number.isSafeInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 2_147_483_647) throw new FelanAccountError('unavailable');
  }

  async send(apiUrl: string, path: string, options: { method?: string; body?: unknown; token?: string; signal?: AbortSignal; timeoutMs?: number } = {}): Promise<AccountResponse> {
    const controller = new AbortController();
    const cancel = () => controller.abort();
    options.signal?.addEventListener('abort', cancel, { once: true });
    if (options.signal?.aborted) cancel();
    const timeout = setTimeout(cancel, options.timeoutMs ?? this.timeoutMs);
    let interrupt: () => void = () => {};
    const aborted = new Promise<never>((_resolve, reject) => {
      interrupt = () => reject(new FelanAccountError(options.signal?.aborted ? 'cancelled' : 'unavailable'));
      controller.signal.addEventListener('abort', interrupt, { once: true });
      if (controller.signal.aborted) interrupt();
    });
    try {
      return await Promise.race([aborted, (async () => {
        if (controller.signal.aborted) throw new FelanAccountError('cancelled');
        const response = await this.fetcher(`${apiUrl}${path}`, {
          method: options.method ?? 'GET', redirect: 'error', signal: controller.signal,
          headers: { Accept: 'application/json', ...(options.body === undefined ? {} : { 'Content-Type': 'application/json' }),
            ...(options.token === undefined ? {} : { Authorization: `Bearer ${options.token}` }) },
          ...(options.body === undefined ? {} : { body: JSON.stringify(options.body) }),
        });
        return { status: response.status, headers: response.headers, body: response.status === 204 ? undefined : await response.json().catch(() => undefined) };
      })()]);
    } catch { throw new FelanAccountError(options.signal?.aborted ? 'cancelled' : 'unavailable'); }
    finally {
      clearTimeout(timeout);
      options.signal?.removeEventListener('abort', cancel);
      controller.signal.removeEventListener('abort', interrupt);
    }
  }
}

export function retryAfter(headers: Headers, now: number): number | undefined {
  const value = headers.get('Retry-After');
  if (!value) return;
  const ms = /^\d+(?:\.\d+)?$/u.test(value) ? Number(value) * 1_000 : Date.parse(value) - now;
  return Number.isFinite(ms) ? Math.min(60_000, Math.max(0, ms)) : undefined;
}

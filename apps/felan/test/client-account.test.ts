import { mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile } from 'node:fs/promises';
import * as fs from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { CLIENT_API_PATHS, LIMITS, PROTOCOL_VERSION, type ClientDatabaseTokenResponse, type ClientSignInGrant } from '@felan-ai/session-protocol';
import { FelanAccount } from '../src/client/account/index.js';
import { FelanAccountError } from '../src/client/account/error.js';
import { remoteRegistration } from './client-fixtures.js';

vi.mock('node:fs/promises', async importOriginal => {
  const actual = await importOriginal<typeof import('node:fs/promises')>();
  return { ...actual, open: vi.fn(actual.open), rename: vi.fn(actual.rename) };
});

const roots: string[] = [];
afterEach(async () => {
  vi.useRealTimers(); vi.restoreAllMocks();
  await Promise.all(roots.splice(0).map(path => rm(path, { recursive: true, force: true })));
});

const origin = 'https://app.felan.test';
const deviceId = '12345678-1234-1234-1234-123456789abc';
const user = { id: '22345678-1234-1234-1234-123456789abc', email: 'fixture@example.test', name: 'Fixture' };
const teamId = '32345678-1234-1234-1234-123456789abc';
const hostId = '42345678-1234-1234-1234-123456789abc';
const accessToken = 'synthetic-access-secret';
const refreshToken = 'synthetic-refresh-secret';
const credential = 'fln_pat_synthetic_machine_credential';
const machine = { credential, host: { id: hostId, teamId } };
const deviceCode = 'd'.repeat(43);
const client = { kind: 'tui', version: 'fixture' } as const;
const session = { session: '52345678-1234-1234-1234-123456789abc', host: { id: hostId, name: 'Workstation', kind: 'workstation', teamId },
  title: 'Example', directory: 'project', state: 'open', runState: 'idle', updatedAt: 1_800_000_000_000 };

function reply(body: unknown, status = 200, headers?: HeadersInit): Response {
  return new Response(status === 204 ? null : JSON.stringify(body), { status, headers });
}
function error(code: string, status = 400, headers?: HeadersInit): Response {
  return reply({ code, message: `${accessToken} ${refreshToken} ${credential} ${deviceCode}` }, status, headers);
}
function body(init?: RequestInit): Record<string, any> { return JSON.parse(String(init?.body)); }

async function fixture(options: { seed?: boolean; expiresIn?: number; timeoutMs?: number } = {}) {
  const root = await mkdtemp(join(tmpdir(), 'felan-account-')); roots.push(root);
  const agentDir = join(root, 'agent'); const path = join(agentDir, 'sign-in.json');
  const clock = { value: 1_800_000_000_000 };
  const start = { deviceCode, userCode: 'BCDF-GHJK', verificationUri: `${origin}/sign-in`,
    verificationUriComplete: `${origin}/sign-in?code=BCDF-GHJK`, interval: 1, expiresAt: clock.value + 120_000 };
  const grant: ClientSignInGrant = { accessToken, refreshToken, expiresAt: clock.value + 3_600_000, user, device: { id: deviceId } };
  const stored = { version: 1, device: { id: deviceId }, signIn: { apiUrl: origin, user, accessToken, refreshToken,
    expiresAt: clock.value + (options.expiresIn ?? 3_600_000) } };
  if (options.seed) { await mkdir(agentDir, { mode: 0o700 }); await writeFile(path, JSON.stringify(stored), { mode: 0o600 }); }
  let handler: ((url: URL, init?: RequestInit) => Response | undefined | Promise<Response | undefined>) | undefined;
  const fetcher = vi.fn<typeof fetch>(async (input, init) => {
    const url = new URL(String(input));
    const custom = await handler?.(url, init);
    if (custom) return custom;
    if (url.pathname === CLIENT_API_PATHS.signInStart) { grant.device.id = body(init).device.id; return reply(start); }
    if (url.pathname === CLIENT_API_PATHS.signInPoll) return reply(grant);
    if (url.pathname === CLIENT_API_PATHS.token) return reply({ accessToken: 'rotated-access-secret', refreshToken: 'rotated-refresh-secret', expiresAt: clock.value + 3_600_000 });
    if (url.pathname === CLIENT_API_PATHS.sessions) return reply({ sessions: [session] });
    if (url.pathname === CLIENT_API_PATHS.devices && init?.method === 'GET') return reply({ devices: [{ id: deviceId, name: 'Fixture', current: true, signIn: { client: 'tui', createdAt: clock.value } }] });
    return reply(undefined, 204);
  });
  const accountOptions = { agentDir, client, deviceName: 'Fixture', fetch: fetcher, now: () => clock.value,
    ...(options.timeoutMs === undefined ? {} : { requestTimeoutMs: options.timeoutMs }) };
  const account = new FelanAccount(accountOptions);
  return { account, other: () => new FelanAccount(accountOptions), fetcher, clock, start, grant, stored, agentDir, path,
    handle: (next: NonNullable<typeof handler>) => { handler = next; },
    read: async () => JSON.parse(await readFile(path, 'utf8')),
    calls: (path: string) => fetcher.mock.calls.filter(([input]) => new URL(String(input)).pathname === path),
    tick: async (ms: number) => { clock.value += ms; await vi.advanceTimersByTimeAsync(ms); },
  };
}

it('requests machine sharing, returns the credential in memory and stores only account data privately', async () => {
  const f = await fixture(); f.grant.machine = machine;
  expect(await f.account.current()).toBeUndefined(); expect(f.fetcher).not.toHaveBeenCalled();
  const pending = await f.account.startSignIn({ apiUrl: `${origin}/`, machine: remoteRegistration });
  expect(pending).toMatchObject({ userCode: f.start.userCode, verificationUri: f.start.verificationUri,
    verificationUriComplete: f.start.verificationUriComplete, expiresAt: f.start.expiresAt });
  expect(JSON.stringify(pending)).not.toContain(deviceCode);
  const request = body(f.calls(CLIENT_API_PATHS.signInStart)[0]![1]);
  expect(request).toMatchObject({ protocol: 1, device: { name: 'Fixture' }, client, machine: remoteRegistration });
  expect(request.device.id).toMatch(/^[a-f\d-]{36}$/u);
  vi.useFakeTimers(); const waiting = pending.wait(); expect(pending.wait()).toBe(waiting);
  await f.tick(999); expect(f.calls(CLIENT_API_PATHS.signInPoll)).toHaveLength(0);
  await f.tick(1);
  expect(await waiting).toEqual({ user, machine });
  expect(body(f.calls(CLIENT_API_PATHS.signInPoll)[0]![1])).toEqual({ deviceCode });
  const file = await f.read();
  expect(file).toEqual({ version: 1, device: { id: request.device.id }, signIn: { apiUrl: origin, user, accessToken, refreshToken, expiresAt: f.grant.expiresAt } });
  expect(JSON.stringify(file)).not.toContain(credential); expect(JSON.stringify(file)).not.toContain(deviceCode);
  if (process.platform !== 'win32') {
    expect((await stat(f.path)).mode & 0o777).toBe(0o600);
    expect((await stat(f.agentDir)).mode & 0o777).toBe(0o700);
  }
  expect(await readdir(f.agentDir)).toEqual(['sign-in.json']);
  f.fetcher.mockClear();
  expect(await f.other().current()).toEqual({ apiUrl: origin, user }); expect(f.fetcher).not.toHaveBeenCalled();
});

it('starts sign-in without registration and returns only the user when sharing is not requested', async () => {
  const f = await fixture();
  const pending = await f.account.startSignIn({ apiUrl: origin });
  expect(body(f.calls(CLIENT_API_PATHS.signInStart)[0]![1])).not.toHaveProperty('machine');
  vi.useFakeTimers(); const waiting = pending.wait(); await f.tick(1_000);
  expect(await waiting).toEqual({ user }); expect(await f.account.current()).toEqual({ apiUrl: origin, user });
});

it('rejects a machine credential when sharing was not requested', async () => {
  const f = await fixture({ seed: true }); f.grant.machine = machine;
  const pending = await f.account.startSignIn({ apiUrl: origin });
  vi.useFakeTimers(); const result = pending.wait().catch(value => value); await f.tick(1_000);
  const failure = await result;
  expect(failure).toMatchObject({ kind: 'unavailable' }); expect(String(failure)).not.toContain(credential);
  expect(await f.read()).toEqual(f.stored);
});

it('keeps the interval for pending, adds five seconds for slow_down and honors capped Retry-After', async () => {
  const f = await fixture(); let poll = 0;
  f.handle(url => {
    if (url.pathname !== CLIENT_API_PATHS.signInPoll) return;
    poll += 1;
    if (poll === 1) return error('authorization_pending');
    if (poll === 2) return error('slow_down');
    if (poll === 3) return error('authorization_pending', 400, { 'Retry-After': '8' });
    if (poll === 4) return error('rate_limited', 429, { 'Retry-After': '120' });
  });
  const pending = await f.account.startSignIn({ apiUrl: origin });
  vi.useFakeTimers(); const waiting = pending.wait();
  await f.tick(1_000); expect(poll).toBe(1);
  await f.tick(999); expect(poll).toBe(1);
  await f.tick(1); expect(poll).toBe(2);
  await f.tick(5_999); expect(poll).toBe(2);
  await f.tick(1); expect(poll).toBe(3);
  await f.tick(7_999); expect(poll).toBe(3);
  await f.tick(1); expect(poll).toBe(4);
  await f.tick(59_999); expect(poll).toBe(4);
  await f.tick(1); expect(await waiting).toEqual({ user });
});

it('honors an HTTP-date Retry-After and retries transport and server failures until success', async () => {
  const f = await fixture(); let poll = 0;
  f.handle(url => {
    if (url.pathname !== CLIENT_API_PATHS.signInPoll) return;
    poll += 1;
    if (poll === 1) return error('rate_limited', 429, { 'Retry-After': new Date(f.clock.value + 4_000).toUTCString() });
    if (poll === 2) throw new Error(refreshToken);
    if (poll === 3) return reply('server failure', 503);
  });
  const pending = await f.account.startSignIn({ apiUrl: origin });
  vi.useFakeTimers(); const waiting = pending.wait();
  await f.tick(1_000); expect(poll).toBe(1);
  await f.tick(3_999); expect(poll).toBe(1);
  await f.tick(1); expect(poll).toBe(2);
  await f.tick(1_000); expect(poll).toBe(3);
  await f.tick(1_000); expect(await waiting).toMatchObject({ user });
});

it('adds five seconds for slow_down on HTTP 429 without Retry-After', async () => {
  const f = await fixture(); let poll = 0;
  f.handle(url => url.pathname === CLIENT_API_PATHS.signInPoll && ++poll === 1 ? error('slow_down', 429) : undefined);
  const pending = await f.account.startSignIn({ apiUrl: origin });
  vi.useFakeTimers(); const waiting = pending.wait();
  await f.tick(1_000); expect(poll).toBe(1);
  await f.tick(5_999); expect(poll).toBe(1);
  await f.tick(1); expect(await waiting).toMatchObject({ user }); expect(poll).toBe(2);
});

it.each([['access_denied', 'denied'], ['expired_token', 'expired'], ['unsupported_schema', 'update_required']] as const)(
  'maps a %s poll error without exposing server text', async (code, kind) => {
    const f = await fixture(); f.handle(url => url.pathname === CLIENT_API_PATHS.signInPoll ? error(code) : undefined);
    const pending = await f.account.startSignIn({ apiUrl: origin });
    vi.useFakeTimers(); const result = pending.wait().catch(value => value);
    await f.tick(1_000); const failure = await result;
    expect(failure).toBeInstanceOf(FelanAccountError); expect(failure.kind).toBe(kind);
    for (const secret of [accessToken, refreshToken, credential, deviceCode]) expect(String(failure)).not.toContain(secret);
    expect(await f.account.current()).toBeUndefined();
  },
);

it('expires locally without polling past expiresAt', async () => {
  const f = await fixture(); f.start.expiresAt = f.clock.value + 1_500;
  f.handle(url => url.pathname === CLIENT_API_PATHS.signInPoll ? error('authorization_pending') : undefined);
  const pending = await f.account.startSignIn({ apiUrl: origin });
  vi.useFakeTimers(); const result = pending.wait().catch(value => value);
  await f.tick(1_000); await f.tick(500);
  expect(await result).toMatchObject({ kind: 'expired' }); expect(f.calls(CLIENT_API_PATHS.signInPoll)).toHaveLength(1);
});

it.each([404, 405, 501, 426])('maps sign-in start HTTP %i even without a JSON error', async status => {
  const f = await fixture(); f.handle(() => new Response('unimplemented', { status }));
  await expect(f.account.startSignIn({ apiUrl: origin })).rejects.toMatchObject({ kind: status === 426 ? 'update_required' : 'unsupported' });
});

it.each([404, 405, 501, 426])('maps sign-in poll HTTP %i even without a JSON error', async status => {
  const f = await fixture(); f.handle(url => url.pathname === CLIENT_API_PATHS.signInPoll ? new Response('unimplemented', { status }) : undefined);
  const pending = await f.account.startSignIn({ apiUrl: origin });
  vi.useFakeTimers(); const result = pending.wait().catch(value => value); await f.tick(1_000);
  expect(await result).toMatchObject({ kind: status === 426 ? 'update_required' : 'unsupported' });
});

it('cancels a pending delay before polling', async () => {
  const f = await fixture(); const pending = await f.account.startSignIn({ apiUrl: origin });
  vi.useFakeTimers(); const result = pending.wait().catch(value => value); pending.cancel();
  expect(await result).toMatchObject({ kind: 'cancelled' });
  await f.tick(10_000); expect(f.calls(CLIENT_API_PATHS.signInPoll)).toHaveLength(0);
});

it('cancels an in-flight poll even when fetch ignores its abort signal', async () => {
  const f = await fixture();
  f.handle(url => url.pathname === CLIENT_API_PATHS.signInPoll ? new Promise<Response>(() => {}) : undefined);
  const pending = await f.account.startSignIn({ apiUrl: origin });
  vi.useFakeTimers(); const result = pending.wait().catch(value => value);
  await f.tick(1_000); pending.cancel(); expect(await result).toMatchObject({ kind: 'cancelled' });
  expect(await f.account.current()).toBeUndefined();
});

it('does not commit a sign-in cancelled while the temporary file is being written', async () => {
  const f = await fixture(); const pending = await f.account.startSignIn({ apiUrl: origin });
  let entered!: () => void; const writing = new Promise<void>(resolve => { entered = resolve; });
  let release!: () => void; const released = new Promise<void>(resolve => { release = resolve; });
  const { open: originalOpen } = await vi.importActual<typeof import('node:fs/promises')>('node:fs/promises');
  vi.mocked(fs.open).mockImplementationOnce(async (...args) => {
    const handle = await originalOpen(...args); const originalWrite = handle.writeFile.bind(handle);
    vi.spyOn(handle, 'writeFile').mockImplementationOnce(async (...writeArgs) => {
      entered(); await released; return originalWrite(...writeArgs);
    });
    return handle;
  });
  vi.useFakeTimers(); const result = pending.wait().catch(value => value);
  await f.tick(1_000); await writing; pending.cancel(); release();
  expect(await result).toMatchObject({ kind: 'cancelled' });
  expect(await f.account.current()).toBeUndefined(); expect((await f.read()).signIn).toBeUndefined();
  expect(await readdir(f.agentDir)).toEqual(['sign-in.json']);
});

it('refreshes with less than 60 seconds remaining and atomically persists the rotating token', async () => {
  const f = await fixture({ seed: true, expiresIn: 59_999 });
  expect(await f.account.devices()).toHaveLength(1);
  expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(1);
  expect(body(f.calls(CLIENT_API_PATHS.token)[0]![1])).toEqual({ refreshToken });
  expect(f.calls(CLIENT_API_PATHS.devices)[0]![1]?.headers).toMatchObject({ Authorization: 'Bearer rotated-access-secret' });
  expect((await f.read()).signIn).toMatchObject({ accessToken: 'rotated-access-secret', refreshToken: 'rotated-refresh-secret' });
  if (process.platform !== 'win32') expect((await stat(f.path)).mode & 0o777).toBe(0o600);
  await f.other().devices(); expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(1);
});

it('does not refresh with exactly 60 seconds remaining', async () => {
  const f = await fixture({ seed: true, expiresIn: 60_000 }); await f.account.devices();
  expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(0);
});

it('lets two account instances refresh concurrently without spending the token twice', async () => {
  const f = await fixture({ seed: true, expiresIn: 1_000 });
  let entered!: () => void; const refreshing = new Promise<void>(resolve => { entered = resolve; });
  let release!: () => void; const released = new Promise<void>(resolve => { release = resolve; });
  f.handle(async url => { if (url.pathname === CLIENT_API_PATHS.token) { entered(); await released; } return undefined; });
  const first = f.account.devices(); await refreshing;
  const second = f.other().devices();
  await new Promise<void>(resolve => setImmediate(resolve)); release();
  await Promise.all([first, second]); expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(1);
  expect(f.calls(CLIENT_API_PATHS.devices)).toHaveLength(2);
});

it('keeps the rotated token when Windows refuses to replace the file while another client reads it', async () => {
  const f = await fixture({ seed: true, expiresIn: 1 });
  const descriptor = Object.getOwnPropertyDescriptor(process, 'platform')!;
  // Only the replacement behaves like Windows; the rest of the refresh runs on the real platform.
  vi.mocked(fs.rename).mockClear().mockImplementationOnce(async () => {
    Object.defineProperty(process, 'platform', { ...descriptor, value: 'win32' });
    throw Object.assign(new Error('sharing violation'), { code: 'EPERM' });
  });
  try { expect(await f.account.devices()).toHaveLength(1); }
  finally { Object.defineProperty(process, 'platform', descriptor); }
  expect(vi.mocked(fs.rename).mock.calls.filter(([, target]) => target === f.path)).toHaveLength(2);
  expect((await f.read()).signIn).toMatchObject({ accessToken: 'rotated-access-secret', refreshToken: 'rotated-refresh-secret' });
  expect(await readdir(f.agentDir)).toEqual(['sign-in.json']);
});

it('reports the system error code when the sign-in file cannot be saved', async () => {
  const f = await fixture({ seed: true, expiresIn: 1 });
  vi.mocked(fs.rename).mockRejectedValueOnce(Object.assign(new Error(refreshToken), { code: 'ENOSPC' }));
  const failure = await f.account.devices().catch(value => value);
  expect(failure).toMatchObject({ kind: 'unavailable', code: 'ENOSPC' }); expect(String(failure)).not.toContain(refreshToken);
});

it('removes the sign-in after invalid_grant and keeps the device identity', async () => {
  const f = await fixture({ seed: true, expiresIn: 1 }); f.handle(url => url.pathname === CLIENT_API_PATHS.token ? error('invalid_grant') : undefined);
  await expect(f.account.devices()).rejects.toMatchObject({ kind: 'signed_out' });
  expect(await f.read()).toEqual({ version: 1, device: { id: deviceId } }); expect(await f.account.current()).toBeUndefined();
});

it('keeps the sign-in when refreshing fails on the network', async () => {
  const f = await fixture({ seed: true, expiresIn: 1 });
  f.handle(url => { if (url.pathname === CLIENT_API_PATHS.token) throw new Error(`${refreshToken} ${accessToken}`); });
  await expect(f.account.devices()).rejects.toMatchObject({ kind: 'unavailable' });
  expect(await f.read()).toEqual(f.stored); expect(await f.account.current()).toEqual({ apiUrl: origin, user });
});

it.each([[429, 'rate_limited'], [426, 'update_required'], [503, 'unavailable']] as const)(
  'keeps the sign-in after an HTTP %i refresh response without JSON', async (status, kind) => {
    const f = await fixture({ seed: true, expiresIn: 1 });
    f.handle(url => url.pathname === CLIENT_API_PATHS.token ? new Response('unavailable', { status }) : undefined);
    await expect(f.account.devices()).rejects.toMatchObject({ kind }); expect(await f.read()).toEqual(f.stored);
  },
);

it.each([[429, 'rate_limited'], [426, 'update_required'], [503, 'unavailable']] as const)(
  'maps an authenticated HTTP %i response without JSON', async (status, kind) => {
    const f = await fixture({ seed: true }); f.handle(() => new Response('unavailable', { status }));
    await expect(f.account.devices()).rejects.toMatchObject({ kind });
  },
);

it.each([false, true])('refreshes and retries a 401 only once, including a fresh token (retry fails: %s)', async failRetry => {
  const f = await fixture({ seed: true }); let calls = 0;
  f.handle(url => { if (url.pathname === CLIENT_API_PATHS.devices && (++calls === 1 || failRetry)) return error('unauthorized', 401); });
  if (failRetry) await expect(f.account.devices()).rejects.toMatchObject({ kind: 'signed_out' });
  else expect(await f.account.devices()).toHaveLength(1);
  expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(1); expect(calls).toBe(2);
  expect(f.calls(CLIENT_API_PATHS.devices).map(([, init]) => Reflect.get(init!.headers!, 'Authorization'))).toEqual([`Bearer ${accessToken}`, 'Bearer rotated-access-secret']);
});

it('follows opaque session cursors and stops on a repeated cursor', async () => {
  const f = await fixture({ seed: true }); const cursors = [undefined, 'opaque + /?', 'last', 'last']; let call = 0;
  f.handle(url => {
    if (url.pathname !== CLIENT_API_PATHS.sessions) return;
    expect(url.searchParams.get('limit')).toBe(String(LIMITS.pageEntries));
    expect(url.searchParams.get('cursor')).toBe(cursors[call] ?? null);
    call += 1; return reply({ sessions: [session], cursor: cursors[call] ?? 'last' });
  });
  const pages = []; for await (const page of f.account.sessionPages()) pages.push(page);
  expect(pages).toEqual([[session], [session], [session]]); expect(call).toBe(3);
});

it('reads session pages of the size it is given and ends the request when the caller’s signal aborts', async () => {
  const f = await fixture({ seed: true });
  f.handle(url => {
    if (url.pathname !== CLIENT_API_PATHS.sessions) return;
    expect(url.searchParams.get('limit')).toBe('50');
    return reply({ sessions: [session] });
  });
  const pages = []; for await (const page of f.account.sessionPages(50)) pages.push(page);
  expect(pages).toEqual([[session]]);
  const controller = new AbortController();
  controller.abort();
  await expect(f.account.sessionPages(50, controller.signal).next()).rejects.toMatchObject({ kind: 'cancelled' });
  expect(f.calls(CLIENT_API_PATHS.sessions)).toHaveLength(1);
});

it('ends session pagination when the cursor is absent', async () => {
  const f = await fixture({ seed: true }); const pages = [];
  for await (const page of f.account.sessionPages()) pages.push(page);
  expect(pages).toEqual([[session]]); expect(f.calls(CLIENT_API_PATHS.sessions)).toHaveLength(1);
});

it('lists and revokes devices with Bearer authentication', async () => {
  const f = await fixture({ seed: true }); expect(await f.account.devices()).toMatchObject([{ id: deviceId, current: true }]);
  await f.account.revokeDevice(deviceId);
  expect(f.calls(`${CLIENT_API_PATHS.devices}/${deviceId}`)[0]![1]).toMatchObject({ method: 'DELETE', headers: { Authorization: `Bearer ${accessToken}` } });
  await expect(f.account.revokeDevice('../other')).rejects.toMatchObject({ kind: 'unavailable' });
});

it('accepts a missing host only when requested and clears local sign-in without a sign-out request', async () => {
  const f = await fixture({ seed: true });
  f.handle(url => url.pathname === `${CLIENT_API_PATHS.devices}/${hostId}` ? error('not_found', 404) : undefined);
  await expect(f.account.revokeDevice(hostId)).rejects.toMatchObject({ kind: 'unavailable' });
  await f.account.revokeDevice(hostId, { ignoreNotFound: true });
  expect(await f.account.deviceId()).toBe(deviceId);
  await f.account.clearSignIn();
  expect(await f.read()).toEqual({ version: 1, device: { id: deviceId } });
  expect(f.calls(CLIENT_API_PATHS.signOut)).toHaveLength(0);
});

it.each([false, true])('signs out locally, keeps the device id and never refreshes (network fails: %s)', async fails => {
  const f = await fixture({ seed: true, expiresIn: 1 });
  if (fails) f.handle(() => { throw new Error(refreshToken); });
  await f.account.signOut(); expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(0);
  expect(body(f.calls(CLIENT_API_PATHS.signOut)[0]![1])).toEqual({ refreshToken });
  expect(await f.read()).toEqual({ version: 1, device: { id: deviceId } });
  expect(await f.account.current()).toBeUndefined();
  f.handle(() => undefined); await f.account.startSignIn({ apiUrl: origin });
  expect(body(f.calls(CLIENT_API_PATHS.signInStart)[0]![1]).device.id).toBe(deviceId);
});

it('bounds sign-out even when fetch never settles and removes the tokens', async () => {
  const f = await fixture({ seed: true, timeoutMs: 250 }); let entered!: () => void;
  const sending = new Promise<void>(resolve => { entered = resolve; });
  f.handle(() => { entered(); return new Promise<Response>(() => {}); });
  vi.useFakeTimers(); const signingOut = f.account.signOut(); await sending;
  await f.tick(250); await signingOut;
  expect(await f.read()).toEqual({ version: 1, device: { id: deviceId } });
});

it.each(['{broken', JSON.stringify({ version: 2, device: { id: deviceId } }), JSON.stringify({ version: 1, device: { id: deviceId }, machine: credential })])(
  'treats a corrupt or unsupported file as signed out and replaces it on the next sign-in', async contents => {
    const f = await fixture({ seed: true }); await writeFile(f.path, contents);
    expect(await f.account.current()).toBeUndefined(); expect(f.fetcher).not.toHaveBeenCalled();
    const pending = await f.account.startSignIn({ apiUrl: origin });
    vi.useFakeTimers(); const waiting = pending.wait(); await f.tick(1_000); await waiting;
    expect(await f.account.current()).toEqual({ apiUrl: origin, user });
    expect((await f.read()).version).toBe(1);
  },
);

it.each(['top', 'device', 'signIn', 'user', 'origin'])('strictly validates the stored %s fields', async where => {
  const f = await fixture({ seed: true });
  const file: any = f.stored;
  if (where === 'origin') file.signIn.apiUrl = `${origin}/private?token=${accessToken}`;
  else if (where === 'top') file.unexpected = true;
  else if (where === 'user') file.signIn.user = { ...file.signIn.user, unexpected: true };
  else file[where].unexpected = true;
  await writeFile(f.path, JSON.stringify(file));
  expect(await f.account.current()).toBeUndefined();
  await expect(f.account.devices()).rejects.toMatchObject({ kind: 'signed_out' });
  expect(f.fetcher).not.toHaveBeenCalled();
});

it.each(['https://name:secret@example.test', 'https://example.test/path', 'https://example.test?token=secret', 'https://example.test#secret',
  'file:///tmp/private', 'https://example.test\\@other.test', ' https://example.test', 'https://fln_pat_secret.test'])(
  'rejects a non-origin or unsafe API URL %s without exposing it', async apiUrl => {
    const f = await fixture(); const failure = await f.account.startSignIn({ apiUrl }).catch(value => value);
    expect(failure).toBeInstanceOf(FelanAccountError); expect(String(failure)).not.toContain('secret'); expect(f.fetcher).not.toHaveBeenCalled();
  },
);

it('uses JSON, forbids redirects, bounds response-body reads and hides transport errors', async () => {
  const f = await fixture({ seed: true, timeoutMs: 250 }); let entered!: () => void;
  const sending = new Promise<void>(resolve => { entered = resolve; });
  f.handle(() => { entered(); return { status: 200, headers: new Headers(), json: () => new Promise(() => {}) } as unknown as Response; });
  vi.useFakeTimers(); const result = f.account.devices().catch(value => value); await sending;
  await f.tick(250); expect(await result).toMatchObject({ kind: 'unavailable' });
  expect(f.fetcher.mock.calls[0]![1]).toMatchObject({ redirect: 'error', headers: { Accept: 'application/json' }, signal: expect.any(AbortSignal) });
  f.handle(() => { throw new Error(`${accessToken} ${refreshToken} ${credential}`); });
  const failure = await f.account.devices().catch(value => value);
  for (const secret of [accessToken, refreshToken, credential]) expect(String(failure)).not.toContain(secret);
});

it('rejects malformed success payloads without exposing secrets or replacing a valid sign-in', async () => {
  const f = await fixture({ seed: true }); f.handle(() => reply({ secret: accessToken, message: refreshToken }));
  await expect(f.account.devices()).rejects.toMatchObject({ kind: 'unavailable' });
  await expect(f.account.startSignIn({ apiUrl: origin })).rejects.toMatchObject({ kind: 'unavailable' });
  expect(await f.read()).toEqual(f.stored);
});

it('does not store a grant issued for another device', async () => {
  const f = await fixture(); const pending = await f.account.startSignIn({ apiUrl: origin }); f.grant.device.id = hostId;
  vi.useFakeTimers(); const result = pending.wait().catch(value => value); await f.tick(1_000);
  expect(await result).toMatchObject({ kind: 'unavailable' }); expect(await f.account.current()).toBeUndefined();
});

const databasePath = CLIENT_API_PATHS.databaseToken;
const databaseSecret = 'synthetic-database-secret';
function databaseGrant(now: number, version = 1): ClientDatabaseTokenResponse {
  return { token: `${databaseSecret}-${version}`, expiresAt: now + 60_000, refreshAt: now + 30_000,
    user: { id: user.id }, supabase: { url: 'https://db.felan.test', publishableKey: 'fixture-public-key' } };
}

it('exchanges the sign-in for a database token, caches it only in memory and expires the cache at refreshAt', async () => {
  const f = await fixture({ seed: true }); let exchanges = 0;
  const initial = databaseGrant(f.clock.value);
  f.handle(url => url.pathname === databasePath ? reply(databaseGrant(f.clock.value, ++exchanges)) : undefined);
  expect(await Promise.all([f.account.databaseToken(), f.account.databaseToken()])).toEqual([initial, initial]);
  expect(exchanges).toBe(1);
  const [url, init] = f.calls(databasePath)[0]!;
  expect(url).toBe(`${origin}${databasePath}`);
  expect(init).toMatchObject({ method: 'POST', redirect: 'error', headers: { Authorization: `Bearer ${accessToken}` } });
  expect(body(init)).toEqual({ protocol: PROTOCOL_VERSION });

  (await f.account.databaseToken()).supabase.url = 'https://other.test';
  f.clock.value = initial.refreshAt - 1;
  expect(await f.account.databaseToken()).toEqual(initial);
  f.clock.value = initial.refreshAt;
  expect(await f.account.databaseToken()).toEqual(databaseGrant(f.clock.value, 2));
  expect(await f.other().databaseToken()).toEqual(databaseGrant(f.clock.value, 3));
  expect(await f.read()).toEqual(f.stored);
  expect(await readFile(f.path, 'utf8')).not.toContain(databaseSecret);
  expect(await readdir(f.agentDir)).toEqual(['sign-in.json']);
});

it('forces a new database exchange and shares it between parallel forced callers', async () => {
  const f = await fixture({ seed: true }); let exchanges = 0;
  f.handle(url => url.pathname === databasePath ? reply(databaseGrant(f.clock.value, ++exchanges)) : undefined);
  await f.account.databaseToken();
  const force = { force: true };
  const requests = [f.account.databaseToken(force), f.account.databaseToken(force), f.account.databaseToken(force)];
  expect(await Promise.all(requests)).toEqual(Array(3).fill(databaseGrant(f.clock.value, 2)));
  expect(await f.account.databaseToken(force)).toEqual(databaseGrant(f.clock.value, 3));
  expect(exchanges).toBe(3);
});

it('refreshes the web API token on force, and refreshes and retries the database exchange on 401', async () => {
  const f = await fixture({ seed: true }); let exchanges = 0;
  expect(await f.account.accessToken()).toBe(accessToken);
  expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(0);
  expect(await f.account.accessToken({ force: true })).toBe('rotated-access-secret');
  expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(1);
  await writeFile(f.path, JSON.stringify(f.stored));
  f.handle(url => url.pathname === databasePath
    ? ++exchanges === 1 ? error('unauthorized', 401) : reply(databaseGrant(f.clock.value)) : undefined);
  expect(await f.account.databaseToken()).toEqual(databaseGrant(f.clock.value));
  expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(2);
  expect(f.calls(databasePath).map(([, init]) => new Headers(init?.headers).get('authorization')))
    .toEqual([`Bearer ${accessToken}`, 'Bearer rotated-access-secret']);
});

it.each(['user', 'apiUrl'] as const)('replaces its database token when another client changes the stored %s', async key => {
  const f = await fixture({ seed: true }); let exchanges = 0;
  const next = structuredClone(f.stored);
  if (key === 'user') next.signIn.user.id = hostId;
  else next.signIn.apiUrl = 'https://new.felan.test';
  f.handle(url => url.pathname === databasePath ? reply({ ...databaseGrant(f.clock.value, ++exchanges),
    user: { id: exchanges === 1 ? user.id : next.signIn.user.id } }) : undefined);
  await f.account.databaseToken();
  await writeFile(f.path, JSON.stringify(next));
  expect(await f.account.databaseToken()).toMatchObject({ token: `${databaseSecret}-2`, user: { id: next.signIn.user.id } });
  expect(f.calls(databasePath)[1]![0]).toBe(`${next.signIn.apiUrl}${databasePath}`);
});

it.each(['signOut', 'clearSignIn'] as const)('drops the cache and discards in-flight database tokens on %s', async operation => {
  const f = await fixture({ seed: true }); let exchanges = 0;
  const started = Promise.withResolvers<void>(); const release = Promise.withResolvers<Response>();
  f.handle(url => {
    if (url.pathname !== databasePath) return;
    if (++exchanges !== 2) return reply(databaseGrant(f.clock.value, exchanges));
    started.resolve(); return release.promise;
  });
  await f.account.databaseToken();
  const pending = expect(f.account.databaseToken({ force: true })).rejects.toMatchObject({ kind: 'signed_out' });
  await started.promise;
  await f.account[operation]();
  release.resolve(reply(databaseGrant(f.clock.value, 2)));
  await pending;
  await expect(f.account.accessToken()).rejects.toMatchObject({ kind: 'signed_out' });
  await expect(f.account.databaseToken()).rejects.toMatchObject({ kind: 'signed_out' });
  await writeFile(f.path, JSON.stringify(f.stored));
  expect(await f.account.databaseToken()).toEqual(databaseGrant(f.clock.value, 3));
});

it.each([404, 405, 501])('reports a database token route returning %s as unsupported', async status => {
  const f = await fixture({ seed: true });
  f.handle(url => url.pathname === databasePath ? reply({ message: databaseSecret }, status) : undefined);
  await expect(f.account.databaseToken()).rejects.toMatchObject({ kind: 'unsupported' });
  expect(f.calls(CLIENT_API_PATHS.token)).toHaveLength(0);
});

it.each(['localhost', '127.3.2.1', '[::1]'])('accepts a loopback HTTP database URL at %s', async host => {
  const f = await fixture({ seed: true }); const token = databaseGrant(f.clock.value);
  token.supabase.url = `http://${host}:54321`;
  f.handle(() => reply(token));
  expect(await f.account.databaseToken()).toEqual(token);
});

it('accepts a non-loopback HTTP database when the Felan API uses plain HTTP', async () => {
  const f = await fixture({ seed: true }); const token = databaseGrant(f.clock.value);
  token.supabase.url = 'http://db.felan.test';
  f.stored.signIn.apiUrl = 'http://app.felan.test';
  await writeFile(f.path, JSON.stringify(f.stored));
  f.handle(() => reply(token));
  expect(await f.account.databaseToken()).toEqual(token);
});

it.each(['malformed', 'http', 'wrong user', 'expired', 'transport'] as const)('rejects a %s database exchange without exposing credentials', async issue => {
  const f = await fixture({ seed: true }); const token = databaseGrant(f.clock.value);
  if (issue === 'malformed') token.supabase.url = `https://user:${databaseSecret}@db.felan.test`;
  if (issue === 'http') token.supabase.url = 'http://127.db.felan.test';
  if (issue === 'wrong user') token.user.id = hostId;
  if (issue === 'expired') token.expiresAt = token.refreshAt = f.clock.value;
  f.handle(() => {
    if (issue === 'transport') throw new Error(`${databaseSecret} ${accessToken} ${refreshToken}`);
    return reply(token);
  });
  const failure = await f.account.databaseToken().catch(value => value);
  expect(failure).toMatchObject({ name: 'FelanAccountError', kind: 'unavailable' });
  for (const secret of [databaseSecret, accessToken, refreshToken]) {
    expect(`${String(failure)} ${JSON.stringify(failure)} ${failure.stack}`).not.toContain(secret);
  }
});

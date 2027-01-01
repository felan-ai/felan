import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Operation, OperationParams, RemoteStatus, Response } from '@felan-ai/session-protocol';
import { FelanAccountError } from '../src/client/account/error.js';
import { FelanAccount, type PendingSignIn } from '../src/client/account/index.js';
import { submitTuiInput } from '../src/tui/commands.js';
import { TuiSessionController } from '../src/tui/controller.js';
import type { TuiDialogHost } from '../src/tui/dialogs.js';
import { remoteCompletions, remoteHistoryInput } from '../src/tui/remote.js';
import { remoteRegistration, snapshot } from './client-fixtures.js';

afterEach(() => vi.restoreAllMocks());
function holdPrompt(dialogs: TuiDialogHost) {
  vi.mocked(dialogs.select).mockImplementation((_title, _choices, options) => new Promise(resolve => {
    options?.signal?.addEventListener('abort', () => resolve(undefined));
  }));
}
const operations: Operation[] = ['remote.status', 'remote.configure', 'session.remote', 'host.status'];
const status: RemoteStatus = { configured: true, share: 'on-request', state: 'connected', apiUrl: 'https://app.felan.ai',
  registration: remoteRegistration, host: { id: '12345678-1234-1234-1234-123456789abc' }, pending: 3, sessions: 2,
  projects: [{ id: 'project', name: 'Example', path: '/fixture' }] };
const unpaired: RemoteStatus = { ...status, configured: false, state: 'off' };
const user = { id: '12345678-1234-1234-1234-123456789abc', email: 'ana@example.com', name: 'Ana' };
const signInUrl = 'https://app.felan.ai/connect?code=PQRS-TVWX';
const machine = { credential: 'fln_pat_fixture_machine', host: { id: status.host!.id, teamId: user.id } };
const connecting: RemoteStatus = { ...status, state: 'connecting', share: 'all' };
const notShared = "This device's sessions are not shared.";
const differentServer = 'This device is paired with a different Felan server.';

function fixture(options: { status?: Partial<RemoteStatus>; configuredStatus?: RemoteStatus; operations?: Operation[]; attached?: boolean; failure?: Response;
  openBrowser?: (url: string) => Promise<unknown>; account?: FelanAccount } = {}) {
  const remote = { ...status, ...options.status };
  const request = vi.fn(async (op: Operation, _params: OperationParams<Operation>) => {
    if (options.failure) return options.failure;
    return { outcome: 'accepted', result: op === 'remote.status' ? remote : op === 'remote.configure' ? options.configuredStatus ?? remote : {} };
  });
  const controller = new TuiSessionController({ status: 'ready', capabilities: { operations: options.operations ?? operations },
    operations: () => options.operations ?? operations, subscribe: () => () => {}, request } as unknown as ConstructorParameters<typeof TuiSessionController>[0]);
  vi.spyOn(controller, 'sessionId', 'get').mockReturnValue(options.attached === false ? undefined : 'session');
  vi.spyOn(controller, 'snapshot', 'get').mockReturnValue(options.attached === false ? undefined : snapshot());
  const dialogs: TuiDialogHost = { input: vi.fn(async () => undefined), select: vi.fn(async () => undefined), confirm: vi.fn(async () => false) };
  const openBrowser = options.openBrowser ?? vi.fn(async () => undefined);
  const account = options.account ?? accountFixture().account;
  const submit = (text: string) => submitTuiInput(controller, dialogs, text, { cwd: '/wrong-fallback', exit() {}, openBrowser,
    account });
  return { controller, dialogs, request, submit, openBrowser };
}

function accountFixture(currentUser?: typeof user, apiUrl = status.apiUrl) {
  const account = new FelanAccount({ agentDir: '/unused', client: { kind: 'tui', version: 'fixture' } });
  const pendingSignIn: PendingSignIn = {
    userCode: 'PQRS-TVWX', verificationUri: 'https://app.felan.ai/connect', verificationUriComplete: signInUrl, expiresAt: 600_000,
    wait: vi.fn(async () => ({ user })), cancel: vi.fn(),
  };
  const current = vi.spyOn(account, 'current').mockResolvedValue(currentUser ? { apiUrl, user: currentUser } : undefined);
  const start = vi.spyOn(account, 'startSignIn').mockResolvedValue(pendingSignIn);
  const signOut = vi.spyOn(account, 'signOut').mockResolvedValue(undefined);
  const clearSignIn = vi.spyOn(account, 'clearSignIn').mockResolvedValue(undefined);
  const deviceId = vi.spyOn(account, 'deviceId').mockResolvedValue('22345678-1234-1234-1234-123456789abc');
  const revoke = vi.spyOn(account, 'revokeDevice').mockResolvedValue(undefined);
  const devices = vi.spyOn(account, 'devices').mockResolvedValue([]);
  return { account, pendingSignIn, current, start, signOut, clearSignIn, deviceId, revoke, devices };
}

describe('/remote', () => {
  it.each(['/remote', '/remote status'])('shows a compact status for %s without requiring a session', async text => {
    const f = fixture({ attached: false, status: { workspaceAccess: 'view', state: 'stopped', reason: 'unsupported_schema', message: 'Update Felan to resume sharing.', supported: { protocol: [1], rowSchemaVersion: [1] } } });
    expect(await f.submit(text)).toBe(true);
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.dialogs.select).toHaveBeenCalledWith('Remote stopped · unsupported_schema', expect.arrayContaining([
      { value: 'message', label: 'Update Felan to resume sharing.' },
      { value: 'sign-in', label: 'Not signed in' },
      { value: 'host', label: 'Host: 12345678 · paired' },
      { value: 'share', label: 'Share: on-request' },
      { value: 'workspace', label: 'Workspace access: view' },
      { value: 'summary', label: '3 pending events · 2 shared sessions' },
      { value: 'project', label: 'Project: Example · /fixture' },
      { value: 'api', label: 'API: https://app.felan.ai' },
      { value: 'supported', label: 'Supported protocol: 1 · row schema: 1' },
    ]));
  });

  it.each([true, false])('shares the current session, explaining when login is needed (configured: %s)', async configured => {
    const f = fixture({ status: { configured } });
    expect(await f.submit('/remote on')).toBe(true);
    expect(f.request.mock.calls).toEqual([['remote.status', {}, {}], ['session.remote', { shared: true }, { session: 'session' }]]);
    expect(f.controller.notice).toContain('Sharing this session with Felan');
    expect(f.controller.notice.includes('Sharing starts after /remote login')).toBe(!configured);
  });

  it('stops sharing but explains that already shared history remains', async () => {
    const f = fixture(); expect(await f.submit('/remote off')).toBe(true);
    expect(f.request).toHaveBeenCalledExactlyOnceWith('session.remote', { shared: false }, { session: 'session' });
    expect(f.controller.notice).toBe('Stopped sharing this session. Already shared history stays on Felan.');
  });

  it.each([
    ['/remote share all', { action: 'share', share: 'all' }],
    ['/remote share on-request', { action: 'share', share: 'on-request' }],
    ['/remote open', { action: 'open_project', path: '/fixture' }],
    ['/remote open My project', { action: 'open_project', path: '/fixture', name: 'My project' }],
  ] as const)('dispatches %s', async (text, params) => {
    const f = fixture(); expect(await f.submit(text)).toBe(true);
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.configure', params, {});
    expect(f.controller.notice).not.toBe('');
  });

  it('closes only the project matching the current session cwd', async () => {
    const f = fixture({ status: { projects: [{ id: 'wrong', path: '/wrong-fallback', name: 'Other' }, ...status.projects] } });
    expect(await f.submit('/remote close')).toBe(true);
    expect(f.request.mock.calls).toEqual([['remote.status', {}, {}], ['remote.configure', { action: 'close_project', id: 'project' }, {}]]);
    expect(f.controller.notice).toContain('Closed the remote project');
  });

  it('explains when no project is open for the current directory', async () => {
    const f = fixture({ status: { projects: [] } }); expect(await f.submit('/remote close')).toBe(false);
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe('No remote project is open for this directory.');
  });

  it.each(['on', 'off', 'open', 'close'])('requires an attached session for /remote %s', async action => {
    const f = fixture({ attached: false }); await expect(f.submit(`/remote ${action}`)).rejects.toThrow('No session is attached');
    expect(f.request).not.toHaveBeenCalled();
  });

  it.each(operations.slice(0, 3))('gates all remote commands if %s is not advertised', async missing => {
    const f = fixture({ operations: operations.filter(op => op !== missing) });
    for (const action of ['', 'status', 'on', 'off', 'login', 'logout', 'share all', 'open', 'close']) expect(await f.submit(`/remote ${action}`)).toBe(false);
    expect(f.controller.notice).toBe('Remote sessions are not available from this daemon');
    expect(f.request).not.toHaveBeenCalled(); expect(f.dialogs.input).not.toHaveBeenCalled();
  });

  it.each(['unknown', 'on extra', 'off extra', 'status extra', 'logout extra', 'close extra', 'share', 'share none', 'share all extra'])('shows usage for /remote %s', async action => {
    const f = fixture(); expect(await f.submit(`/remote ${action}`)).toBe(false);
    expect(f.controller.notice).toContain('Usage: /remote'); expect(f.request).not.toHaveBeenCalled();
  });

  it.each(['fln_pat_inline', 'https://user:password@example.com', 'file:///tmp/example', 'https://example.com?key=fln_pat_inline', 'https://example.com extra', '--unknown'])('rejects invalid or credential-bearing login URLs (%s)', async url => {
    const f = fixture(); expect(await f.submit(`/remote login ${url}`)).toBe(false);
    expect(f.controller.notice).toBe('Usage: /remote login [http(s)://apiUrl]');
    expect(f.request).not.toHaveBeenCalled(); expect(f.dialogs.input).not.toHaveBeenCalled();
  });

  it('surfaces daemon rejections without replacing them with success', async () => {
    const f = fixture({ failure: { v: 1, re: 'request', outcome: 'rejected', error: { code: 'forbidden', message: 'Web-created sessions must remain shared.', retryable: false } } });
    expect(await f.submit('/remote off')).toBe(false); expect(f.controller.notice).toContain('Web-created sessions must remain shared.');
  });

  it.each([
    ['/remote login https://example.com', '/remote login'],
    [' /remote   login https://example.com ', '/remote login'],
    ['/remote login fln_pat_inline', '/remote login'],
    ['/remote status', '/remote status'],
  ])('stores only the safe command for %s', (input, history) => {
    expect(remoteHistoryInput(input)).toBe(history);
  });

  it('completes login without suggesting any options', () => {
    expect(remoteCompletions('logi').map(item => item.value)).toEqual(['login']);
    expect(remoteCompletions('login ')).toEqual([]);
  });
});

describe('/remote login', () => {
  it('signs in and shares with one browser open using the sign-in origin, without waiting for the daemon to connect', async () => {
    const account = accountFixture(); vi.mocked(account.pendingSignIn.wait).mockResolvedValue({ user, machine });
    const apiUrl = 'http://localhost:3000';
    const f = fixture({ account: account.account, attached: false, status: unpaired, configuredStatus: { ...connecting, apiUrl } });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes');
    expect(await f.submit(`/remote login ${apiUrl}/`)).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledTimes(2);
    expect(f.dialogs.select).toHaveBeenNthCalledWith(1, "Also share this device's sessions with your other devices?", [
      { value: 'yes', label: 'Yes, share every session' }, { value: 'no', label: 'No, only see my sessions' },
    ]);
    expect(f.dialogs.select).toHaveBeenNthCalledWith(2, `Sign in to Felan\n\nCode: PQRS-TVWX\nOpen: ${signInUrl}`,
      [{ value: 'cancel', label: 'Cancel sign-in' }], { signal: expect.any(AbortSignal) });
    expect(f.openBrowser).toHaveBeenCalledExactlyOnceWith(signInUrl);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl, machine: remoteRegistration });
    expect(account.pendingSignIn.cancel).not.toHaveBeenCalled();
    expect(f.request.mock.calls).toEqual([['remote.status', {}, {}], ['remote.configure', { action: 'login', apiUrl, credential: machine.credential }, {}]]);
    expect(f.controller.notice).toBe('Signed in as ana@example.com · this device is paired and shares every session. Use /remote share on-request to share only chosen sessions.');
    expect(JSON.stringify([...vi.mocked(f.dialogs.select).mock.calls, ...f.controller.notes])).not.toContain(machine.credential);
  });

  it('signs in without requesting machine sharing when the user chooses No', async () => {
    const account = accountFixture();
    vi.mocked(account.pendingSignIn.wait).mockResolvedValue({ user: { id: user.id, name: user.name } });
    const f = fixture({ account: account.account, status: unpaired });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('no');
    expect(await f.submit('/remote login https://custom.example.com:443/')).toBe(true);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl: 'https://custom.example.com' });
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe(`Signed in as Ana. ${notShared}`);
  });

  it.each(['/remote login http://example.com', '/remote login'])('does not send sign-in requests over non-local HTTP: %s', async command => {
    const account = accountFixture();
    const f = fixture({ account: account.account, status: { ...unpaired, apiUrl: 'http://example.com' } });
    expect(await f.submit(command)).toBe(false);
    expect(account.start).not.toHaveBeenCalled(); expect(f.dialogs.select).not.toHaveBeenCalled();
    expect(f.controller.notice).toBe('The Felan API URL must use HTTPS. HTTP is allowed only for local hosts.');
  });

  it('signs in without sharing when the user unchecks sharing on Felan', async () => {
    const account = accountFixture(); const f = fixture({ account: account.account, status: unpaired });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes');
    expect(await f.submit('/remote login')).toBe(true);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl: status.apiUrl, machine: remoteRegistration });
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe(`Signed in as ana@example.com. ${notShared}`);
  });

  it.each(['rejected', 'disconnected'] as const)('reports partial success when the credential handoff is %s', async failure => {
    const account = accountFixture(); vi.mocked(account.pendingSignIn.wait).mockResolvedValue({ user, machine });
    const f = fixture({ account: account.account, status: unpaired });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes');
    f.request.mockResolvedValueOnce({ outcome: 'accepted', result: unpaired });
    if (failure === 'rejected') f.request.mockResolvedValueOnce({ v: 1, re: 'request', outcome: 'rejected', error: { code: 'unavailable', message: 'Credential storage is unavailable.', retryable: false } });
    else f.request.mockRejectedValueOnce(new Error(machine.credential));
    expect(await f.submit('/remote login')).toBe(false);
    expect(account.signOut).not.toHaveBeenCalled();
    expect(f.controller.notice).toBe('Signed in as ana@example.com. Could not share this device. Run /remote login again.');
    expect(JSON.stringify(f.controller.notes)).not.toContain(machine.credential);
  });

  it.each([
    [{ state: 'stopped', reason: 'invalid_pat' }, 'stopped: invalid_pat'],
    [{ state: 'stopped' }, 'stopped'],
    [{ message: 'Some sessions could not be shared.' }, 'Some sessions could not be shared.'],
  ] as const)('shows accepted daemon status details %j instead of a paired notice', async (details, message) => {
    const account = accountFixture(); vi.mocked(account.pendingSignIn.wait).mockResolvedValue({ user, machine });
    const f = fixture({ account: account.account, status: unpaired, configuredStatus: { ...connecting, ...details } });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes');
    expect(await f.submit('/remote login')).toBe(true);
    expect(f.controller.notice).toBe(`Signed in as ana@example.com · ${message}`);
  });

  it('skips the sharing question when signing in on an already paired machine', async () => {
    const account = accountFixture(); const f = fixture({ account: account.account }); holdPrompt(f.dialogs);
    expect(await f.submit('/remote login')).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledTimes(1);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl: status.apiUrl });
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe('Signed in as ana@example.com · this device is paired.');
  });

  it.each([
    [{}, ' · this device is paired.'],
    [{ state: 'stopped', reason: 'unsupported_schema' }, ' · this device is paired.'],
    [{ state: 'offline', reason: 'unavailable' }, ' · this device is paired.'],
    [{ apiUrl: 'https://other.example.com' }, `. ${differentServer}`],
  ] as const)('uses the existing sign-in when the machine is still paired: %j', async (remote, suffix) => {
    const account = accountFixture(user); const f = fixture({ account: account.account, status: remote });
    expect(await f.submit('/remote login https://app.felan.ai:443/')).toBe(true);
    expect(account.start).not.toHaveBeenCalled(); expect(f.openBrowser).not.toHaveBeenCalled(); expect(f.dialogs.select).not.toHaveBeenCalled();
    expect(f.controller.notice).toBe(`Already signed in as ana@example.com${suffix}`);
  });

  it('signs in without switching a machine already paired with another server', async () => {
    const account = accountFixture(user); const f = fixture({ account: account.account }); holdPrompt(f.dialogs);
    const apiUrl = 'https://other.example.com';
    expect(await f.submit(`/remote login ${apiUrl}`)).toBe(true);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl });
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe(`Signed in as ana@example.com. ${differentServer}`);
  });

  it.each(['invalid_pat', 'host_revoked', 'not_a_member'] as const)('asks to share a stopped machine with %s even with an existing sign-in', async reason => {
    const account = accountFixture(user); vi.mocked(account.pendingSignIn.wait).mockResolvedValue({ user, machine });
    const f = fixture({ account: account.account, status: { state: 'stopped', reason }, configuredStatus: { ...status, state: 'connecting' } });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes');
    expect(await f.submit('/remote login')).toBe(true);
    expect(f.dialogs.select).toHaveBeenNthCalledWith(1, "Also share this device's sessions with your other devices?", expect.any(Array));
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl: status.apiUrl, machine: remoteRegistration });
    expect(f.request.mock.calls).toEqual([['remote.status', {}, {}], ['remote.configure', { action: 'login', apiUrl: status.apiUrl, credential: machine.credential }, {}]]);
    expect(f.controller.notice).toBe('Signed in as ana@example.com · this device is paired.');
  });

  it('signs in only when the user declines to share a stopped machine with a revoked credential', async () => {
    const account = accountFixture(user); const f = fixture({ account: account.account, status: { state: 'stopped', reason: 'host_revoked' } });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('no');
    expect(await f.submit('/remote login')).toBe(true);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl: status.apiUrl });
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe(`Signed in as ana@example.com. ${notShared}`);
  });

  it.each(['yes', 'no'])('reports unsupported sign-in without opening a browser after the sharing answer %s', async choice => {
    const account = accountFixture(); account.start.mockRejectedValue(new FelanAccountError('unsupported'));
    const f = fixture({ account: account.account, status: unpaired });
    vi.mocked(f.dialogs.select).mockResolvedValueOnce(choice);
    expect(await f.submit('/remote login')).toBe(false);
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.openBrowser).not.toHaveBeenCalled(); expect(f.controller.notice).toBe('Felan does not support signing in from this device yet.');
  });

  it.each([
    ['denied', 'Felan did not approve this request.'],
    ['expired', 'Felan sign-in expired. Start again.'],
    ['update_required', 'Update Felan to sign in to this server.'],
  ] as const)('reports a %s sign-in without sharing', async (kind, message) => {
    const account = accountFixture(); vi.mocked(account.pendingSignIn.wait).mockRejectedValue(new FelanAccountError(kind));
    const f = fixture({ account: account.account, status: unpaired });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes');
    expect(await f.submit('/remote login')).toBe(false);
    expect(f.openBrowser).toHaveBeenCalledExactlyOnceWith(signInUrl);
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe(message);
  });

  it('keeps the verification code and URL available when the browser cannot be opened', async () => {
    const account = accountFixture();
    const f = fixture({ account: account.account, openBrowser: vi.fn(() => { throw new Error('no browser'); }) }); holdPrompt(f.dialogs);
    expect(await f.submit('/remote login')).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledWith(expect.stringContaining(`Code: PQRS-TVWX\nOpen: ${signInUrl}`), expect.anything(), expect.anything());
    expect(f.controller.notice).toBe('Signed in as ana@example.com · this device is paired.');
  });

  it('does not start sign-in if the sharing question is dismissed', async () => {
    const account = accountFixture(); const f = fixture({ account: account.account, status: unpaired });
    expect(await f.submit('/remote login')).toBe(false);
    expect(account.start).not.toHaveBeenCalled(); expect(f.openBrowser).not.toHaveBeenCalled();
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe('Felan sign-in was cancelled.');
  });

  it.each(['cancel', undefined])('cancels the pending sign-in with %s and does not share', async choice => {
    const account = accountFixture(); vi.mocked(account.pendingSignIn.wait).mockImplementation(() => new Promise(() => {}));
    const f = fixture({ account: account.account, status: unpaired });
    vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes').mockResolvedValueOnce(choice);
    expect(await f.submit('/remote login')).toBe(false);
    expect(account.pendingSignIn.cancel).toHaveBeenCalledTimes(1);
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe('Felan sign-in was cancelled.');
  });
});

describe('/remote account status and logout', () => {
  it('shows the signed-in user in remote status without calling the account server', async () => {
    const account = accountFixture(user); const f = fixture({ account: account.account });
    expect(await f.submit('/remote status')).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledWith('Remote connected', expect.arrayContaining([{ value: 'sign-in', label: 'Signed in as ana@example.com' }]));
    expect(account.start).not.toHaveBeenCalled();
  });

  it('still reports a stopped machine as configured and offers to unpair it on logout', async () => {
    const account = accountFixture(user);
    const f = fixture({ account: account.account, status: { state: 'stopped', reason: 'host_revoked', message: 'Felan revoked this device.' } });
    expect(await f.submit('/remote status')).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledWith('Remote stopped · host_revoked', expect.arrayContaining([
      { value: 'message', label: 'Felan revoked this device.' }, { value: 'host', label: 'Host: 12345678 · paired' },
    ]));
    vi.mocked(f.dialogs.select).mockResolvedValueOnce('stop');
    expect(await f.submit('/remote logout')).toBe(true);
    expect(f.request).toHaveBeenLastCalledWith('remote.configure', { action: 'logout' }, {});
  });

  it.each(['keep', 'stop', undefined])('handles the sharing choice %s before changing the sign-in', async choice => {
    const account = accountFixture(user); const f = fixture({ account: account.account });
    vi.mocked(f.dialogs.select).mockImplementation(async () => {
      expect(account.signOut).not.toHaveBeenCalled(); expect(account.revoke).not.toHaveBeenCalled(); return choice;
    });
    expect(await f.submit('/remote logout')).toBe(choice !== undefined);
    expect(f.dialogs.select).toHaveBeenCalledExactlyOnceWith("Also stop sharing this device's sessions?", [
      { value: 'keep', label: 'Keep sharing this device' }, { value: 'stop', label: 'Stop sharing and unpair this device' },
    ]);
    expect(account.signOut).toHaveBeenCalledTimes(choice === 'keep' ? 1 : 0);
    expect(account.clearSignIn).toHaveBeenCalledTimes(choice === 'stop' ? 1 : 0);
    if (choice === 'stop') {
      expect(account.revoke.mock.calls).toEqual([[status.host!.id, { ignoreNotFound: true }], ['22345678-1234-1234-1234-123456789abc']]);
      expect(account.revoke.mock.invocationCallOrder[1]).toBeLessThan(account.clearSignIn.mock.invocationCallOrder[0]!);
      expect(account.clearSignIn.mock.invocationCallOrder[0]).toBeLessThan(f.request.mock.invocationCallOrder[1]!);
      expect(f.controller.notice).toContain('Stopped sharing and unpaired this device.');
    } else expect(f.request).toHaveBeenCalledTimes(1);
  });

  it.each(['host', 'device', 'unsigned'])('unpairs and warns if platform removal fails: %s', async failure => {
    const account = accountFixture(failure === 'unsigned' ? undefined : user); const f = fixture({ account: account.account });
    if (failure === 'host') account.revoke.mockRejectedValueOnce(new Error('offline'));
    if (failure === 'device') account.revoke.mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error('offline'));
    vi.mocked(f.dialogs.select).mockResolvedValueOnce('stop');
    expect(await f.submit('/remote logout')).toBe(true);
    expect(f.request).toHaveBeenLastCalledWith('remote.configure', { action: 'logout' }, {});
    expect(account.revoke).toHaveBeenCalledTimes(failure === 'unsigned' ? 0 : 2);
    expect(account.clearSignIn).toHaveBeenCalledTimes(failure === 'unsigned' ? 0 : 1);
    expect(f.controller.notice).toContain('Could not remove this device on Felan. Remove it under Settings > Account > Devices.');
  });

  it.each([true, false])('removes only the sign-in when the daemon has no host id, and warns unless the platform links them (linked=%s)', async linked => {
    const account = accountFixture(user); const f = fixture({ account: account.account, status: { host: undefined } });
    const id = '22345678-1234-1234-1234-123456789abc';
    account.devices.mockResolvedValue([{ id, name: 'Laptop', current: true,
      ...(linked ? { pairing: { host: { id: '32345678-1234-1234-1234-123456789abc', name: 'Laptop', teamId: '42345678-1234-1234-1234-123456789abc' }, pairedAt: 1 } } : {}) }]);
    vi.mocked(f.dialogs.select).mockResolvedValueOnce('stop');
    expect(await f.submit('/remote logout')).toBe(true);
    expect(account.revoke).toHaveBeenCalledExactlyOnceWith(id);
    expect(f.controller.notice.includes('Could not remove this device on Felan.')).toBe(!linked);
  });

  it('does not ask one server to remove a device that is paired with another, and says so', async () => {
    const account = accountFixture(user, 'https://other.felan.example'); const f = fixture({ account: account.account });
    vi.mocked(f.dialogs.select).mockResolvedValueOnce('stop');
    expect(await f.submit('/remote logout')).toBe(true);
    expect(account.revoke).toHaveBeenCalledExactlyOnceWith('22345678-1234-1234-1234-123456789abc');
    expect(account.devices).not.toHaveBeenCalled();
    expect(f.request).toHaveBeenLastCalledWith('remote.configure', { action: 'logout' }, {});
    expect(f.controller.notice).toBe(`Signed out of Felan. Stopped sharing and unpaired this device. Already shared history stays on Felan. Could not remove this device on Felan. Remove it under Settings > Account > Devices.`);
  });

  it('reports a local cleanup failure after unpairing', async () => {
    const account = accountFixture(user); account.clearSignIn.mockRejectedValue(new Error('disk'));
    const f = fixture({ account: account.account }); vi.mocked(f.dialogs.select).mockResolvedValueOnce('stop');
    expect(await f.submit('/remote logout')).toBe(false);
    expect(f.request).toHaveBeenLastCalledWith('remote.configure', { action: 'logout' }, {});
    expect(f.controller.notice).toContain('Could not clear the local Felan sign-in.');
  });

  it('signs out without a question when not paired', async () => {
    const account = accountFixture(user); const f = fixture({ account: account.account, status: unpaired });
    expect(await f.submit('/remote logout')).toBe(true);
    expect(account.signOut).toHaveBeenCalledOnce(); expect(f.dialogs.select).not.toHaveBeenCalled();
  });

  it('says neither is active when not signed in or paired', async () => {
    const account = accountFixture(); const f = fixture({ account: account.account, status: unpaired });
    expect(await f.submit('/remote logout')).toBe(true);
    expect(account.signOut).not.toHaveBeenCalled(); expect(f.dialogs.select).not.toHaveBeenCalled();
    expect(f.controller.notice).toBe('Not signed in to Felan. This device is not paired.');
  });
});


describe('/remote devices', () => {
  const currentId = '22345678-1234-1234-1234-123456789abc';
  const otherId = '32345678-1234-1234-1234-123456789abc';
  const entries = [
    { id: currentId, name: 'Laptop', current: true, signIn: { client: 'tui' as const, createdAt: 1 },
      pairing: { host: { id: status.host!.id, name: 'Laptop', teamId: user.id }, pairedAt: 1 } },
    { id: otherId, name: 'Desktop', current: false },
  ];
  it('asks the user to sign in', async () => {
    const account = accountFixture(); const f = fixture({ account: account.account });
    expect(await f.submit('/remote devices')).toBe(false);
    expect(f.controller.notice).toBe('Sign in with /remote login to see your devices.');
    expect(account.devices).not.toHaveBeenCalled();
  });
  it('lists the device details and permits cancellation', async () => {
    const account = accountFixture(user); account.devices.mockResolvedValue(entries);
    const f = fixture({ account: account.account });
    expect(await f.submit('/remote devices')).toBe(false);
    expect(f.dialogs.select).toHaveBeenCalledWith('Devices', [
      { value: currentId, label: 'Laptop · this device · tui · shares sessions' }, { value: otherId, label: 'Desktop' },
    ]);
    expect(account.revoke).not.toHaveBeenCalled();
  });
  it.each([currentId, otherId])('confirms and removes device %s', async id => {
    const account = accountFixture(user); account.devices.mockResolvedValue(entries);
    const f = fixture({ account: account.account });
    vi.mocked(f.dialogs.select).mockResolvedValueOnce(id).mockResolvedValueOnce('remove');
    vi.mocked(f.dialogs.confirm).mockResolvedValueOnce(true);
    expect(await f.submit('/remote devices')).toBe(true);
    if (id === currentId) {
      expect(account.revoke.mock.calls).toEqual([[status.host!.id, { ignoreNotFound: true }], [currentId]]);
      expect(account.clearSignIn).toHaveBeenCalledOnce();
      expect(f.request).toHaveBeenLastCalledWith('remote.configure', { action: 'logout' }, {});
    } else {
      expect(account.revoke).toHaveBeenCalledExactlyOnceWith(otherId);
      expect(account.clearSignIn).not.toHaveBeenCalled(); expect(f.request).not.toHaveBeenCalled();
    }
  });
  it('reports local sign-out without claiming removal when an unpaired current device cannot be removed', async () => {
    const account = accountFixture(user); account.devices.mockResolvedValue(entries);
    account.revoke.mockRejectedValue(new Error('offline'));
    const f = fixture({ account: account.account, status: unpaired });
    vi.mocked(f.dialogs.select).mockResolvedValueOnce(currentId).mockResolvedValueOnce('remove');
    vi.mocked(f.dialogs.confirm).mockResolvedValueOnce(true);
    expect(await f.submit('/remote devices')).toBe(true);
    expect(account.clearSignIn).toHaveBeenCalledOnce();
    expect(account.revoke).toHaveBeenCalledExactlyOnceWith(currentId);
    expect(f.controller.notice).toBe('Signed out of Felan. Could not remove this device on Felan. Remove it under Settings > Account > Devices.');
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
  });
  it('does not remove a device without confirmation', async () => {
    const account = accountFixture(user); account.devices.mockResolvedValue(entries); const f = fixture({ account: account.account });
    vi.mocked(f.dialogs.select).mockResolvedValueOnce(otherId).mockResolvedValueOnce('remove');
    expect(await f.submit('/remote devices')).toBe(false); expect(account.revoke).not.toHaveBeenCalled();
  });
  it('reports account failures', async () => {
    const account = accountFixture(user); account.devices.mockRejectedValue(new Error('offline')); const f = fixture({ account: account.account });
    expect(await f.submit('/remote devices')).toBe(false); expect(f.controller.notice).toBe('Could not load or remove devices on Felan.');
  });
});

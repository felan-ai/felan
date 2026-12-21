import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Operation, OperationParams, RemoteStatus, Response } from '@felan-ai/session-protocol';
import { FelanAccountError } from '../src/client/account/error.js';
import { FelanAccount, type PendingSignIn } from '../src/client/account/index.js';
import { submitTuiInput } from '../src/tui/commands.js';
import { TuiSessionController } from '../src/tui/controller.js';
import type { TuiDialogHost } from '../src/tui/dialogs.js';
import { remoteCompletions, remoteHistoryInput } from '../src/tui/remote.js';
import { snapshot } from './client-fixtures.js';

afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });
const pairing = { userCode: 'BCDF-GHJK', verificationUri: 'https://app.felan.ai/pair', verificationUriComplete: 'https://app.felan.ai/pair?code=BCDF-GHJK', expiresAt: 600_000 };
function pairingRequests(f: ReturnType<typeof fixture>, polls: RemoteStatus[]) {
  f.request.mockImplementation(async (op: Operation, params: OperationParams<Operation>) => {
    if (op === 'remote.status') return { outcome: 'accepted', result: polls.shift()! };
    if (op === 'remote.configure' && (params as { action?: string }).action === 'login') return { outcome: 'accepted', result: pending };
    return { outcome: 'accepted', result: { ...status, configured: false, state: 'off' } };
  });
}
function holdPrompt(dialogs: TuiDialogHost) {
  vi.mocked(dialogs.select).mockImplementation((_title, _choices, options) => new Promise(resolve => {
    options?.signal?.addEventListener('abort', () => resolve(undefined));
  }));
}
const operations: Operation[] = ['remote.status', 'remote.configure', 'session.remote', 'host.status'];
const status: RemoteStatus = { configured: true, share: 'on-request', state: 'connected', apiUrl: 'https://app.felan.ai',
  host: { id: '12345678-1234-1234-1234-123456789abc' }, pending: 3, sessions: 2,
  projects: [{ id: 'project', name: 'Example', path: '/fixture' }] };
const pending: RemoteStatus = { ...status, configured: false, state: 'connecting', pairing };
const connected: RemoteStatus = { ...status };
const unpaired: RemoteStatus = { ...status, configured: false, state: 'off' };
const user = { id: '12345678-1234-1234-1234-123456789abc', email: 'ana@example.com', name: 'Ana' };
const signInUrl = 'https://app.felan.ai/sign-in?code=PQRS-TVWX';
const pairingGrant = { grant: 'fixture-pairing-grant', expiresAt: 600_000, teamId: user.id };

function fixture(options: { status?: Partial<RemoteStatus>; operations?: Operation[]; attached?: boolean; failure?: Response;
  openBrowser?: (url: string) => Promise<unknown>; account?: FelanAccount } = {}) {
  const remote = { ...status, ...options.status };
  const request = vi.fn(async (op: Operation, _params: OperationParams<Operation>) => {
    if (options.failure) return options.failure;
    return { outcome: 'accepted', result: op === 'remote.status' || op === 'remote.configure' ? remote : {} };
  });
  const controller = new TuiSessionController({ status: 'ready', capabilities: { operations: options.operations ?? operations },
    subscribe: () => () => {}, request } as unknown as ConstructorParameters<typeof TuiSessionController>[0]);
  vi.spyOn(controller, 'sessionId', 'get').mockReturnValue(options.attached === false ? undefined : 'session');
  vi.spyOn(controller, 'snapshot', 'get').mockReturnValue(options.attached === false ? undefined : snapshot());
  const dialogs: TuiDialogHost = { input: vi.fn(async () => undefined), select: vi.fn(async () => undefined), confirm: vi.fn(async () => false) };
  const openBrowser = options.openBrowser ?? vi.fn(async () => undefined);
  const submit = (text: string) => submitTuiInput(controller, dialogs, text, { cwd: '/wrong-fallback', exit() {}, openBrowser,
    ...(options.account ? { account: options.account } : {}) });
  return { controller, dialogs, request, submit, openBrowser };
}

function accountFixture(currentUser?: typeof user) {
  const account = new FelanAccount({ agentDir: '/unused', client: { kind: 'tui', version: 'fixture' } });
  const pendingSignIn: PendingSignIn = {
    userCode: 'PQRS-TVWX', verificationUri: 'https://app.felan.ai/sign-in', verificationUriComplete: signInUrl, expiresAt: 600_000,
    wait: vi.fn(async () => ({ user, pairingGrant })), cancel: vi.fn(),
  };
  const current = vi.spyOn(account, 'current').mockResolvedValue(currentUser ? { apiUrl: status.apiUrl, user: currentUser } : undefined);
  const start = vi.spyOn(account, 'startSignIn').mockResolvedValue(pendingSignIn);
  const approve = vi.spyOn(account, 'approvePairing').mockResolvedValue({ teamId: user.id });
  const signOut = vi.spyOn(account, 'signOut').mockResolvedValue(undefined);
  return { account, pendingSignIn, current, start, approve, signOut };
}

describe('/remote', () => {
  it.each(['/remote', '/remote status'])('shows a compact status for %s without requiring a session', async text => {
    const f = fixture({ attached: false, status: { state: 'stopped', reason: 'unsupported_schema', message: 'Update Felan to resume sharing.', supported: { protocol: [1], rowSchemaVersion: [1] } } });
    expect(await f.submit(text)).toBe(true);
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.dialogs.select).toHaveBeenCalledWith('Remote stopped · unsupported_schema', expect.arrayContaining([
      { value: 'message', label: 'Update Felan to resume sharing.' },
      { value: 'sign-in', label: 'Not signed in' },
      { value: 'host', label: 'Host: 12345678 · paired' },
      { value: 'share', label: 'Share: on-request' },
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

  it.each(['fln_pat_inline', 'https://user:password@example.com', 'file:///tmp/example', 'https://example.com?key=fln_pat_inline', 'https://example.com extra', '--pair-only fln_pat_inline', '--pair-only --pair-only'])('rejects invalid or credential-bearing login URLs (%s)', async url => {
    const f = fixture(); expect(await f.submit(`/remote login ${url}`)).toBe(false);
    expect(f.controller.notice).toBe('Usage: /remote login [--pair-only] [http(s)://apiUrl]');
    expect(f.request).not.toHaveBeenCalled(); expect(f.dialogs.input).not.toHaveBeenCalled();
  });

  it('surfaces daemon rejections without replacing them with success', async () => {
    const f = fixture({ failure: { v: 1, re: 'request', outcome: 'rejected', error: { code: 'forbidden', message: 'Web-created sessions must remain shared.', retryable: false } } });
    expect(await f.submit('/remote off')).toBe(false); expect(f.controller.notice).toContain('Web-created sessions must remain shared.');
  });

  it.each([
    ['/remote login https://example.com', '/remote login'],
    [' /remote   login --pair-only https://example.com ', '/remote login --pair-only'],
    ['/remote login --pair-only', '/remote login --pair-only'],
    ['/remote login --pair-only fln_pat_inline', '/remote login --pair-only'],
    ['/remote status', '/remote status'],
  ])('stores only the safe command for %s', (input, history) => {
    expect(remoteHistoryInput(input)).toBe(history);
  });

  it('completes login and its pair-only flag', () => {
    expect(remoteCompletions('logi').map(item => item.value)).toEqual(['login']);
    expect(remoteCompletions('login ').map(item => item.value)).toEqual(['login --pair-only']);
    expect(remoteCompletions('login --p').map(item => item.value)).toEqual(['login --pair-only']);
  });
});

describe('/remote login with browser pairing', () => {
  beforeEach(() => { vi.useFakeTimers(); });

  it.each([undefined, 'http://localhost:3000'])('starts pairing without a token prompt (apiUrl: %s)', async apiUrl => {
    const f = fixture({ attached: false }); pairingRequests(f, [connected]); holdPrompt(f.dialogs);
    const done = f.submit(`/remote login${apiUrl ? ` ${apiUrl}` : ''}`);
    await vi.runAllTimersAsync();
    expect(await done).toBe(true);
    expect(f.dialogs.input).not.toHaveBeenCalled();
    expect(f.request.mock.calls[0]).toEqual(['remote.configure', { action: 'login', ...(apiUrl ? { apiUrl } : {}) }, {}]);
    expect(f.controller.notice).toBe('Felan login saved · this machine is paired');
  });

  it('pairs without starting account sign-in when --pair-only is set', async () => {
    const account = accountFixture();
    const f = fixture({ attached: false, account: account.account });
    const apiUrl = 'http://localhost:3000';
    pairingRequests(f, [{ ...connected, share: 'all' }]); holdPrompt(f.dialogs);
    const done = f.submit(`/remote login --pair-only ${apiUrl}`);
    await vi.runAllTimersAsync();
    expect(await done).toBe(true);
    expect(account.start).not.toHaveBeenCalled();
    expect(f.request.mock.calls).toEqual([['remote.configure', { action: 'login', apiUrl }, {}], ['remote.status', {}, {}]]);
    expect(f.openBrowser).toHaveBeenCalledExactlyOnceWith(pairing.verificationUriComplete);
    expect(f.controller.notice).toBe('Felan login saved · this machine is paired and shares every session. Use /remote share on-request to share only chosen sessions.');
  });

  it('shows the code and URL, opens the verification page, and polls until connected', async () => {
    const open = vi.fn(async () => undefined);
    const f = fixture({ attached: false, openBrowser: open }); pairingRequests(f, [pending, connected]); holdPrompt(f.dialogs);
    const done = f.submit('/remote login');
    await vi.runAllTimersAsync();
    expect(await done).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledWith(expect.stringContaining('Code: BCDF-GHJK'), [{ value: 'cancel', label: 'Cancel pairing' }],
      expect.objectContaining({ signal: expect.any(AbortSignal) }));
    expect(open).toHaveBeenCalledExactlyOnceWith('https://app.felan.ai/pair?code=BCDF-GHJK');
    expect(f.request.mock.calls.filter(([op]) => op === 'remote.status')).toHaveLength(2);
  });

  it('keeps the code on screen when the browser cannot be opened', async () => {
    const f = fixture({ attached: false, openBrowser: vi.fn(() => { throw new Error('no browser'); }) });
    pairingRequests(f, [connected]); holdPrompt(f.dialogs);
    const done = f.submit('/remote login'); await vi.runAllTimersAsync();
    expect(await done).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledWith(expect.stringContaining('BCDF-GHJK'), expect.anything(), expect.anything());
    expect(f.controller.notice).toBe('Felan login saved · this machine is paired');
  });

  it.each([
    ['pairing_denied', 'Browser pairing was denied on Felan. Run /remote login to try again.'],
    ['pairing_expired', 'The browser pairing code expired before it was approved. Run /remote login to get a new code.'],
  ] as const)('reports %s as a login that did not complete', async (reason, message) => {
    const f = fixture({ attached: false }); pairingRequests(f, [{ ...status, configured: false, state: 'stopped', reason, message }]); holdPrompt(f.dialogs);
    const done = f.submit('/remote login'); await vi.runAllTimersAsync();
    expect(await done).toBe(false);
    expect(f.controller.notice).toBe(`Felan login not completed · ${message}`);
  });

  it.each([['the cancel option', 'cancel'], ['Escape', undefined]] as const)('cancels the wait with %s without logging out', async (_label, answer) => {
    const f = fixture({ attached: false }); pairingRequests(f, [pending]);
    vi.mocked(f.dialogs.select).mockResolvedValue(answer);
    expect(await f.submit('/remote login')).toBe(false);
    expect(f.request.mock.calls.map(([op]) => op)).toEqual(['remote.configure', 'remote.configure']);
    expect(f.request).toHaveBeenLastCalledWith('remote.configure', { action: 'cancel_pairing' }, {});
    expect(f.controller.notice).toBe('Felan login cancelled.');
  });

  it('reports a pairing that was approved before the cancel arrived', async () => {
    const f = fixture({ attached: false }); pairingRequests(f, [pending]);
    const respond = f.request.getMockImplementation()!;
    f.request.mockImplementation(async (op: Operation, params: OperationParams<Operation>) => (params as { action?: string }).action === 'cancel_pairing'
      ? { outcome: 'accepted', result: { ...status, state: 'connecting', message: 'Browser pairing was already approved; this machine is paired.' } }
      : respond(op, params));
    vi.mocked(f.dialogs.select).mockResolvedValue('cancel');
    expect(await f.submit('/remote login')).toBe(false);
    expect(f.controller.notice).toBe('Felan login · Browser pairing was already approved; this machine is paired.');
  });

  it('tells the user when a cancelled re-login reconnects with the existing pairing', async () => {
    const f = fixture({ attached: false }); pairingRequests(f, [pending]);
    const respond = f.request.getMockImplementation()!;
    f.request.mockImplementation(async (op: Operation, params: OperationParams<Operation>) => (params as { action?: string }).action === 'cancel_pairing'
      ? { outcome: 'accepted', result: { ...status, state: 'connecting' } } : respond(op, params));
    vi.mocked(f.dialogs.select).mockResolvedValue('cancel');
    expect(await f.submit('/remote login')).toBe(false);
    expect(f.controller.notice).toBe('Felan login cancelled · reconnecting with the existing pairing');
  });

  it('reports a stopped pairing in the notice and as a remote need in daemon status', async () => {
    const f = fixture(); pairingRequests(f, [{ ...status, configured: false, state: 'stopped', reason: 'pairing_denied', message: 'Browser pairing was denied on Felan. Run /remote login to try again.' }]);
    holdPrompt(f.dialogs);
    const done = f.submit('/remote login'); await vi.runAllTimersAsync();
    expect(await done).toBe(false); expect(f.controller.notice).toContain('Browser pairing was denied on Felan');
    vi.mocked(f.dialogs.select).mockResolvedValue(undefined);
    f.request.mockResolvedValueOnce({ outcome: 'accepted', result: { daemonVersion: 'fixture', state: 'ready', active: { sessions: 1, runs: 0, work: 0, attachments: 1 },
      setupNeeds: [{ code: 'remote', message: 'Browser pairing was denied on Felan. Run /remote login to try again.' }] } } as never);
    expect(await f.submit('/daemon status')).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledWith('Daemon fixture · ready', expect.arrayContaining([
      { value: 'remote', label: 'Remote: Browser pairing was denied on Felan. Run /remote login to try again.' },
    ]));
  });
});

describe('/remote login with account sign-in', () => {
  beforeEach(() => { vi.useFakeTimers(); });

  it('signs in and pairs with one browser open when the user chooses to share', async () => {
    const account = accountFixture();
    const f = fixture({ account: account.account });
    pairingRequests(f, [unpaired, pending, { ...connected, state: 'connecting', share: 'all' }]);
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes');
    const done = f.submit('/remote login');
    await vi.runAllTimersAsync();
    expect(await done).toBe(true);
    expect(f.dialogs.select).toHaveBeenNthCalledWith(1, "Also share this machine's sessions with your other devices?", [
      { value: 'yes', label: 'Yes, share every session' }, { value: 'no', label: 'No, only see my sessions' },
    ]);
    expect(f.dialogs.select).toHaveBeenNthCalledWith(2, `Sign in to Felan\n\nCode: PQRS-TVWX\nOpen: ${signInUrl}`,
      [{ value: 'cancel', label: 'Cancel sign-in' }], { signal: expect.any(AbortSignal) });
    expect(f.dialogs.select).toHaveBeenNthCalledWith(3, 'Waiting for Felan to pair this machine',
      [{ value: 'cancel', label: 'Cancel pairing' }], { signal: expect.any(AbortSignal) });
    expect(f.openBrowser).toHaveBeenCalledExactlyOnceWith(signInUrl);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl: status.apiUrl, pairing: true });
    expect(account.approve).toHaveBeenCalledExactlyOnceWith({ userCode: pairing.userCode, grant: pairingGrant.grant });
    expect(account.pendingSignIn.cancel).not.toHaveBeenCalled();
    expect(f.request.mock.calls).toEqual([['remote.status', {}, {}], ['remote.configure', { action: 'login' }, {}], ['remote.status', {}, {}], ['remote.status', {}, {}]]);
    expect(f.controller.notice).toBe('Signed in as ana@example.com · this machine is paired and shares every session. Use /remote share on-request to share only chosen sessions.');
    expect(JSON.stringify([...vi.mocked(f.dialogs.select).mock.calls, ...f.controller.notes, ...f.request.mock.calls])).not.toContain(pairingGrant.grant);
  });

  it('signs in without pairing when the user only wants to see sessions', async () => {
    const account = accountFixture();
    vi.mocked(account.pendingSignIn.wait).mockResolvedValue({ user: { id: user.id, name: user.name } });
    const f = fixture({ account: account.account, status: unpaired });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('no');
    expect(await f.submit('/remote login https://custom.example.com:443/')).toBe(true);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl: 'https://custom.example.com', pairing: false });
    expect(account.approve).not.toHaveBeenCalled();
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe("Signed in as Ana. This machine's sessions are not shared.");
  });

  it('does not send sign-in requests over non-local HTTP', async () => {
    const account = accountFixture(); const f = fixture({ account: account.account, status: unpaired });
    expect(await f.submit('/remote login http://example.com')).toBe(false);
    expect(account.start).not.toHaveBeenCalled(); expect(f.request).not.toHaveBeenCalled();
    expect(f.controller.notice).toBe('The Felan API URL must use HTTPS. HTTP is allowed only for local hosts.');
  });

  it('does not start daemon pairing if the browser did not grant pairing', async () => {
    const account = accountFixture(); vi.mocked(account.pendingSignIn.wait).mockResolvedValue({ user });
    const f = fixture({ account: account.account, status: unpaired });
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes');
    expect(await f.submit('/remote login')).toBe(true);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl: status.apiUrl, pairing: true });
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe("Signed in as ana@example.com. This machine's sessions are not shared.");
  });

  it('skips the sharing question if the machine is paired', async () => {
    const account = accountFixture(); vi.mocked(account.pendingSignIn.wait).mockResolvedValue({ user });
    const f = fixture({ account: account.account }); holdPrompt(f.dialogs);
    expect(await f.submit('/remote login')).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledTimes(1);
    expect(account.start).toHaveBeenCalledExactlyOnceWith({ apiUrl: status.apiUrl, pairing: false });
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe('Signed in as ana@example.com · this machine is paired.');
  });

  it('stops without a browser open if the machine is paired and the account matches its origin', async () => {
    const account = accountFixture(user); const f = fixture({ account: account.account });
    expect(await f.submit('/remote login https://app.felan.ai:443/')).toBe(true);
    expect(account.start).not.toHaveBeenCalled(); expect(f.openBrowser).not.toHaveBeenCalled(); expect(f.dialogs.select).not.toHaveBeenCalled();
    expect(f.controller.notice).toBe('Already signed in as ana@example.com · this machine is paired.');
  });

  it.each(['yes', 'no'])('handles unsupported sign-in after the sharing answer %s', async choice => {
    const account = accountFixture(); account.start.mockRejectedValue(new FelanAccountError('unsupported'));
    const f = fixture({ account: account.account }); pairingRequests(f, [unpaired, connected]);
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce(choice);
    const done = f.submit('/remote login'); await vi.runAllTimersAsync();
    expect(await done).toBe(choice === 'yes');
    const message = 'Felan does not support signing in from this device yet.';
    if (choice === 'yes') {
      expect(f.request.mock.calls).toContainEqual(['remote.configure', { action: 'login' }, {}]);
      expect(f.openBrowser).toHaveBeenCalledExactlyOnceWith(pairing.verificationUriComplete);
      expect(f.dialogs.select).toHaveBeenLastCalledWith(expect.stringContaining(`${message}\n\nApprove this machine on Felan`),
        [{ value: 'cancel', label: 'Cancel pairing' }], { signal: expect.any(AbortSignal) });
    } else {
      expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
      expect(f.openBrowser).not.toHaveBeenCalled(); expect(f.controller.notice).toBe(message);
    }
  });

  it.each([
    ['denied', 'Felan did not accept the automatic pairing approval, so approve this machine in your browser.'],
    ['expired', 'The automatic pairing approval expired, so try approving this machine in your browser.'],
    ['unsupported', 'This Felan server does not support automatic pairing, so approve this machine in your browser.'],
    ['unavailable', 'Felan could not approve pairing automatically, so approve this machine in your browser.'],
  ] as const)('falls back to the same daemon code when automatic approval is %s', async (kind, message) => {
    const account = accountFixture(); account.approve.mockRejectedValue(new FelanAccountError(kind));
    const f = fixture({ account: account.account }); pairingRequests(f, [unpaired, connected]);
    holdPrompt(f.dialogs); vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes');
    const done = f.submit('/remote login'); await vi.runAllTimersAsync();
    expect(await done).toBe(true);
    expect(account.approve).toHaveBeenCalledExactlyOnceWith({ userCode: pairing.userCode, grant: pairingGrant.grant });
    expect(f.request.mock.calls.filter(([op]) => op === 'remote.configure')).toEqual([['remote.configure', { action: 'login' }, {}]]);
    expect(f.openBrowser).toHaveBeenCalledTimes(2);
    expect(f.openBrowser).toHaveBeenNthCalledWith(1, signInUrl);
    expect(f.openBrowser).toHaveBeenNthCalledWith(2, pairing.verificationUriComplete);
    expect(f.dialogs.select).toHaveBeenLastCalledWith(`${message}\n\nApprove this machine on Felan\n\nCode: ${pairing.userCode}\nOpen: ${pairing.verificationUriComplete}`,
      [{ value: 'cancel', label: 'Cancel pairing' }], { signal: expect.any(AbortSignal) });
    expect(f.controller.notice).toBe('Signed in as ana@example.com · this machine is paired.');
  });

  it('does not start sign-in if the sharing question is dismissed', async () => {
    const account = accountFixture(); const f = fixture({ account: account.account, status: unpaired });
    expect(await f.submit('/remote login')).toBe(false);
    expect(account.start).not.toHaveBeenCalled();
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe('Felan sign-in was cancelled.');
  });

  it.each(['cancel', undefined])('cancels the pending sign-in with %s and does not pair', async choice => {
    const account = accountFixture(); vi.mocked(account.pendingSignIn.wait).mockImplementation(() => new Promise(() => {}));
    const f = fixture({ account: account.account, status: unpaired });
    vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes').mockResolvedValueOnce(choice);
    expect(await f.submit('/remote login')).toBe(false);
    expect(account.pendingSignIn.cancel).toHaveBeenCalledTimes(1);
    expect(f.request).toHaveBeenCalledExactlyOnceWith('remote.status', {}, {});
    expect(f.controller.notice).toBe('Felan sign-in was cancelled.');
  });

  it('cancels daemon pairing while automatic approval is in flight without signing out', async () => {
    const account = accountFixture();
    const approving = Promise.withResolvers<void>(); const cancel = Promise.withResolvers<string>();
    account.approve.mockImplementation(() => { approving.resolve(); return new Promise(() => {}); });
    const f = fixture({ account: account.account }); pairingRequests(f, [unpaired]); holdPrompt(f.dialogs);
    vi.mocked(f.dialogs.select).mockResolvedValueOnce('yes').mockImplementationOnce((_title, _choices, options) => new Promise(resolve => {
      options?.signal?.addEventListener('abort', () => resolve(undefined));
    })).mockImplementationOnce(() => cancel.promise);
    const done = f.submit('/remote login');
    await approving.promise; cancel.resolve('cancel');
    expect(await done).toBe(false);
    expect(f.request).toHaveBeenLastCalledWith('remote.configure', { action: 'cancel_pairing' }, {});
    expect(account.signOut).not.toHaveBeenCalled();
    expect(f.openBrowser).toHaveBeenCalledExactlyOnceWith(signInUrl);
    expect(f.controller.notice).toBe('Signed in as ana@example.com. Felan login cancelled.');
  });
});

describe('/remote account status and logout', () => {
  it('shows the signed-in user in remote status without calling the account server', async () => {
    const account = accountFixture(user); const f = fixture({ account: account.account });
    expect(await f.submit('/remote status')).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledWith('Remote connected', expect.arrayContaining([{ value: 'sign-in', label: 'Signed in as ana@example.com' }]));
    expect(account.start).not.toHaveBeenCalled();
  });

  it.each(['keep', 'stop', undefined])('signs out and handles the sharing choice %s', async choice => {
    const account = accountFixture(user); const f = fixture({ account: account.account });
    vi.mocked(f.dialogs.select).mockImplementation(async () => {
      expect(account.signOut).toHaveBeenCalledTimes(1); return choice;
    });
    expect(await f.submit('/remote logout')).toBe(true);
    expect(f.dialogs.select).toHaveBeenCalledExactlyOnceWith("Also stop sharing this machine's sessions?", [
      { value: 'keep', label: 'Keep sharing this machine' }, { value: 'stop', label: 'Stop sharing and unpair this machine' },
    ]);
    expect(f.request.mock.calls).toEqual(choice === 'stop' ? [['remote.status', {}, {}], ['remote.configure', { action: 'logout' }, {}]] : [['remote.status', {}, {}]]);
    expect(f.controller.notice).toBe(choice === 'stop'
      ? 'Signed out of Felan. Stopped sharing and unpaired this machine. Already shared history stays on Felan.'
      : 'Signed out of Felan. This machine remains paired. Its sharing settings are unchanged. Already shared history stays on Felan.');
  });

  it('says neither is active when not signed in or paired', async () => {
    const account = accountFixture(); const f = fixture({ account: account.account, status: unpaired });
    expect(await f.submit('/remote logout')).toBe(true);
    expect(account.signOut).not.toHaveBeenCalled(); expect(f.dialogs.select).not.toHaveBeenCalled();
    expect(f.controller.notice).toBe('Not signed in to Felan. This machine is not paired.');
  });
});

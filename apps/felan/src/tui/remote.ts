import type { AutocompleteItem } from '@earendil-works/pi-tui';
import type { ClientSignInGrant, OperationParams, RemoteStatus } from '@felan-ai/session-protocol';
import type { TuiSessionController } from './controller.js';
import type { TuiDialogHost } from './dialogs.js';
import type { OpenBrowser } from './browser.js';
import { apiOrigin } from '../client/account/api.js';
import { FelanAccountError } from '../client/account/error.js';
import type { FelanAccount, PendingSignIn } from '../client/account/index.js';
import { uiText } from '../client/ui.js';

const usage = 'Usage: /remote [status|on|off|login [--pair-only] [apiUrl]|logout|share all|on-request|open [name]|close]';
const loginUsage = 'Usage: /remote login [--pair-only] [http(s)://apiUrl]';
const completions = ['status', 'on', 'off', 'login', 'logout', 'share all', 'share on-request', 'open', 'close'];
const PAIRING_POLL_MS = 2_000;
const unsupportedSignIn = 'Felan does not support signing in from this device yet.';
const sharedHistory = 'Already shared history stays on Felan.';

type PairingInfo = NonNullable<RemoteStatus['pairing']>;
type PairingResult = { status: RemoteStatus } | { notice: string };
type ApprovePairing = (userCode: string) => Promise<unknown>;

export function remoteCompletions(prefix: string): AutocompleteItem[] {
  const choices = prefix.startsWith('login ') ? ['login --pair-only'] : completions;
  return choices.filter(value => value.startsWith(prefix)).map(value => ({ value, label: value }));
}

export function remoteHistoryInput(text: string): string {
  const login = /^\/remote\s+login(?=\s|$)(\s+--pair-only(?=\s|$))?/u.exec(text.trim());
  return login ? `/remote login${login[1] ? ' --pair-only' : ''}` : text;
}

export async function submitRemoteInput(controller: TuiSessionController, dialogs: TuiDialogHost, argument: string, openBrowser: OpenBrowser, account?: FelanAccount): Promise<boolean> {
  if (!(['remote.status', 'remote.configure', 'session.remote'] as const).every(op => controller.client.capabilities?.operations.includes(op))) {
    controller.setNotice('Remote sessions are not available from this daemon'); return false;
  }
  const [, action = 'status', rest = ''] = /^(\S+)(?:\s+([\s\S]*))?$/u.exec(argument.trim()) ?? [];
  if (!completions.some(value => value.split(' ')[0] === action) || !['login', 'share', 'open'].includes(action) && rest) {
    controller.setNotice(usage); return false;
  }
  if (action === 'status') {
    const response = await controller.perform('remote.status', {});
    if (response.outcome !== 'accepted') return false;
    await showStatus(dialogs, response.result, account); return true;
  }
  if (action === 'on' || action === 'off') {
    const session = requireSession(controller);
    const status = action === 'on' ? await controller.perform('remote.status', {}) : undefined;
    if (status && status.outcome !== 'accepted') return false;
    if ((await controller.perform('session.remote', { shared: action === 'on' }, session)).outcome !== 'accepted') return false;
    controller.setNotice(action === 'off' ? `Stopped sharing this session. ${sharedHistory}`
      : `Sharing this session with Felan${status?.outcome === 'accepted' && !status.result.configured ? '. Sharing starts after /remote login.' : ''}`);
    return true;
  }
  if (action === 'login') {
    const pairOnly = /^--pair-only(?:\s|$)/u.test(rest);
    const apiUrl = (pairOnly ? rest.slice('--pair-only'.length).trimStart() : rest) || undefined;
    if (apiUrl && !validApiUrl(apiUrl)) { controller.setNotice(loginUsage); return false; }
    return pairOnly || !account ? pairMachine(controller, dialogs, openBrowser, apiUrl) : signIn(controller, dialogs, openBrowser, account, apiUrl);
  }
  if (action === 'logout') return signOut(controller, dialogs, account);
  let params: OperationParams<'remote.configure'>;
  let notice: string;
  if (action === 'share') {
    if (rest !== 'all' && rest !== 'on-request') { controller.setNotice(usage); return false; }
    params = { action: 'share', share: rest };
    notice = rest === 'all' ? 'Sharing all sessions with Felan' : 'Sharing sessions on request. Use /remote on to share a session.';
  } else {
    requireSession(controller);
    const cwd = controller.snapshot?.cwd;
    if (!cwd) throw new Error('Session is not ready.');
    if (action === 'open') {
      params = { action: 'open_project', path: cwd, ...(rest ? { name: rest } : {}) };
      notice = 'Opened this directory as a remote project on Felan.';
    } else {
      const response = await controller.perform('remote.status', {});
      if (response.outcome !== 'accepted') return false;
      const project = response.result.projects.find(project => project.path === cwd);
      if (!project) { controller.setNotice('No remote project is open for this directory.'); return false; }
      params = { action: 'close_project', id: project.id }; notice = 'Closed the remote project for this directory.';
    }
  }
  const response = await controller.perform('remote.configure', params);
  if (response.outcome !== 'accepted') return false;
  controller.setNotice(statusNotice(notice, response.result)); return true;
}

async function signIn(controller: TuiSessionController, dialogs: TuiDialogHost, openBrowser: OpenBrowser, account: FelanAccount, apiUrl?: string): Promise<boolean> {
  let origin: string | undefined;
  if (apiUrl) {
    try {
      origin = apiOrigin(apiUrl);
      const { protocol, hostname } = new URL(origin);
      if (protocol === 'http:' && !['localhost', '127.0.0.1', '[::1]', 'host.docker.internal'].includes(hostname)) {
        controller.setNotice('The Felan API URL must use HTTPS. HTTP is allowed only for local hosts.'); return false;
      }
    }
    catch { controller.setNotice(loginUsage); return false; }
  }
  const response = await controller.perform('remote.status', {});
  if (response.outcome !== 'accepted') return false;
  const status = response.result;
  origin ??= status.apiUrl;
  const pairedHere = status.configured && status.apiUrl === origin;
  let pairing = false;
  let signedIn: Awaited<ReturnType<PendingSignIn['wait']>> | undefined;
  try {
    if (status.configured) {
      const current = await account.current();
      if (current?.apiUrl === origin) {
        const notice = `Already signed in as ${userLabel(current.user)}`;
        controller.setNotice(pairedHere ? pairedNotice(notice, status) : `${notice}. This machine is paired with a different Felan server.`);
        return true;
      }
    }
    if (!status.configured) {
      const choice = await dialogs.select("Also share this machine's sessions with your other devices?", [
        { value: 'yes', label: 'Yes, share every session' }, { value: 'no', label: 'No, only see my sessions' },
      ]);
      if (choice !== 'yes' && choice !== 'no') { controller.setNotice('Felan sign-in was cancelled.'); return false; }
      pairing = choice === 'yes';
    }
    const pending = await account.startSignIn({ apiUrl: origin, pairing });
    signedIn = await awaitSignIn(dialogs, pending, openBrowser);
  } catch (error) {
    if (error instanceof FelanAccountError && error.kind === 'unsupported') {
      controller.setNotice(unsupportedSignIn);
      return pairing ? pairMachine(controller, dialogs, openBrowser, apiUrl, { reason: unsupportedSignIn }) : false;
    }
    controller.setNotice(error instanceof FelanAccountError ? error.message : 'Could not sign in to Felan.'); return false;
  }
  if (!signedIn) { controller.setNotice('Felan sign-in was cancelled.'); return false; }
  const notice = `Signed in as ${userLabel(signedIn.user)}`;
  const grant = signedIn.pairingGrant;
  if (pairing && grant) {
    return pairMachine(controller, dialogs, openBrowser, apiUrl, { notice, origin, approve: userCode => account.approvePairing({ userCode, grant: grant.grant }) });
  }
  controller.setNotice(pairedHere ? pairedNotice(notice, status) : status.configured
    ? `${notice}. This machine is paired with a different Felan server.` : `${notice}. This machine's sessions are not shared.`);
  return true;
}

async function awaitSignIn(dialogs: TuiDialogHost, pending: PendingSignIn, openBrowser: OpenBrowser) {
  const dismiss = new AbortController();
  const cancel = () => { if (!dismiss.signal.aborted) pending.cancel(); return undefined; };
  const prompt = dialogs.select(`Sign in to Felan\n\nCode: ${pending.userCode}\nOpen: ${pending.verificationUriComplete}`,
    [{ value: 'cancel', label: 'Cancel sign-in' }], { signal: dismiss.signal })
    .then(cancel, error => { cancel(); throw error; });
  try {
    openVerification(openBrowser, pending.verificationUriComplete);
    return await Promise.race([pending.wait(), prompt]);
  } finally { dismiss.abort(); await prompt; }
}

async function signOut(controller: TuiSessionController, dialogs: TuiDialogHost, account?: FelanAccount): Promise<boolean> {
  let signedOut = '';
  try {
    if (account && await account.current()) {
      await account.signOut(); signedOut = 'Signed out of Felan. ';
    }
  } catch { controller.setNotice('Could not sign out of Felan.'); return false; }
  const response = await controller.perform('remote.status', {});
  if (response.outcome !== 'accepted') {
    if (signedOut) controller.setNotice(`${signedOut}Could not check whether this machine is paired.`);
    return false;
  }
  if (!response.result.configured) {
    controller.setNotice(signedOut.trimEnd() || 'Not signed in to Felan. This machine is not paired.'); return true;
  }
  const choice = await dialogs.select("Also stop sharing this machine's sessions?", [
    { value: 'keep', label: 'Keep sharing this machine' }, { value: 'stop', label: 'Stop sharing and unpair this machine' },
  ]);
  if (choice !== 'stop') {
    controller.setNotice(`${signedOut}This machine remains paired. Its sharing settings are unchanged. ${sharedHistory}`); return true;
  }
  const result = await controller.perform('remote.configure', { action: 'logout' });
  if (result.outcome !== 'accepted') {
    if (signedOut) controller.setNotice(`${signedOut}Could not unpair this machine.`);
    return false;
  }
  controller.setNotice(`${signedOut}Stopped sharing and unpaired this machine. ${sharedHistory}`); return true;
}

async function pairMachine(controller: TuiSessionController, dialogs: TuiDialogHost, openBrowser: OpenBrowser, apiUrl?: string,
  flow?: { notice: string; origin: string; approve: ApprovePairing } | { reason: string }): Promise<boolean> {
  const signIn = flow && 'approve' in flow ? flow : undefined;
  const response = await controller.perform('remote.configure', { action: 'login', ...(apiUrl ? { apiUrl } : {}) });
  if (response.outcome !== 'accepted') {
    if (signIn) controller.setNotice(`${signIn.notice}. Could not start pairing this machine.`);
    return false;
  }
  const { pairing } = response.result;
  const mode = signIn && signIn.origin !== response.result.apiUrl
    ? { reason: 'This machine uses a different Felan server, so approve pairing in your browser.' } : flow;
  const result = pairing ? await awaitPairing(controller, dialogs, pairing, openBrowser, mode) : { status: response.result };
  const notice = signIn?.notice ?? 'Felan login saved';
  if ('notice' in result) {
    controller.setNotice(signIn ? `${notice}. ${result.notice}` : result.notice); return false;
  }
  const { status } = result;
  if (signIn) {
    controller.setNotice(status.configured ? pairedNotice(notice, status) : `${notice}. This machine's sessions are not shared.`);
  } else {
    controller.setNotice(status.configured && status.share === 'all' ? pairedNotice(notice, status)
      : pairing && status.state === 'connected' ? `${notice} · this machine is paired` : statusNotice(notice, status));
  }
  return true;
}

// The browser open is best-effort: the code and URL stay on screen whether or not a browser launches.
function openVerification(openBrowser: OpenBrowser, url: string): void {
  void Promise.resolve().then(() => openBrowser(url)).catch(() => {});
}

async function awaitPairing(controller: TuiSessionController, dialogs: TuiDialogHost, pairing: PairingInfo, openBrowser: OpenBrowser,
  mode?: { approve: ApprovePairing } | { reason: string }): Promise<PairingResult> {
  const dismiss = new AbortController();
  const approve = mode && 'approve' in mode ? mode.approve : undefined;
  const reason = mode && 'reason' in mode ? `${mode.reason}\n\n` : '';
  let cancelled = false;
  const prompt = dialogs.select(approve ? 'Waiting for Felan to pair this machine'
    : `${reason}Approve this machine on Felan\n\nCode: ${pairing.userCode}\nOpen: ${pairing.verificationUriComplete}`,
    [{ value: 'cancel', label: 'Cancel pairing' }], { signal: dismiss.signal })
    .then(() => { if (!dismiss.signal.aborted) cancelled = true; return undefined; });
  let fallback: string | undefined;
  let status: RemoteStatus | undefined;
  try {
    if (approve) {
      fallback = await Promise.race([Promise.resolve().then(() => cancelled ? undefined : approve(pairing.userCode))
        .then(() => undefined, approvalFallbackNotice), prompt]);
    } else openVerification(openBrowser, pairing.verificationUriComplete);
    while (!cancelled && !fallback) {
      await Promise.race([new Promise<void>(resolve => setTimeout(resolve, PAIRING_POLL_MS)), prompt]);
      if (cancelled) break;
      const response = await controller.perform('remote.status', {});
      if (cancelled) break;
      if (response.outcome !== 'accepted') return { notice: 'Felan login status is unavailable. Run /remote status to check it.' };
      if (!response.result.pairing && (response.result.state !== 'connecting' || approve && response.result.configured)) status = response.result;
      if (status) break;
    }
  } finally { dismiss.abort(); await prompt; }
  if (fallback && !cancelled) return awaitPairing(controller, dialogs, pairing, openBrowser, { reason: fallback });
  if (!status) {
    const response = await controller.perform('remote.configure', { action: 'cancel_pairing' });
    if (response.outcome !== 'accepted') return { notice: 'Could not cancel Felan pairing. Run /remote status to check it.' };
    const result = response.result;
    return { notice: result.message ? statusNotice('Felan login', result)
      : result.configured ? 'Felan login cancelled · reconnecting with the existing pairing' : 'Felan login cancelled.' };
  }
  if (status.state === 'stopped') return { notice: statusNotice('Felan login not completed', status) };
  return { status };
}

function approvalFallbackNotice(error: unknown): string {
  const kind = error instanceof FelanAccountError ? error.kind : undefined;
  switch (kind) {
    case 'denied': return 'Felan did not accept the automatic pairing approval, so approve this machine in your browser.';
    case 'expired': return 'The automatic pairing approval expired, so try approving this machine in your browser.';
    case 'unsupported': return 'This Felan server does not support automatic pairing, so approve this machine in your browser.';
    default: return 'Felan could not approve pairing automatically, so approve this machine in your browser.';
  }
}

function userLabel(user: ClientSignInGrant['user']): string {
  return uiText(user.email ?? user.name ?? '').replace(/\s+/gu, ' ').trim() || 'a Felan user';
}

function pairedNotice(notice: string, status: RemoteStatus): string {
  return `${notice} · this machine is paired${status.share === 'all'
    ? ' and shares every session. Use /remote share on-request to share only chosen sessions.' : '.'}`;
}

function requireSession(controller: TuiSessionController): string {
  if (!controller.sessionId) throw new Error('No session is attached. Use /new or /sessions.');
  return controller.sessionId;
}

function validApiUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return ['http:', 'https:'].includes(url.protocol) && !!url.hostname && !url.username && !url.password
      && !/[\\\s\u0000-\u001f\u007f-\u009f]/u.test(value) && !value.includes('fln_pat_');
  } catch { return false; }
}

function statusNotice(notice: string, status: RemoteStatus): string {
  if (status.message) return `${notice} · ${status.message}`;
  if (status.reason) return `${notice} · ${status.state}: ${status.reason}`;
  return !status.configured && status.share === 'all' ? `${notice}. Sharing starts after /remote login.` : notice;
}

async function showStatus(dialogs: TuiDialogHost, status: RemoteStatus, account?: FelanAccount): Promise<void> {
  const signIn = await account?.current().catch(() => undefined);
  await dialogs.select(`Remote ${status.state}${status.reason ? ` · ${status.reason}` : ''}`, [
    ...(status.message ? [{ value: 'message', label: status.message }] : []),
    { value: 'sign-in', label: signIn ? `Signed in as ${userLabel(signIn.user)}` : 'Not signed in' },
    { value: 'host', label: `Host: ${status.host?.id.slice(0, 8) ?? 'not registered'} · ${status.configured ? 'paired' : 'not paired'}` },
    { value: 'share', label: `Share: ${status.share}` },
    { value: 'summary', label: `${status.pending} pending events · ${status.sessions} shared sessions` },
    ...status.projects.map(project => ({ value: project.id, label: `Project: ${project.name} · ${project.path}` })),
    ...(!status.projects.length ? [{ value: 'projects', label: 'No remote projects open' }] : []),
    { value: 'api', label: `API: ${status.apiUrl}` },
    ...(status.supported ? [{ value: 'supported', label: `Supported protocol: ${status.supported.protocol.join(', ')} · row schema: ${status.supported.rowSchemaVersion.join(', ')}` }] : []),
  ]);
}

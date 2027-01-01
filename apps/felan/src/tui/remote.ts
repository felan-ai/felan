import type { AutocompleteItem } from '@earendil-works/pi-tui';
import type { ClientSignInGrant, OperationParams, RemoteStatus } from '@felan-ai/session-protocol';
import type { TuiSessionController } from './controller.js';
import type { TuiDialogHost } from './dialogs.js';
import type { OpenBrowser } from './browser.js';
import { apiOrigin, sameAccount } from '../client/account/api.js';
import { FelanAccountError } from '../client/account/error.js';
import type { FelanAccount, PendingSignIn } from '../client/account/index.js';
import { uiText } from '../client/ui.js';

const usage = 'Usage: /remote [status|on|off|login [apiUrl]|logout|devices|share all|on-request|open [name]|close]';
const loginUsage = 'Usage: /remote login [http(s)://apiUrl]';
const completions = ['status', 'on', 'off', 'login', 'logout', 'devices', 'share all', 'share on-request', 'open', 'close'];
const accountActions = ['status', 'login', 'logout', 'devices'];
const unsupportedSignIn = 'Felan does not support signing in from this device yet.';
const sharedHistory = 'Already shared history stays on Felan.';

export function remoteCompletions(prefix: string, stored = false): AutocompleteItem[] {
  return (stored ? accountActions : completions).filter(value => value.startsWith(prefix)).map(value => ({ value, label: value }));
}

export function remoteHistoryInput(text: string): string {
  return /^\/remote\s+login(?=\s|$)/u.test(text.trim()) ? '/remote login' : text;
}

export async function submitRemoteInput(controller: TuiSessionController, dialogs: TuiDialogHost, argument: string, openBrowser: OpenBrowser, account: FelanAccount): Promise<boolean> {
  const [, action = 'status', rest = ''] = /^(\S+)(?:\s+([\s\S]*))?$/u.exec(argument.trim()) ?? [];
  if (controller.stored && completions.some(value => value.split(' ')[0] === action) && !accountActions.includes(action)) controller.refuseOwnDevice();
  const daemonSupportsRemote = controller.client.status === 'ready'
    && (['remote.status', 'remote.configure', 'session.remote'] as const).every(op => controller.client.capabilities?.operations.includes(op));
  if (!daemonSupportsRemote && !(accountActions.includes(action) && (controller.stored || controller.client.status !== 'ready'))) {
    controller.setNotice('Remote sessions are not available from this daemon'); return false;
  }
  if (!completions.some(value => value.split(' ')[0] === action) || !['login', 'share', 'open'].includes(action) && rest) {
    controller.setNotice(usage); return false;
  }
  if (action === 'status') {
    if (!daemonSupportsRemote) {
      const current = await account.current().catch(() => undefined);
      controller.setNotice(current ? `Signed in as ${userLabel(current.user)}.` : 'Not signed in to Felan.'); return true;
    }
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
  if (action === 'login') return signIn(controller, dialogs, openBrowser, account, rest, daemonSupportsRemote);
  if (action === 'logout') return signOut(controller, dialogs, account, daemonSupportsRemote);
  if (action === 'devices') return showDevices(controller, dialogs, account);
  let params: OperationParams<'remote.configure'>;
  let notice: string;
  if (action === 'share') {
    if (rest !== 'all' && rest !== 'on-request') { controller.setNotice(usage); return false; }
    params = { action: 'share', share: rest };
    notice = rest === 'all' ? 'Sharing all sessions with Felan' : 'Sharing sessions on request. Use /remote on to share a session.';
  } else {
    requireSession(controller);
    const cwd = controller.localCwd;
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

async function signIn(controller: TuiSessionController, dialogs: TuiDialogHost, openBrowser: OpenBrowser, account: FelanAccount, apiUrl: string, daemonSupportsRemote: boolean): Promise<boolean> {
  let requestedOrigin: string | undefined;
  try { if (apiUrl) requestedOrigin = apiOrigin(apiUrl); }
  catch { controller.setNotice(loginUsage); return false; }
  const response = daemonSupportsRemote ? await controller.perform('remote.status', {}) : undefined;
  if (response && response.outcome !== 'accepted') return false;
  const status = response?.result;
  let current: Awaited<ReturnType<FelanAccount['current']>>;
  try { current = await account.current(); }
  catch { controller.setNotice('Could not check the Felan sign-in.'); return false; }
  const origin = requestedOrigin ?? status?.apiUrl ?? current?.apiUrl ?? 'https://app.felan.ai';
  const { protocol, hostname } = new URL(origin);
  if (protocol === 'http:' && !['localhost', '127.0.0.1', '[::1]', 'host.docker.internal'].includes(hostname)) {
    controller.setNotice('The Felan API URL must use HTTPS. HTTP is allowed only for local hosts.'); return false;
  }
  const paired = status !== undefined && isPairedForLogin(status);
  const pairedHere = paired && status.apiUrl === origin;
  let share = false;
  let signedIn: Awaited<ReturnType<PendingSignIn['wait']>> | undefined;
  try {
    if (paired) {
      if (current?.apiUrl === origin) {
        const notice = `Already signed in as ${userLabel(current.user)}`;
        controller.setNotice(pairedHere ? pairedNotice(notice, status) : `${notice}. This device is paired with a different Felan server.`);
        return true;
      }
    }
    if (status && !paired) {
      const choice = await dialogs.select("Also share this device's sessions with your other devices?", [
        { value: 'yes', label: 'Yes, share every session' }, { value: 'no', label: 'No, only see my sessions' },
      ]);
      if (choice !== 'yes' && choice !== 'no') { controller.setNotice('Felan sign-in was cancelled.'); return false; }
      share = choice === 'yes';
    }
    const pending = await account.startSignIn({ apiUrl: origin, ...(share && status ? { machine: status.registration } : {}) });
    signedIn = await awaitSignIn(dialogs, pending, openBrowser);
  } catch (error) {
    if (error instanceof FelanAccountError) controller.setNotice(error.kind === 'unsupported' ? unsupportedSignIn : error.message);
    else controller.setNotice('Could not sign in to Felan.');
    return false;
  }
  if (!signedIn) { controller.setNotice('Felan sign-in was cancelled.'); return false; }
  if (current && !sameAccount(current, { apiUrl: origin, user: signedIn.user })) await controller.accountChanged('changed');
  const notice = `Signed in as ${userLabel(signedIn.user)}`;
  if (signedIn.machine) {
    const configured = await controller.perform('remote.configure', { action: 'login', apiUrl: origin, credential: signedIn.machine.credential })
      .catch(() => undefined);
    if (configured?.outcome !== 'accepted') {
      controller.setNotice(`${notice}. Could not share this device. Run /remote login again.`); return false;
    }
    const result = configured.result;
    if (result.message || result.state === 'stopped' && result.reason) controller.setNotice(statusNotice(notice, result));
    else if (result.state === 'stopped') controller.setNotice(`${notice} · stopped`);
    else controller.setNotice(pairedNotice(notice, result));
    return true;
  }
  controller.setNotice(pairedHere ? pairedNotice(notice, status) : !status ? `${notice}.` : paired
    ? `${notice}. This device is paired with a different Felan server.` : `${notice}. This device's sessions are not shared.`);
  return true;
}

function isPairedForLogin(status: RemoteStatus): boolean {
  return status.configured && !(status.state === 'stopped'
    && (status.reason === 'invalid_pat' || status.reason === 'host_revoked' || status.reason === 'not_a_member'));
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

const removeDeviceWarning = 'Could not remove this device on Felan. Remove it under Settings > Account > Devices.';

async function signOut(controller: TuiSessionController, dialogs: TuiDialogHost, account: FelanAccount, daemonSupportsRemote: boolean): Promise<boolean> {
  const response = daemonSupportsRemote ? await controller.perform('remote.status', {}) : undefined;
  if (response && response.outcome !== 'accepted' && !controller.stored) return false;
  const status = response?.outcome === 'accepted' ? response.result : undefined;
  let signedIn: Awaited<ReturnType<FelanAccount['current']>>;
  try { signedIn = await account.current(); }
  catch { controller.setNotice('Could not check the Felan sign-in.'); return false; }
  if (status?.configured) {
    const choice = await dialogs.select("Also stop sharing this device's sessions?", [
      { value: 'keep', label: 'Keep sharing this device' }, { value: 'stop', label: 'Stop sharing and unpair this device' },
    ]);
    if (choice !== 'keep' && choice !== 'stop') return false;
    if (choice === 'stop') return stopSharing(controller, account, status, signedIn?.apiUrl);
  }
  try { if (signedIn) await account.signOut(); }
  catch { controller.setNotice('Could not sign out of Felan.'); return false; }
  if (signedIn || controller.stored) await controller.accountChanged('signed-out');
  const prefix = signedIn ? 'Signed out of Felan. ' : '';
  controller.setNotice(status?.configured
    ? `${prefix}This device remains paired. Its sharing settings are unchanged. ${sharedHistory}`
    : prefix.trimEnd() || 'Not signed in to Felan. This device is not paired.');
  return true;
}

async function stopSharing(controller: TuiSessionController, account: FelanAccount, status: RemoteStatus, signInApiUrl: string | undefined, currentId?: string): Promise<boolean> {
  const signedIn = signInApiUrl !== undefined;
  let failed = !signedIn;
  let clearFailed = false;
  if (signedIn) {
    const id = currentId ?? await account.deviceId().catch(() => undefined);
    // The sign-in can remove the daemon's entry only on its own server. When the daemon has not reported its host,
    // removing this client's device covers it only if the platform links the two.
    let hostRemoved = !status.configured;
    if (status.configured && status.apiUrl === signInApiUrl) {
      if (status.host?.id) {
        try { await account.revokeDevice(status.host.id, { ignoreNotFound: true }); hostRemoved = true; } catch { /* reported as failed below */ }
      } else if (id) {
        hostRemoved = (await account.devices().catch(() => [])).some(device => device.id === id && device.pairing !== undefined);
      }
    }
    if (id) {
      try { await account.revokeDevice(id); } catch { failed = true; }
    } else failed = true;
    if (!hostRemoved) failed = true;
    try { await account.clearSignIn(); await controller.accountChanged('signed-out'); } catch { clearFailed = true; }
  }
  const result = status.configured ? await controller.perform('remote.configure', { action: 'logout' }).catch(() => undefined) : undefined;
  if (status.configured && result?.outcome !== 'accepted') {
    controller.setNotice(`Could not unpair this device.${clearFailed ? ' Could not clear the local Felan sign-in.' : ''}${failed ? ` ${removeDeviceWarning}` : ''}`); return false;
  }
  if (clearFailed) {
    controller.setNotice(`Could not clear the local Felan sign-in.${failed ? ` ${removeDeviceWarning}` : ''}`); return false;
  }
  controller.setNotice([signedIn ? 'Signed out of Felan.' : '',
    status.configured ? `Stopped sharing and unpaired this device. ${sharedHistory}` : failed ? '' : 'Removed this device.',
    failed ? removeDeviceWarning : ''].filter(Boolean).join(' '));
  return true;
}

async function showDevices(controller: TuiSessionController, dialogs: TuiDialogHost, account: FelanAccount): Promise<boolean> {
  try {
    const signedIn = await account.current();
    if (!signedIn) {
      controller.setNotice('Sign in with /remote login to see your devices.'); return false;
    }
    const devices = await account.devices();
    if (!devices.length) { controller.setNotice('No devices found.'); return true; }
    const selected = await dialogs.select('Devices', devices.map(device => ({
      value: device.id,
      label: [uiText(device.name), device.current ? 'this device' : '', device.signIn?.client ?? '', device.pairing ? 'shares sessions' : ''].filter(Boolean).join(' · '),
    })));
    const device = devices.find(item => item.id === selected);
    if (!device) return false;
    const action = await dialogs.select(uiText(device.name), [{ value: 'remove', label: 'Remove device' }]);
    if (action !== 'remove' || !await dialogs.confirm('Remove device?', `Remove ${uiText(device.name)} from Felan?`)) return false;
    if (device.current) {
      if (controller.stored && !controller.client.capabilities?.operations.includes('remote.status')) {
        await account.revokeDevice(device.id); await account.clearSignIn(); await controller.accountChanged('signed-out');
        controller.setNotice('Signed out of Felan. Removed this device.'); return true;
      }
      const response = await controller.perform('remote.status', {});
      if (response.outcome !== 'accepted') return false;
      return stopSharing(controller, account, response.result, signedIn.apiUrl, device.id);
    }
    await account.revokeDevice(device.id);
    controller.setNotice('Removed device from Felan.'); return true;
  } catch {
    controller.setNotice('Could not load or remove devices on Felan.'); return false;
  }
}

// The browser open is best-effort: the code and URL stay on screen whether or not a browser launches.
function openVerification(openBrowser: OpenBrowser, url: string): void {
  void Promise.resolve().then(() => openBrowser(url)).catch(() => {});
}

function userLabel(user: ClientSignInGrant['user']): string {
  return uiText(user.email ?? user.name ?? '').replace(/\s+/gu, ' ').trim() || 'a Felan user';
}

function pairedNotice(notice: string, status: RemoteStatus): string {
  return `${notice} · this device is paired${status.share === 'all'
    ? ' and shares every session. Use /remote share on-request to share only chosen sessions.' : '.'}`;
}

function requireSession(controller: TuiSessionController): string {
  if (!controller.sessionId) throw new Error('No session is attached. Use /new or /sessions.');
  return controller.sessionId;
}

function statusNotice(notice: string, status: RemoteStatus): string {
  if (status.message) return `${notice} · ${status.message}`;
  if (status.reason) return `${notice} · ${status.state}: ${status.reason}`;
  return !status.configured && status.share === 'all' ? `${notice}. Sharing starts after /remote login.` : notice;
}

async function showStatus(dialogs: TuiDialogHost, status: RemoteStatus, account: FelanAccount): Promise<void> {
  const signIn = await account.current().catch(() => undefined);
  await dialogs.select(`Remote ${status.state}${status.reason ? ` · ${status.reason}` : ''}`, [
    ...(status.message ? [{ value: 'message', label: status.message }] : []),
    { value: 'sign-in', label: signIn ? `Signed in as ${userLabel(signIn.user)}` : 'Not signed in' },
    { value: 'host', label: `Host: ${status.host?.id.slice(0, 8) ?? 'not registered'} · ${status.configured ? 'paired' : 'not paired'}` },
    { value: 'share', label: `Share: ${status.share}` },
    ...(status.workspaceAccess === undefined ? [] : [{ value: 'workspace', label: `Workspace access: ${status.workspaceAccess}` }]),
    { value: 'summary', label: `${status.pending} pending events · ${status.sessions} shared sessions` },
    ...status.projects.map(project => ({ value: project.id, label: `Project: ${project.name} · ${project.path}` })),
    ...(!status.projects.length ? [{ value: 'projects', label: 'No remote projects open' }] : []),
    { value: 'api', label: `API: ${status.apiUrl}` },
    ...(status.supported ? [{ value: 'supported', label: `Supported protocol: ${status.supported.protocol.join(', ')} · row schema: ${status.supported.rowSchemaVersion.join(', ')}` }] : []),
  ]);
}

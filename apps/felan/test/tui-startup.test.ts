import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { ScrollView, TuiAltScreen, stripTerminalSequences, type ProgramStatus, type Terminal } from '@earendil-works/pi-tui';
import { identityFor } from '../../daemon/src/daemon/target.js';
import { CLIENT_API_PATHS, type ClientSignInStartRequest, type Interaction, type Operation, type RemoteStatus, type SetupJob } from '@felan-ai/session-protocol';
import { SessionClient } from '../src/client/client.js';
import { TuiSessionController } from '../src/tui/controller.js';
import type { TuiPreferencesUpdate } from '../src/tui/preferences-schema.js';
import { runDaemonTerminal } from '../src/tui/run.js';
import { TERMINAL_INTERACTION_KINDS } from '../src/tui/interactions.js';
import { FakeTransport, remoteRegistration, snapshot } from './client-fixtures.js';
import { checkForFelanUpdate, detectFelanInstallation, felanUpdateCommand } from '../src/update.js';
import { AgentRailEditor } from '../src/subagents/agent-navigator.js';

vi.mock('../src/update.js', () => ({ checkForFelanUpdate: vi.fn(), detectFelanInstallation: vi.fn(), felanUpdateCommand: vi.fn() }));
beforeEach(() => {
  vi.mocked(checkForFelanUpdate).mockResolvedValue(undefined);
  vi.mocked(detectFelanInstallation).mockReturnValue({ kind: 'npm-prefix', packageDirectory: '/npm/lib/node_modules/@felan-ai/felan', prefix: '/npm' });
  vi.mocked(felanUpdateCommand).mockReturnValue('felan update');
});

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); vi.restoreAllMocks(); });
const deviceCode = 'd'.repeat(43);
const userCode = 'BCDF-GHJK';
const credential = 'fln_pat_fixture_startup_machine';
const hostId = '12345678-1234-1234-1234-123456789abc';
const machine = { credential, host: { id: hostId, teamId: '22345678-1234-1234-1234-123456789abc' } };
const user = { id: '32345678-1234-1234-1234-123456789abc', email: 'fixture@example.com' };
const remoteStatus: RemoteStatus = { configured: false, share: 'on-request', state: 'off', apiUrl: 'https://app.felan.ai',
  registration: remoteRegistration, projects: [], pending: 0, sessions: 0 };
const question: Interaction = { id: 'model-question', scope: { kind: 'host' }, createdAt: 1, state: 'waiting', request: { kind: 'input', title: 'Model question must wait' } };

async function fixture(options: { provider?: boolean; statusAvailable?: boolean; createError?: boolean; askBeforeAttach?: boolean; dependencies?: boolean; blocked?: boolean; loginFailure?: boolean; catalogGate?: Promise<void>; preferences?: TuiPreferencesUpdate; incompatibleWork?: number; compositionMismatch?: boolean; buildMismatch?: 'version' | 'composition'; remote?: boolean; remoteNeed?: string } = {}) {
  const directory = await mkdtemp(join(tmpdir(), 'tui-startup-')); const fake = new FakeTransport();
  await mkdir(join(directory, 'tui'));
  await writeFile(join(directory, 'tui/settings.json'), JSON.stringify({ showImages: false, ...options.preferences }));
  const operations: Operation[] = ['attach', 'detach', 'sessions.create', 'prompt', 'interaction.answer',
    'host.setup.catalog', 'host.setup.start', 'host.setup.read', 'host.setup.answer', 'host.setup.cancel', 'host.setup.open_link',
    ...(options.remote ? ['remote.status', 'remote.configure', 'session.remote'] as const : []),
    ...(options.statusAvailable === false ? [] : ['host.status' as const])];
  const composition = { managerPackage: '@fixture/manager', managerVersion: 'fixture', providerDigest: 'a'.repeat(64), configDigest: 'b'.repeat(64) };
  const client = new SessionClient({ target: { kind: 'isolated', directory, namespaceId: 'startup-test' }, kind: 'tui', clientVersion: 'fixture',
    interactionKinds: [...TERMINAL_INTERACTION_KINDS], connector: fake.connector, retries: 0,
    expectedDaemonVersion: options.buildMismatch === 'version' ? 'installed' : 'fixture', expectedComposition: { ...composition,
      ...(options.compositionMismatch ? { providerDigest: 'd'.repeat(64) } : {}),
      ...(options.buildMismatch === 'composition' ? { managerVersion: 'installed' } : {}) } });
  let daemonVersion = 'fixture'; let identity = identityFor(client.target, 'instance'); const controller = new TuiSessionController(client);
  const terminal = new TestTerminal(); const tui = new TuiAltScreen(terminal); const abort = new AbortController();
  let loggedIn = options.provider ?? false; let cancelled = false;
  const openBrowser = vi.fn(async (_url: string) => undefined);
  let signIn: ClientSignInStartRequest | undefined;
  const approved = Promise.withResolvers<void>();
  const fetcher = options.remote && vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    const url = new URL(String(input));
    const expiresAt = Date.now() + 120_000;
    if (url.pathname === CLIENT_API_PATHS.signInStart) {
      signIn = JSON.parse(String(init?.body)) as ClientSignInStartRequest;
      return Response.json({ deviceCode, userCode, verificationUri: `${url.origin}/connect`,
        verificationUriComplete: `${url.origin}/connect?code=${userCode}`, interval: 1, expiresAt });
    }
    if (url.pathname === CLIENT_API_PATHS.signInPoll && signIn) {
      await approved.promise;
      return Response.json({ device: { id: signIn.device.id }, user, machine, accessToken: 'fixture-access-token', refreshToken: 'fixture-refresh-token', expiresAt });
    }
    return new Response(null, { status: 404 });
  });
  const waiting: SetupJob = { id: 'login-job', kind: 'login', state: 'waiting', message: 'Waiting for credentials',
    prompt: { id: 'key', kind: 'input', message: 'Secret API key', secret: true } };
  fake.onSend = (request, connection) => {
    switch (request.op) {
      case 'hello': fake.reply(request, { attachmentId: 'client', principal: 'principal', daemonVersion, protocol: 1, composition,
        identity, operations, interactionKinds: [...TERMINAL_INTERACTION_KINDS] }, connection); break;
      case 'host.status': fake.reply(request, { identity, daemonVersion, protocol: 1, state: options.blocked ? 'blocked' : 'ready',
        ...(options.blocked ? { blocked: { recoverable: true, since: 1, message: 'Fixture cleanup failed.' } } : {}),
        active: { sessions: 0, runs: 0, work: options.incompatibleWork ?? 0, attachments: 0 }, setupNeeds: [
          ...loggedIn ? [] : [{ code: 'provider', message: 'No model available' }],
          ...options.remoteNeed ? [{ code: 'remote', message: options.remoteNeed }] : [],
        ] }, connection); break;
      case 'sessions.create':
        if (options.createError) fake.frame({ v: 1, re: request.id, outcome: 'rejected', error: { code: 'invalid_request', message: 'Invalid working directory.', retryable: false } }, connection);
        else fake.reply(request, { sessionId: 'session' }, connection);
        break;
      case 'attach':
        if (options.askBeforeAttach) fake.frame({ v: 1, interaction: question }, connection);
        fake.reply(request, { attachmentId: 'binding', snapshot: snapshot() }, connection); break;
      case 'host.setup.catalog': {
        const reply = () => fake.reply(request, { providers: [{ id: 'provider', label: 'Fixture provider', configured: loggedIn, subscription: false, apiKeyLogin: true, methods: ['api_key'] }],
          credentials: [], dependencies: options.dependencies
            ? [{ id: 'dependency', label: 'Optional dependency', description: 'Reviewed install', enabled: true, available: false, installable: true, needsSetup: true }] : [] }, connection);
        if (options.catalogGate) void options.catalogGate.then(reply); else reply();
        break;
      }
      case 'host.setup.start':
        cancelled = false;
        fake.reply(request, options.loginFailure ? { ...waiting, state: 'failed', message: 'Authentication failed' } : waiting, connection); break;
      case 'host.setup.cancel': cancelled = true; fake.reply(request, {}, connection); break;
      case 'host.setup.read': fake.reply(request, cancelled ? { id: 'login-job', kind: 'login', state: 'cancelled', message: 'Cancelled' } : loggedIn ? { id: 'login-job', kind: 'login', state: 'completed', message: 'Done' } : waiting, connection); break;
      case 'host.setup.answer': loggedIn = true; fake.reply(request, {}, connection); break;
      case 'prompt': fake.reply(request, { runId: 'run' }, connection); break;
      case 'remote.status': fake.reply(request, remoteStatus, connection); break;
      case 'remote.configure': {
        if (request.params.action === 'login') fake.reply(request, { ...remoteStatus, configured: true, state: 'connecting',
          share: 'all', apiUrl: request.params.apiUrl, host: { id: hostId } }, connection);
        else fake.reply(request, remoteStatus, connection);
        break;
      }
      default: fake.reply(request, {}, connection);
    }
  };
  let running: Promise<void> | undefined;
  cleanups.push(async () => { abort.abort(); if (running) await running.catch(() => {}); approved.resolve(); await controller.dispose(); await rm(directory, { recursive: true, force: true }); });
  return { client, controller, terminal, tui, fake, abort, directory, fetcher, openBrowser, approveSignIn: approved.resolve,
    replaceDaemon(version: string) { daemonVersion = version; identity = identityFor(client.target, version); fake.lose(); },
    start(extra: Partial<Parameters<typeof runDaemonTerminal>[1]> = {}) {
      running = runDaemonTerminal(controller, { cwd: directory, clientConfigDir: directory, terminal, createTui: () => tui, signal: abort.signal, openBrowser, ...extra });
      void running.catch(() => {}); return running;
    },
    text() { tui.renderNow(true); return stripTerminalSequences(tui.getScreenLines().join('\n')); },
  };
}

async function selectLoginProvider(f: Awaited<ReturnType<typeof fixture>>) {
  await vi.waitFor(() => expect(f.text()).toContain('Select authentication method:'));
  f.terminal.input('\x1b[B'); f.terminal.input('\r');
  await vi.waitFor(() => expect(f.text()).toContain('Select provider to configure:'));
  f.terminal.input('\r');
  await vi.waitFor(() => expect(f.text()).toContain('Secret API key'));
}

it('shows the folder as the terminal title until a session is attached, then the session name', async () => {
  const f = await fixture({ provider: true });
  f.start(); await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  expect(f.terminal.titles[0]).toMatch(/^tui-startup-/); expect(f.terminal.titles.at(-1)).toBe('fixture');
});

it('applies persisted fullscreen controls and quiet startup to the active terminal', async () => {
  const scroll = vi.spyOn(ScrollView.prototype, 'setScrollbar');
  const wheel = vi.spyOn(TuiAltScreen.prototype, 'setWheelScrollLines');
  const cursor = vi.spyOn(TuiAltScreen.prototype, 'setShowHardwareCursor');
  const clear = vi.spyOn(TuiAltScreen.prototype, 'setClearOnShrink');
  const f = await fixture({ provider: true, preferences: { quietStartup: true, fullscreenScrollbar: 'hidden',
    fullscreenCopyOnSelect: false, fullscreenWheelScrollLines: 5, hardwareCursor: true, clearOnShrink: true } });
  f.start(); await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  expect(scroll).toHaveBeenCalledWith('hidden'); expect(wheel).toHaveBeenCalledWith(5);
  expect(cursor).toHaveBeenCalledWith(true); expect(clear).toHaveBeenCalledWith(true);
  expect(f.tui.getCopyOnSelect()).toBe(false); expect(f.text()).not.toContain('Felan Code'); expect(f.text()).not.toContain('find and fix the failing test');
});

it('shows an update notice without waiting for the version check before attaching', async () => {
  let complete!: (version: string) => void;
  vi.mocked(checkForFelanUpdate).mockImplementationOnce(() => new Promise(resolve => { complete = resolve; }));
  const f = await fixture({ provider: true }); f.start();
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  expect(f.terminal.active).toBe(true);
  await vi.waitFor(() => expect(checkForFelanUpdate).toHaveBeenCalled());
  complete('99.0.0');
  await vi.waitFor(() => expect(f.text()).toContain('Felan 99.0.0 is available'));
  expect(f.controller.notes).toContainEqual(expect.objectContaining({
    text: 'Felan 99.0.0 is available. Exit Felan Code and run `felan update` to upgrade.',
  }));
  expect(felanUpdateCommand).toHaveBeenCalledWith(vi.mocked(detectFelanInstallation).mock.results.at(-1)?.value);
});

it.each([
  ['pnpm add --global @felan-ai/felan@latest', 'Felan 99.0.0 is available. Exit Felan Code and run `pnpm add --global @felan-ai/felan@latest` to upgrade.'],
  [undefined, 'Felan 99.0.0 is available. Update it with the package manager that installed Felan Code.'],
])('shows the installation-specific update notice for %s', async (command, message) => {
  vi.mocked(checkForFelanUpdate).mockResolvedValueOnce('99.0.0');
  vi.mocked(felanUpdateCommand).mockReturnValueOnce(command);
  const f = await fixture({ provider: true }); f.start();
  await vi.waitFor(() => expect(f.controller.notes).toContainEqual(expect.objectContaining({ text: message })));
});

it('cancels the update check on exit and ignores late results', async () => {
  let complete!: (version: string) => void; let signal!: AbortSignal;
  vi.mocked(checkForFelanUpdate).mockImplementationOnce(options => {
    signal = options!.signal!;
    return new Promise(resolve => { complete = resolve; });
  });
  const f = await fixture({ provider: true }); const running = f.start();
  await vi.waitFor(() => expect(signal).toBeDefined());
  f.abort.abort(); await running;
  expect(signal.aborted).toBe(true);
  complete('99.0.0'); await Promise.resolve();
  expect(f.controller.notice).not.toContain('99.0.0');
});

it('opens login once and starts a session without sending either initial input', async () => {
  const history = vi.spyOn(AgentRailEditor.prototype, 'addToHistory');
  const f = await fixture({ dependencies: true }); f.start({ initialDraft: 'retained draft', initialMessage: 'original prompt' });
  await selectLoginProvider(f);
  expect(f.terminal.active).toBe(true); expect(f.client.status).toBe('ready'); expect(f.controller.sessionId).toBeUndefined();
  expect(f.fake.requests.some(request => request.op === 'sessions.create' || request.op === 'prompt')).toBe(false);
  f.terminal.input('test-api-key'); f.terminal.input('\r');
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  expect(f.text()).toContain('retained draft'); expect(f.text()).not.toContain('Select authentication method:');
  expect(f.fake.requests.filter(request => request.op === 'host.setup.catalog')).toHaveLength(1);
  expect(f.fake.requests.filter(request => request.op === 'host.setup.start').map(request => request.params)).toEqual([
    { kind: 'login', provider: 'provider', method: 'api_key' },
  ]);
  expect(f.fake.requests.filter(request => request.op === 'sessions.create')).toHaveLength(1);
  expect(f.fake.requests.filter(request => request.op === 'prompt')).toHaveLength(0);
  expect(history).toHaveBeenCalledWith('original prompt'); expect(history).toHaveBeenCalledWith('retained draft');
});

it('retains the initial message when login is dismissed and starts a session after a later manual login', async () => {
  const f = await fixture(); f.start({ initialMessage: 'review before sending', resume: true });
  await vi.waitFor(() => expect(f.text()).toContain('Select authentication method:'));
  f.terminal.input('\x1b');
  await vi.waitFor(() => expect(f.controller.notice).toContain('No model is available. Use /login, then /new.'));
  expect(f.terminal.active).toBe(true); expect(f.text()).toContain('review before sending');
  expect(f.fake.requests.some(request => request.op === 'sessions.create')).toBe(false);
  f.terminal.input('\x03'); f.terminal.input('/login'); f.terminal.input('\r');
  await selectLoginProvider(f);
  f.terminal.input('test-api-key'); f.terminal.input('\r');
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  expect(f.text()).toContain('review before sending');
  expect(f.fake.requests.filter(request => request.op === 'prompt')).toHaveLength(0);
});

it('keeps initial input recoverable and never submits it when an active login job is cancelled', async () => {
  const f = await fixture(); f.start({ initialMessage: 'unsent initial request' });
  await selectLoginProvider(f); f.terminal.input('\x1b');
  await vi.waitFor(() => expect(f.fake.requests.some(request => request.op === 'host.setup.cancel')).toBe(true));
  await vi.waitFor(() => expect(f.text()).toContain('Select provider to configure:'));
  f.terminal.input('\x1b');
  await vi.waitFor(() => expect(f.text()).toContain('Select authentication method:')); f.terminal.input('\x1b');
  await vi.waitFor(() => expect(f.controller.notice).toContain('No model is available. Use /login, then /new.'));
  expect(f.text()).toContain('unsent initial request');
  expect(f.fake.requests.some(request => request.op === 'sessions.create' || request.op === 'prompt')).toBe(false);
});

it('shows manual login instructions after a failed automatic login', async () => {
  const f = await fixture({ loginFailure: true }); f.start({ initialDraft: 'save this draft' });
  await vi.waitFor(() => expect(f.text()).toContain('Select authentication method:'));
  f.terminal.input('\x1b[B'); f.terminal.input('\r');
  await vi.waitFor(() => expect(f.text()).toContain('Select provider to configure:')); f.terminal.input('\r');
  await vi.waitFor(() => expect(f.controller.notice).toContain('No model is available. Use /login, then /new.'));
  expect(f.text()).toContain('save this draft');
  expect(f.fake.requests.some(request => request.op === 'sessions.create' || request.op === 'prompt')).toBe(false);
});

it('keeps a blocked host on the existing recovery path even with no provider', async () => {
  const f = await fixture({ blocked: true, dependencies: true }); f.start({ initialMessage: 'unsent initial request' });
  await vi.waitFor(() => expect(f.controller.notice).toBe('Daemon shutdown failed: Fixture cleanup failed. Use /daemon restart force to retry cleanup.'));
  expect(f.text()).toContain('unsent initial request');
  expect(f.fake.requests.some(request => request.op.startsWith('host.setup.') || request.op === 'sessions.create' || request.op === 'prompt')).toBe(false);
});

it.each(['overlay', 'shutdown'] as const)('does not open automatic login when startup meets %s during catalog loading', async interruption => {
  let releaseCatalog!: () => void;
  const f = await fixture({ catalogGate: new Promise(resolve => { releaseCatalog = resolve; }) });
  const running = f.start();
  await vi.waitFor(() => expect(f.fake.requests.some(request => request.op === 'host.setup.catalog')).toBe(true));
  if (interruption === 'overlay') {
    const overlay = f.tui.showOverlay({ render: () => ['Other dialog'], invalidate() {} });
    releaseCatalog();
    await vi.waitFor(() => expect(f.controller.notice).toContain('No model is available.'));
    expect(f.text()).toContain('Other dialog'); expect(f.text()).not.toContain('Select authentication method:');
    overlay.hide();
  } else {
    f.abort.abort(); releaseCatalog(); await running;
    expect(f.terminal.active).toBe(false);
  }
  expect(f.fake.requests.some(request => request.op === 'host.setup.start' || request.op === 'sessions.create')).toBe(false);
});

it('keeps the capability-absence fallback and propagates unrelated session-creation errors', async () => {
  const fallback = await fixture({ statusAvailable: false }); fallback.start();
  await vi.waitFor(() => expect(fallback.controller.sessionId).toBe('session'));
  expect(fallback.fake.requests.some(request => request.op === 'host.status')).toBe(false);
  const broken = await fixture({ provider: true, createError: true });
  await expect(broken.start()).rejects.toThrow('Invalid working directory'); expect(broken.terminal.active).toBe(false);
});

it('does not swallow fatal connection errors as provider setup', async () => {
  const f = await fixture(); vi.spyOn(f.client, 'connect').mockRejectedValueOnce(new Error('Connection failed.'));
  await expect(f.start()).rejects.toThrow('Connection failed.'); expect(f.terminal.active).toBe(false);
  expect(f.controller.notice).not.toContain('No model is available');
});

it.each(['complete', 'cancel'] as const)('queues an arriving model question until secret setup %ss', async finish => {
  const f = await fixture(); f.start(); await selectLoginProvider(f);
  f.fake.frame({ v: 1, interaction: question });
  await vi.waitFor(() => expect(f.client.getInteractions()).toHaveLength(1));
  expect(f.text()).toContain('Secret API key'); expect(f.text()).not.toContain('Model question must wait');
  f.terminal.input('private-credential');
  expect(f.text()).not.toContain('private-credential');
  expect(f.fake.requests.some(request => request.op === 'interaction.answer')).toBe(false);
  f.terminal.input(finish === 'complete' ? '\r' : '\x1b');
  if (finish === 'cancel') {
    await vi.waitFor(() => expect(f.text()).toContain('Select provider to configure:')); f.terminal.input('\x1b');
    await vi.waitFor(() => expect(f.text()).toContain('Select authentication method:')); f.terminal.input('\x1b');
  }
  await vi.waitFor(() => expect(f.text()).toContain('Model question must wait'), { timeout: 3_000 });
  const answers = f.fake.requests.filter(request => request.op === 'host.setup.answer');
  expect(answers).toHaveLength(finish === 'complete' ? 1 : 0);
  f.terminal.input('\x1b');
  await vi.waitFor(() => expect(f.fake.requests.some(request => request.op === 'interaction.answer')).toBe(true));
  expect(JSON.stringify(f.fake.requests.filter(request => request.op === 'interaction.answer'))).not.toContain('private-credential');
});

it.each([true, false])('opens no add-on dialog before or after attachment (host.status supported: %s)', async statusAvailable => {
  const f = await fixture({ provider: true, statusAvailable, dependencies: true, askBeforeAttach: true }); f.start();
  await vi.waitFor(() => expect(f.text()).toContain('Model question must wait'));
  f.terminal.input('\x1b');
  await vi.waitFor(() => expect(f.fake.requests.some(request => request.op === 'interaction.answer')).toBe(true));
  expect(f.controller.sessionId).toBe('session');
  expect(f.text()).toContain('Try  explain how this project is built and tested');
  expect(f.text()).toContain('find and fix the failing test'); expect(f.text()).toContain('/help for commands');
  expect(f.text()).not.toContain('Add-ons');
  expect(f.fake.requests.some(request => request.op === 'host.status')).toBe(statusAvailable);
  expect(f.fake.requests.some(request => request.op.startsWith('host.setup.'))).toBe(false);
});

it.each([
  'Felan cannot read this daemon’s session data; update Felan to resume sharing',
  'Felan rejected the access token; run /remote login',
])('shows a remote setup warning without blocking local startup: %s', async remoteNeed => {
  const f = await fixture({ provider: true, remoteNeed }); f.start({ verbose: true });
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  expect(f.controller.notes).toContainEqual(expect.objectContaining({ level: 'warning', text: remoteNeed }));
  expect(f.text()).toContain('Warning:'); expect(f.text()).toContain('Felan');
  expect(f.fake.requests.filter(request => request.op === 'sessions.create')).toHaveLength(1);
});

it('keeps remote warnings alongside provider setup when startup is deferred', async () => {
  const f = await fixture({ remoteNeed: 'Felan rejected the access token; run /remote login' }); f.start();
  await vi.waitFor(() => expect(f.text()).toContain('Select authentication method:'));
  expect(f.controller.notes).toContainEqual(expect.objectContaining({ level: 'warning', text: 'Felan rejected the access token; run /remote login' }));
  expect(f.fake.requests.some(request => request.op === 'sessions.create')).toBe(false);
});

it('signs in and shares through one approval without retaining the machine credential in the client', async () => {
  const history = vi.spyOn(AgentRailEditor.prototype, 'addToHistory');
  const apiUrl = 'https://custom.felan.test';
  const f = await fixture({ provider: true, remote: true }); f.start();
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  f.terminal.input(`/remote login ${apiUrl}/`); f.terminal.input('\r');
  await vi.waitFor(() => expect(f.text()).toContain('Also share this machine'));
  f.terminal.input('\r');
  await vi.waitFor(() => expect(f.text()).toContain(userCode));
  expect(f.openBrowser).toHaveBeenCalledExactlyOnceWith(`${apiUrl}/connect?code=${userCode}`);
  f.approveSignIn();
  await vi.waitFor(() => expect(f.controller.notice).toContain('Signed in as fixture@example.com · this machine is paired'), { timeout: 5_000 });
  expect(f.fetcher).toHaveBeenCalledTimes(2);
  expect(f.fetcher).toHaveBeenNthCalledWith(1, `${apiUrl}${CLIENT_API_PATHS.signInStart}`, expect.objectContaining({ body: expect.any(String) }));
  expect(JSON.parse(String(f.fetcher!.mock.calls[0]?.[1]?.body))).toMatchObject({ machine: remoteRegistration });
  expect(f.fetcher).toHaveBeenNthCalledWith(2, `${apiUrl}${CLIENT_API_PATHS.signInPoll}`, expect.objectContaining({ body: JSON.stringify({ deviceCode }) }));
  expect(f.fake.requests.filter(request => request.op === 'remote.configure')).toMatchObject([{ params: { action: 'login', apiUrl, credential } }]);
  const stored = await readFile(join(f.directory, 'sign-in.json'), 'utf8');
  expect(JSON.parse(stored).signIn).toMatchObject({ apiUrl, user });
  expect(history.mock.calls).toContainEqual(['/remote login']);
  const historyText = JSON.stringify(history.mock.calls);
  expect(historyText).not.toContain(apiUrl); expect(historyText).not.toContain(userCode);
  for (const text of [stored, historyText, JSON.stringify(f.controller.notes), f.text(),
    JSON.stringify([...(Reflect.get(f.client, 'records') as Map<string, unknown>).values()])]) {
    expect(text).not.toContain(credential); expect(text).not.toContain(deviceCode);
  }
  expect(f.text()).not.toContain(userCode);
});

it('does not retain a mistakenly pasted inline PAT in prompt history', async () => {
  const history = vi.spyOn(AgentRailEditor.prototype, 'addToHistory');
  const f = await fixture({ provider: true, remote: true }); f.start();
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  const token = 'fln_pat_synthetic_inline_secret'; f.terminal.input(`/remote login ${token}`); f.terminal.input('\r');
  await vi.waitFor(() => expect(f.controller.notice).toContain('Usage: /remote login'));
  expect(JSON.stringify(history.mock.calls)).not.toContain(token);
  expect(f.fake.requests.some(request => request.op === 'remote.configure')).toBe(false);
  expect(JSON.stringify(f.controller.notes)).not.toContain(token); expect(f.text()).not.toContain(token);
});

it('shows arriving model questions while remote sign-in waits for approval', async () => {
  const f = await fixture({ provider: true, remote: true }); f.start();
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  f.terminal.input('/remote login'); f.terminal.input('\r');
  await vi.waitFor(() => expect(f.text()).toContain('Also share this machine'));
  f.terminal.input('\r');
  await vi.waitFor(() => expect(f.text()).toContain(userCode));
  f.fake.frame({ v: 1, interaction: question });
  await vi.waitFor(() => expect(f.text()).toContain('Model question must wait'));
  expect(f.text()).toContain('Cancel sign-in');
  expect(f.fake.requests.some(request => request.op === 'remote.configure')).toBe(false);
});

class TestTerminal implements Terminal {
  columns = 110; rows = 30; kittyProtocolActive = false; active = false; titles: string[] = [];
  input: (data: string) => void = () => {};
  start(input: (data: string) => void): void { this.active = true; this.input = input; }
  stop(): void { this.active = false; }
  async drainInput(): Promise<void> {}
  write(_data: string): void {}
  moveBy(_lines: number): void {}
  hideCursor(): void {}
  showCursor(): void {}
  clearLine(): void {}
  clearFromCursor(): void {}
  clearScreen(): void {}
  setTitle(title: string): void { this.titles.push(title); }
  setProgress(_active: boolean): void {}
  setProgramStatus(_status: ProgramStatus): void {}
}

it.each(['version', 'composition'] as const)('warns about a busy daemon %s mismatch without asking for restart consent or blocking startup', async buildMismatch => {
  const f = await fixture({ provider: true, incompatibleWork: 1, buildMismatch }); const onDaemonAction = vi.fn(async () => true);
  f.start({ onDaemonAction, initialMessage: 'keep working' });
  await vi.waitFor(() => expect(f.fake.requests.some(request => request.op === 'prompt')).toBe(true));
  const warnings = f.controller.notes.filter(note => note.level === 'warning');
  expect(warnings).toHaveLength(1);
  expect(warnings[0]?.text).toContain(buildMismatch === 'version' ? 'this installation expects installed' : 'different package/provider build');
  expect(warnings[0]?.text).toContain('Run /restart');
  expect(f.text()).toContain('Warning:'); expect(f.text()).not.toContain('Restart it now?');
  expect(f.client.status).toBe('ready'); expect(onDaemonAction).not.toHaveBeenCalled(); expect(f.fake.controls).toEqual([]);
});

it('warns on reconnect to a new build once without bouncing the idle daemon or repeating on session events', async () => {
  const f = await fixture({ provider: true }); f.start();
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  expect(f.controller.notes.filter(note => note.level === 'warning')).toEqual([]);
  f.replaceDaemon('upgraded'); await f.controller.reconnect();
  await f.controller.reconnect();
  f.controller.setNotice('another event');
  expect(f.controller.notes.filter(note => note.level === 'warning')).toEqual([
    expect.objectContaining({ text: 'Daemon upgraded is running; this installation expects fixture. Run /restart to apply the new build.' }),
  ]);
  expect(f.client.status).toBe('ready'); expect(f.controller.sessionId).toBe('session'); expect(f.fake.controls).toEqual([]);
});

it('relaunches only this client after reconnecting to a daemon that runs the newly installed build', async () => {
  const f = await fixture({ provider: true }); const relaunch = vi.fn(); const stale = vi.fn(async () => true);
  const running = f.start({ clientRelaunch: { stale, relaunch } });
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  expect(stale).not.toHaveBeenCalled();
  f.replaceDaemon('upgraded'); void f.controller.reconnect().catch(() => {});
  await running;
  expect(relaunch).toHaveBeenCalledOnce(); expect(f.fake.controls).toEqual([]);
  expect(f.controller.notes.filter(note => note.level === 'warning')).toEqual([]);
});

it('waits for an empty editor before relaunching a stale client', async () => {
  const f = await fixture({ provider: true }); const relaunch = vi.fn();
  let finished = false; const running = f.start({ clientRelaunch: { stale: async () => true, relaunch } }).finally(() => { finished = true; });
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  f.terminal.input('unsent draft');
  f.replaceDaemon('upgraded'); await f.controller.reconnect();
  await vi.waitFor(() => expect(f.controller.notes.map(note => note.text)).toContainEqual(expect.stringContaining('once the editor is empty')));
  await new Promise(resolve => setTimeout(resolve, 1100));
  expect(relaunch).not.toHaveBeenCalled(); expect(finished).toBe(false);
  for (let index = 0; index < 'unsent draft'.length; index++) f.terminal.input('\x7f');
  await running; expect(relaunch).toHaveBeenCalledOnce();
});

it('keeps the daemon restart hint when the installed build does not match the new daemon', async () => {
  const f = await fixture({ provider: true }); const relaunch = vi.fn();
  f.start({ clientRelaunch: { stale: async () => false, relaunch } });
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  f.replaceDaemon('upgraded'); await f.controller.reconnect();
  await vi.waitFor(() => expect(f.controller.notes.filter(note => note.level === 'warning')).toEqual([
    expect.objectContaining({ text: expect.stringContaining('Run /restart to apply the new build.') })]));
  expect(relaunch).not.toHaveBeenCalled();
});

it('attaches across provider configuration differences without asking to restart active work', async () => {
  const f = await fixture({ provider: true, incompatibleWork: 1, compositionMismatch: true }); const onDaemonAction = vi.fn(async () => true);
  f.start({ onDaemonAction });
  await vi.waitFor(() => expect(f.controller.sessionId).toBe('session'));
  expect(onDaemonAction).not.toHaveBeenCalled();
  expect(f.fake.controls).toEqual([]);
});

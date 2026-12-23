import { beforeEach, expect, it, vi } from 'vitest';
import { setKeybindings, stripTerminalSequences, visibleWidth } from '@earendil-works/pi-tui';
import type { ClientSessionSummary, Operation, OperationResult, RemoteStatus } from '@felan-ai/session-protocol';
import { FelanAccountError, type FelanAccountErrorKind } from '../src/client/account/error.js';
import { TuiSessionController } from '../src/tui/controller.js';
import { createClientKeybindings } from '../src/tui/keybindings.js';
import { SessionNavigator, type SessionListing } from '../src/tui/session-navigator.js';
import { remoteRegistration } from './client-fixtures.js';

beforeEach(() => setKeybindings(createClientKeybindings()));

const cwd = '/fixture';
const localHost = 'abc00000-0000-4000-8000-000000000001';
const otherHost = 'abc00000-0000-4000-8000-000000000002';
const now = Date.now();
const local = (id: number, title: string, directory = cwd): OperationResult<'sessions.list'>['entries'][number] => {
  const session = `abc00000-0000-4000-8000-${String(id).padStart(12, '0')}`;
  return { session, root: session, cwd: directory, title, revision: 1, state: 'open', residency: 'warm',
    lastActivity: now - 60 * 60_000, run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 } };
};
const first = local(3, 'Local task');
const later = local(4, 'Other folder', '/elsewhere');
const remote = (overrides: Partial<ClientSessionSummary> = {}): ClientSessionSummary => ({
  session: 'abc00000-0000-4000-8000-000000000005', host: { id: otherHost, name: 'Build desk', kind: 'workstation', teamId: otherHost },
  title: 'Build kernel', directory: cwd, state: 'open', runState: 'running', updatedAt: now, ...overrides,
});

function fixture(options: { signedIn?: boolean; hostLookup?: 'unsupported' | 'offline' } = {}) {
  const status: RemoteStatus = { configured: true, share: 'all', state: 'connected', host: { id: localHost },
    registration: remoteRegistration, apiUrl: 'https://app.felan.ai', projects: [], pending: 0, sessions: 0 };
  const request = vi.fn(async (op: Operation, params: { cwd?: string; cursor?: string }) => {
    if (op === 'remote.status') {
      if (options.hostLookup === 'offline') throw new Error('Daemon disconnected.');
      return { outcome: 'accepted', result: status };
    }
    if (op !== 'sessions.list') throw new Error(`Unexpected operation: ${op}`);
    return { outcome: 'accepted', result: params.cwd ? { entries: [first] }
      : params.cursor ? { entries: [later] } : { entries: [first], cursor: 'next' } };
  });
  const operations = options.hostLookup === 'unsupported' ? ['sessions.list'] : ['sessions.list', 'remote.status'];
  const client = { status: 'ready', capabilities: { operations }, subscribe: () => () => {}, request };
  const controller = new TuiSessionController(client as unknown as ConstructorParameters<typeof TuiSessionController>[0]);
  const account = {
    current: vi.fn(async () => options.signedIn === false ? undefined : { apiUrl: status.apiUrl, user: { id: otherHost } }),
    sessionPages: vi.fn(async function* () { yield [remote()]; }),
  };
  controller.setSessionAccount(account);
  return { controller, account, request };
}

async function pages(listing: SessionListing) {
  const loaded = [];
  for await (const page of listing.more) loaded.push(page);
  return loaded;
}

const text = (picker: SessionNavigator, width = 100) => picker.render(width).map(stripTerminalSequences).join('\n');

it('keeps the original local pages and makes no remote request without a sign-in', async () => {
  const { controller, account, request } = fixture({ signedIn: false });
  const listing = await controller.sessionListing(cwd);
  expect(listing.first).toEqual([first]);
  expect(await pages(listing)).toEqual([[first], [later]]);
  expect(account.current).toHaveBeenCalledOnce();
  expect(account.sessionPages).not.toHaveBeenCalled();
  expect(request.mock.calls.map(([op]) => op)).toEqual(['sessions.list', 'sessions.list', 'sessions.list']);
});

it('appends remote pages after local pages and skips the local host and case-insensitive duplicates', async () => {
  const { controller, account, request } = fixture();
  account.sessionPages.mockImplementation(async function* () {
    yield [remote({ session: first.session.toUpperCase() }), remote({ session: later.session.toUpperCase() }),
      remote({ session: localHost, host: { ...remote().host, id: localHost.toUpperCase() } }), remote()];
    yield [remote({ session: remote().session.toUpperCase() }), remote({ session: otherHost, title: 'Next remote page' })];
  });
  const listing = await controller.sessionListing(cwd);
  expect(listing.first).toEqual([first]);
  expect(account.current).not.toHaveBeenCalled();
  expect(await pages(listing)).toEqual([[first], [later], [remote()], [remote({ session: otherHost, title: 'Next remote page' })]]);
  expect(request.mock.calls.map(([op]) => op)).toEqual(['sessions.list', 'sessions.list', 'sessions.list', 'remote.status']);
  expect(account.sessionPages.mock.invocationCallOrder[0]).toBeGreaterThan(request.mock.invocationCallOrder.at(-1)!);
});

it.each(['unsupported', 'offline'] as const)('uses session IDs when the local host lookup is %s', async hostLookup => {
  const { controller, account, request } = fixture({ hostLookup });
  account.sessionPages.mockImplementation(async function* () { yield [remote({ session: later.session.toUpperCase() }), remote()]; });
  expect(await pages(await controller.sessionListing(cwd))).toEqual([[first], [later], [remote()]]);
  expect(request.mock.calls.some(([op]) => op === 'remote.status')).toBe(hostLookup === 'offline');
  expect(controller.notice).toBe('');
});

it('shows the host only for remote rows in All and sorts and searches both kinds of rows', () => {
  const picker = new SessionNavigator([first, later, remote({ title: 'Review kernel' })], cwd, undefined, vi.fn());
  expect(text(picker)).toContain('Local task');
  expect(text(picker)).not.toMatch(/Review kernel|Build desk|Other folder/u);
  picker.handleInput('\t');
  const all = text(picker);
  expect(all).toMatch(/Review kernel +running Build desk now/u);
  expect(all).toMatch(/Local task +\/fixture /u);
  expect(all).toMatch(/Other folder +\/elsewhere /u);
  expect(all.indexOf('Review kernel')).toBeLessThan(all.indexOf('Local task'));
  picker.handleInput('\x13');
  const byName = text(picker);
  expect(byName.indexOf('Local task')).toBeLessThan(byName.indexOf('Review kernel'));
  picker.handleInput('"build desk"');
  expect(text(picker)).toContain('Review kernel');
  expect(text(picker)).not.toMatch(/Local task|Other folder/u);
  picker.handleInput('\t');
  expect(text(picker)).not.toContain('Review kernel');
});

it.each([true, false])('opens a remote row with its host label, with manage %s', manage => {
  const done = vi.fn();
  const picker = new SessionNavigator([remote()], cwd, undefined, done, undefined, manage);
  picker.handleInput('\t');
  picker.handleInput('\r');
  expect(done).toHaveBeenCalledExactlyOnceWith({ session: remote().session, action: 'resume', hostLabel: 'Build desk' });
});

it.each([true, false])('refuses remote rename and delete without closing the picker, with manage %s', manage => {
  const done = vi.fn();
  const picker = new SessionNavigator([remote()], cwd, undefined, done, undefined, manage);
  picker.handleInput('\t');
  for (const key of ['\x12', '\x04']) {
    picker.handleInput(key);
    expect(text(picker)).toContain("This works only on the session's own device.");
    expect(text(picker)).not.toContain('Delete session?');
  }
  expect(done).not.toHaveBeenCalled();
  picker.handleInput('\x1b');
  expect(done).toHaveBeenCalledExactlyOnceWith(undefined);
});

it('fits and sanitizes long remote host names in rows and selections', () => {
  const done = vi.fn();
  const picker = new SessionNavigator([remote({ host: { ...remote().host, name: `\x1b[31mBuild\ndesk ${'x'.repeat(100)}` } })], cwd, undefined, done);
  picker.handleInput('\t');
  expect(text(picker, 40)).toMatch(/Build kern… +running Build desk.+… now/u);
  picker.handleInput('\r');
  expect(done).toHaveBeenCalledExactlyOnceWith({ session: remote().session, action: 'resume', hostLabel: `Build desk ${'x'.repeat(100)}` });
  expect(picker.render(40).every(line => visibleWidth(line) <= 40)).toBe(true);
});

it.each(['signed_out', 'unsupported', 'unavailable'] satisfies FelanAccountErrorKind[])('keeps local rows usable when remote loading fails with %s', async kind => {
  const { controller, account } = fixture();
  account.sessionPages.mockImplementation(async function* () { throw new FelanAccountError(kind); });
  const listing = await controller.sessionListing(cwd);
  const done = vi.fn();
  const picker = new SessionNavigator(listing.first, cwd, undefined, done);
  picker.follow(listing.more, () => {});
  expect(text(picker)).toContain('Local task');
  const failure = 'Sessions from other devices could not be loaded.';
  await vi.waitFor(() => expect(text(picker)).toContain(failure), { timeout: 5000 });
  expect(text(picker)).not.toContain('loading');
  picker.handleInput('\t');
  expect(text(picker)).toContain(failure);
  expect(text(picker)).toContain('Other folder');
  picker.handleInput('\r');
  expect(done).toHaveBeenCalledExactlyOnceWith({ action: 'resume', session: first.session });
});

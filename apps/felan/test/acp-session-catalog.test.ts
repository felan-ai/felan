import type { SetupStatus } from '@felan-ai/session-protocol';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createRegistrySessionsService } from '../../daemon/src/daemon/session-services.js';
import { assistant } from '../../daemon/test/fixtures/registry.js';
import { accepted, createDaemonClient } from '../src/acp/daemon-session.js';
import { cloneAcpSession, deleteAcpSession, listAcpSessions, readAcpAuthStatus, setAcpSessionTitle } from '../src/acp/session-catalog.js';
import { acpDaemonFixture } from './acp-daemon-fixture.js';

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

async function fixture(options: Parameters<typeof acpDaemonFixture>[0] = {}) {
  const f = await acpDaemonFixture(options);
  cleanups.push(() => f.dispose());
  const client = await createDaemonClient({ createClient: f.createClient }, 'acp');
  await client.connect();
  return { ...f, client };
}

type Fixture = Awaited<ReturnType<typeof fixture>>;

function addRow(f: Fixture, id: string, cwd: string, parent?: string) {
  f.store.createSession({ id, root: parent ?? id, ...(parent === undefined ? {} : { parent }), cwd,
    piPath: join(f.directory, `${id}.jsonl`), state: 'open', residency: 'evicted', title: '',
    run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 } });
}

function addExchange(f: Fixture, text: string) {
  const manager = f.root.runtime.session.sessionManager;
  manager.appendMessage({ role: 'user', content: [{ type: 'text', text }], timestamp: Date.now() });
  manager.appendMessage(assistant());
  f.registry.projection(f.root.sessionId).refresh();
}

describe('ACP session catalog', () => {
  it('fills pages past subagent rows without skipping or repeating root sessions', async () => {
    let now = Date.now();
    const f = await fixture({ now: () => now });
    const roots = Array.from({ length: 90 }, (_, index) => `root-${index}`);
    const parent = f.root.sessionId;
    f.store.updateSession(parent, { draft: false });
    for (const id of roots) { now += 1; addRow(f, id, f.cwd); }
    for (let index = 0; index < 64; index++) { now += 1; addRow(f, `child-${index}`, f.cwd, parent); }

    const first = await listAcpSessions(f.client, {});
    expect(first.sessions.length).toBeGreaterThanOrEqual(50);
    expect(first.nextCursor).toEqual(expect.any(String));
    await expect(listAcpSessions(f.client, { cursor: first.nextCursor!, cwd: f.cwd })).rejects.toMatchObject({ code: -32602 });
    const second = await listAcpSessions(f.client, { cursor: first.nextCursor! });
    expect(second.nextCursor).toBeUndefined();
    expect([...first.sessions, ...second.sessions].map(session => session.sessionId)).toEqual([parent, ...roots.reverse()]);
  });

  it('filters by absolute cwd and reports a short single-line preview, null title and last activity', async () => {
    const f = await fixture();
    const id = f.root.sessionId;
    addExchange(f, `\n  My\tfirst\nmessage ${'x'.repeat(160)}`);
    addRow(f, 'other-cwd', f.directory);
    const session = f.store.session(id);
    expect(await listAcpSessions(f.client, { cwd: f.cwd })).toEqual({ sessions: [{ sessionId: id, cwd: f.cwd,
      title: `My first message ${'x'.repeat(102)}…`, updatedAt: new Date(session.activityAt ?? session.updatedAt).toISOString() }] });
    expect(await listAcpSessions(f.client, { cwd: f.directory })).toEqual({ sessions: [{ sessionId: 'other-cwd', cwd: f.directory,
      title: null, updatedAt: expect.any(String) }] });
    await expect(listAcpSessions(f.client, { cwd: 'relative' })).rejects.toMatchObject({ code: -32602 });
  });

  it('maps malformed daemon cursors and empty cursors to invalid params', async () => {
    const f = await fixture();
    expect(await f.client.request('sessions.list', { cursor: 'not-a-cursor' })).toMatchObject({ outcome: 'rejected', error: { code: 'resync_required' } });
    await expect(listAcpSessions(f.client, { cursor: 'not-a-cursor' })).rejects.toMatchObject({ code: -32602 });
    await expect(listAcpSessions(f.client, { cursor: '' })).rejects.toMatchObject({ code: -32602 });
  });

  it('normalizes and stores the title on a temporary attachment without changing policy', async () => {
    const f = await fixture();
    const sessionId = f.root.sessionId;
    addExchange(f, 'Preview');
    expect(await setAcpSessionTitle(f.client, { sessionId, title: '  My\r\n new\t title  ' })).toEqual({ title: 'My new title' });
    expect(f.client.readAttachment(sessionId)).toBeUndefined();
    expect(f.store.session(sessionId)).toMatchObject({ title: 'My new title', policy: { effective: 'host-default' } });
    const service = createRegistrySessionsService(f.registry, { id: sessionId, root: sessionId }, f.cwd);
    expect(await service.setTitleIfMissing('Generated title', 'test-title')).toBe(false);
    expect((await listAcpSessions(f.client, {})).sessions[0]?.title).toBe('My new title');
  });

  it('leaves an existing attachment in place and rejects empty and missing-session renames', async () => {
    const f = await fixture();
    const sessionId = f.root.sessionId;
    accepted(await f.client.attach(sessionId));
    const attachment = f.client.readAttachment(sessionId)!;
    expect(await setAcpSessionTitle(f.client, { sessionId, title: '  Attached  title ' })).toEqual({ title: 'Attached title' });
    await expect(setAcpSessionTitle(f.client, { sessionId, title: '\t\n  ' })).rejects.toMatchObject({ code: -32602 });
    expect(f.client.readAttachment(sessionId)).toMatchObject({ id: attachment.id, binding: attachment.binding, state: { status: 'live' } });
    expect(f.store.session(sessionId).title).toBe('Attached title');
    const missing = randomUUID();
    await expect(setAcpSessionTitle(f.client, { sessionId: missing, title: 'Missing' })).rejects.toMatchObject({ code: -32002 });
    expect(f.client.readAttachment(missing)).toBeUndefined();
  });

  it('serializes overlapping catalog writes that need the same temporary attachment', async () => {
    const f = await fixture();
    const sessionId = f.root.sessionId;
    expect(await Promise.all(['One', 'Two'].map(title => setAcpSessionTitle(f.client, { sessionId, title })))).toEqual([{ title: 'One' }, { title: 'Two' }]);
    expect(f.store.session(sessionId).title).toBe('Two');
    expect(f.client.readAttachment(sessionId)).toBeUndefined();
  });

  it('deletes an unattached session and accepts repeated and never-existing deletes', async () => {
    const f = await fixture();
    const { sessionId } = f.root;
    addExchange(f, 'Delete this');
    expect((await listAcpSessions(f.client, {})).sessions).toHaveLength(1);
    await deleteAcpSession(f.client, sessionId);
    await deleteAcpSession(f.client, sessionId);
    await deleteAcpSession(f.client, randomUUID());
    expect(f.client.readAttachment(sessionId)).toBeUndefined();
    expect(await listAcpSessions(f.client, {})).toEqual({ sessions: [] });
  });

  it('clones the whole session in the same cwd and detaches the temporary source on success and failure', async () => {
    const f = await fixture();
    const { sessionId } = f.root;
    addExchange(f, 'First');
    addExchange(f, 'Last');
    await expect(cloneAcpSession(f.client, { sessionId, cwd: 'relative' })).rejects.toMatchObject({ code: -32602 });
    await expect(cloneAcpSession(f.client, { sessionId, cwd: f.directory })).rejects.toMatchObject({ code: -32602 });
    expect(f.client.readAttachment(sessionId)).toBeUndefined();
    expect((await listAcpSessions(f.client, {})).sessions).toHaveLength(1);
    const clone = await cloneAcpSession(f.client, { sessionId, cwd: f.cwd });
    expect(clone).not.toBe(sessionId);
    expect(f.store.session(clone)).toMatchObject({ cwd: f.cwd, root: clone });
    expect(f.client.readAttachment(sessionId)).toBeUndefined();
    expect(f.client.readAttachment(clone)).toBeUndefined();
    const { snapshot } = accepted(await f.client.attach(clone));
    expect(snapshot.history.entries.map(item => item.role)).toEqual(['user', 'assistant', 'user', 'assistant']);
  });

  it('reports unknown auth when the setup host is unavailable', async () => {
    const f = await fixture();
    expect(await readAcpAuthStatus(f.client)).toEqual({ state: 'unknown' });
  });

  it('reports only configured accounts and credential labels and ignores CLI availability', async () => {
    const f = await fixture();
    const empty: SetupStatus = { providers: [], credentials: [], dependencies: [{ id: 'claude-code', label: 'Claude Code', description: 'Local CLI',
      enabled: true, available: true, installable: false, needsSetup: false, source: 'path' }] };
    const request = vi.spyOn(f.client, 'request').mockResolvedValue({ v: 1, re: 'status', outcome: 'accepted', result: empty });
    expect(await readAcpAuthStatus(f.client)).toEqual({ state: 'unauthenticated', accounts: [] });
    const credential = { id: 'stored', label: 'Stored API provider', type: 'api_key' as const, subscription: false };
    request.mockResolvedValue({ v: 1, re: 'status', outcome: 'accepted', result: { ...empty, credentials: [credential] } });
    expect(await readAcpAuthStatus(f.client)).toEqual({ state: 'authenticated', accounts: [{ label: 'Stored API provider', description: 'API key' }] });
    const configured: SetupStatus = { ...empty, providers: [
      { id: 'subscription', label: 'Subscription provider', configured: true, subscription: true, methods: ['oauth'], apiKeyLogin: false,
        status: { type: 'oauth', source: 'unused-private-source' } },
      { id: 'configured', label: 'Configured API provider', configured: true, subscription: false, methods: ['api_key'], apiKeyLogin: false,
        status: { type: 'api_key' } },
      { id: 'unconfigured', label: 'Unconfigured provider', configured: false, subscription: false, methods: ['api_key'], apiKeyLogin: false },
    ], credentials: [{ id: 'subscription', label: 'Subscription provider', type: 'oauth', subscription: true }, credential] };
    request.mockResolvedValue({ v: 1, re: 'status', outcome: 'accepted', result: configured });
    expect(await readAcpAuthStatus(f.client)).toEqual({ state: 'authenticated', accounts: [
      { label: 'Subscription provider', description: 'Subscription' }, { label: 'Configured API provider', description: 'API key' },
      { label: 'Stored API provider', description: 'API key' },
    ] });
    expect(request).toHaveBeenLastCalledWith('host.setup.status', {});
  });
});

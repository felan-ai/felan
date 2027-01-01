import { execFile } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import type { AgentSession } from '@felan-ai/agent-core';
import { mkdir, stat, symlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { afterEach, expect, it, vi } from 'vitest';
import { REMOTE_WORKSPACE_OPERATIONS, parseClientEnvelope, parseOperationResult, parseRemoteCommandOutcome, requestTimestamp, type ClientEnvelope, type HostCapabilities, type RemoteCommand, type Response, type WorkspaceAccessSetting } from '@felan-ai/session-protocol';
import { RemoteCommandExecutor, remotePromptRequestId, type RemoteCommandDependencies, type RemoteHostIdentity } from '../src/remote/commands.js';
import { RemoteCommandJournal, type RemoteCommandJournalEntry } from '../src/remote/command-journal.js';
import { SessionServer, type SessionServerOptions } from '../src/daemon/server.js';
import { OrderedAdmission, deferredResponse } from '../src/daemon/admission.js';
import { HostLifecycle } from '../src/daemon/lifecycle.js';
import { TestHostConfiguration } from './fixtures/host-services.js';
import { gate, serverFixture } from './fixtures/server.js';
import { offlineModel } from './fixtures/registry.js';
import { closeRemoteDatabases, openRemoteDatabase } from './remote-database.js';
import { RemoteIntegrityError } from '../src/remote/state.js';
import { publishableChange, type PublishedChange } from '../src/remote/content.js';

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { vi.restoreAllMocks(); for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); await closeRemoteDatabases(); });
function id() {
  const time = Date.now().toString(16).padStart(12, '0');
  return `${time.slice(0, 8)}-${time.slice(8)}-7${randomUUID().slice(1, 4)}-8${randomUUID().slice(1, 4)}-${randomUUID().slice(-12)}`;
}
const requester = randomUUID(); const session = randomUUID();
const expiresAt = Number.MAX_SAFE_INTEGER;
const capabilities: HostCapabilities = { operations: ['sessions.create', 'prompt', 'steer', 'follow_up', 'cancel', 'interaction.answer', 'set_model', 'set_thinking', 'compact'], interactionKinds: ['confirm'] };
function accepted(request: ClientEnvelope): Response {
  return { v: 1, re: request.id, outcome: 'accepted', result: request.op === 'sessions.create' ? { sessionId: session }
    : request.op === 'prompt' ? { runId: 'run' } : request.op === 'steer' || request.op === 'follow_up' ? { itemId: 'item' } : {} };
}
async function fixture(fault?: Parameters<typeof openRemoteDatabase>[0]) {
  const { database, reopen } = await openRemoteDatabase(fault);
  const journal = new RemoteCommandJournal(database);
  const submit = vi.fn<RemoteCommandDependencies['submit']>(async request => accepted(request));
  const options: RemoteCommandDependencies = { submit, hostIdentity: () => ({ kind: 'personal', userId: requester }), lookup: vi.fn(() => true), projects: () => [{ id: 'open', name: 'Open project', path: '/opened' }],
    isShared: vi.fn(() => true), markWebCreated: vi.fn(), capabilities: structuredClone(capabilities), journal };
  return { database, reopen, journal, submit, options, executor: new RemoteCommandExecutor(options) };
}

it.each(['admissible', 'forbidden', 'expired', 'invalid'] as const)('rejects an unrecorded %s command when the journal is full without dispatching', async kind => {
  const f = await fixture(); const journal = new RemoteCommandJournal(f.database, 1);
  const executor = new RemoteCommandExecutor({ ...f.options, journal });
  const command = { op: 'cancel', session, params: {} } satisfies RemoteCommand;
  const recorded = { id: id(), requester, expiresAt, command };
  const accepted = await executor.execute(recorded); f.submit.mockClear();
  const row = kind === 'invalid' ? { id: id(), invalid: 'invalid' }
    : { id: id(), requester: kind === 'forbidden' ? randomUUID() : requester, expiresAt: kind === 'expired' ? 0 : expiresAt, command };
  const rejected = { v: 1, re: row.id, outcome: 'rejected', error: { code: 'request_capacity', message: 'Remote command was rejected.', retryable: false } };
  await expect(executor.execute(row)).resolves.toEqual(rejected);
  await expect(executor.execute(row)).resolves.toEqual(rejected);
  expect(journal.get(row.id)).toBeUndefined();
  expect(await executor.execute(recorded)).toEqual(accepted);
  expect(f.submit).not.toHaveBeenCalled();
});

it.each([
  { op: 'prompt', session, params: { text: 'Hello' } },
  { op: 'steer', session, params: { text: 'Correction' } },
  { op: 'follow_up', session, params: { text: 'Next' } },
  { op: 'cancel', session, params: { runId: 'run' } },
  { op: 'interaction.answer', session, params: { interactionId: 'question', answer: { kind: 'confirm', confirmed: true } } },
  { op: 'set_model', session, params: { provider: 'offline', id: 'fixture' } },
  { op: 'set_thinking', session, params: { thinking: 'off' } },
  { op: 'compact', session, params: {} },
  { op: 'compact', session, params: { method: 'summary', instructions: 'Keep the API decisions.' } },
] satisfies RemoteCommand[])('maps $op with the command identity and web requester', async command => {
  const f = await fixture(); const commandId = id();
  const outcome = await f.executor.execute({ id: commandId, requester, expiresAt, command });
  expect(f.submit).toHaveBeenCalledWith({ v: 1, id: commandId, ...command }, { user: requester, command: commandId, interactionKinds: ['confirm'] });
  expect(outcome).toEqual(accepted(parseClientEnvelope({ v: 1, id: commandId, ...command })));
  expect(parseRemoteCommandOutcome(outcome).outcome).toBe('accepted');
  expect(f.journal.get(commandId)).toMatchObject({ state: 'completed', outcome });
});

it.each([false, true])('creates in an opened project, preserving model/thinking and sharing before optional prompt: %s', async withPrompt => {
  const f = await fixture(); const commandId = id();
  f.submit.mockImplementation(async request => {
    expect(f.journal.get(commandId)).toMatchObject({ state: 'dispatching', request });
    if (request.op === 'prompt') expect(f.options.markWebCreated).toHaveBeenCalledWith(session);
    return accepted(request);
  });
  const outcome = await f.executor.execute({ id: commandId, requester, expiresAt, command: { op: 'sessions.create', params: {
    project: 'open', model: { provider: 'offline', id: 'fixture' }, thinking: 'high', ...(withPrompt ? { prompt: { text: 'Begin' } } : {}),
  } } });
  expect(f.submit.mock.calls[0]?.[0]).toEqual({ v: 1, id: commandId, op: 'sessions.create', params: {
    cwd: '/opened', model: { provider: 'offline', id: 'fixture' }, thinking: 'high',
  } });
  expect(outcome).toEqual({ v: 1, re: commandId, outcome: 'accepted', result: { sessionId: session } });
  expect(parseOperationResult('sessions.create', 'result' in outcome ? outcome.result : undefined)).toEqual({ sessionId: session });
  expect(f.submit).toHaveBeenCalledTimes(withPrompt ? 2 : 1);
  if (withPrompt) {
    const prompt = f.submit.mock.calls[1]![0];
    expect(prompt).toEqual({ v: 1, id: remotePromptRequestId(commandId), op: 'prompt', session, params: { text: 'Begin' } });
    expect(requestTimestamp(prompt.id)).toBe(requestTimestamp(commandId));
    expect(f.submit.mock.calls[1]![1].command).toBe(commandId);
  }
  expect(new RemoteCommandJournal(f.database).get(commandId)).toMatchObject({ state: 'completed', outcome });
});

it('rejects unknown projects, invalid rows and non-advertised operations without dispatch', async () => {
  const f = await fixture();
  expect(await f.executor.execute({ id: id(), requester, expiresAt, command: { op: 'sessions.create', params: { project: 'missing' } } }))
    .toMatchObject({ outcome: 'rejected', error: { code: 'not_found' } });
  const invalid = { id: id(), invalid: 'Do not echo sensitive row content' };
  const rejected = await f.executor.execute(invalid);
  expect(rejected).toMatchObject({ outcome: 'rejected', error: { code: 'invalid_request' } });
  expect(await f.executor.execute(invalid)).toEqual(rejected);
  expect(JSON.stringify(rejected)).not.toContain(invalid.invalid);
  f.options.capabilities.operations = ['sessions.create'];
  for (const command of [{ op: 'prompt', session, params: { text: 'No' } }, { op: 'sessions.create', params: { project: 'open', prompt: { text: 'No' } } }] satisfies RemoteCommand[]) {
    expect(await f.executor.execute({ id: id(), requester, expiresAt, command })).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  }
  expect(f.submit).not.toHaveBeenCalled();
});

it.each(['prompt', 'steer', 'cancel', 'interaction.answer'] as const)('refuses unshared %s including cancellation', async op => {
  const f = await fixture(); f.options.isShared = () => false;
  const command = { op, session, params: op === 'interaction.answer' ? { interactionId: 'i', answer: { kind: 'confirm', confirmed: true } } : op === 'cancel' ? {} : { text: 'No' } } as RemoteCommand;
  expect(await f.executor.execute({ id: id(), requester, expiresAt, command })).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  expect(f.submit).not.toHaveBeenCalled();
});

it.each([4_999, 5_000])('rejects an unjournaled claim expired beyond clock skew at %s without dispatch', async expiresAt => {
  const f = await fixture(); f.options.clock = { now: () => 10_000 };
  const row = { id: id(), requester, expiresAt, command: { op: 'cancel', session, params: {} } as RemoteCommand };
  const outcome = await f.executor.execute(row);
  expect(outcome).toMatchObject({ outcome: 'rejected', error: {
    code: 'expired', message: 'Remote command expired before admission.', retryable: false,
  } });
  expect(f.submit).not.toHaveBeenCalled();
  expect(f.journal.get(row.id)).toMatchObject({ state: 'completed', outcome });
});

it('dispatches a claim before expiry and replays its recorded outcome after expiry', async () => {
  const f = await fixture(); f.options.clock = { now: () => 1000 };
  const row = { id: id(), requester, expiresAt: 1001, command: { op: 'cancel', session, params: {} } as RemoteCommand };
  const outcome = await f.executor.execute(row);
  f.options.clock = { now: () => 2000 };
  expect(await new RemoteCommandExecutor(f.options).execute(row)).toEqual(outcome);
  expect(f.submit).toHaveBeenCalledOnce();
});

it.each(['019a0000-0000-7000-8000-000000000004'])('rejects a requester when the token owner is %s', async owner => {
  const f = await fixture(); f.options.hostIdentity = () => ({ kind: 'personal', userId: owner });
  const row = { id: id(), requester, expiresAt, command: { op: 'cancel', session, params: {} } as RemoteCommand };
  expect(await f.executor.execute(row)).toMatchObject({ outcome: 'rejected', error: {
    code: 'forbidden', message: 'Remote commands require the host owner.', retryable: false,
  } });
  expect(f.submit).not.toHaveBeenCalled();
});

it.each([undefined, '019a0000-0000-7000-8000-000000000001'])('accepts team-host commands with requester %s', async user => {
  const f = await fixture(); f.options.hostIdentity = () => ({ kind: 'team' });
  const row = { id: id(), ...(user ? { requester: user } : {}), expiresAt, automation: { source: 'nightly' },
    command: { op: 'cancel', session, params: {} } as RemoteCommand };
  expect(await f.executor.execute(row)).toMatchObject({ outcome: 'accepted' });
  expect(f.submit).toHaveBeenCalledWith(expect.anything(), expect.objectContaining({ automation: { source: 'nightly' } }));
  expect(await f.executor.execute({ ...row, automation: { source: 'changed' } })).toMatchObject({ error: { code: 'request_conflict' } });
});

it('rejects a missing requester for a personal host', async () => {
  const f = await fixture();
  expect(await f.executor.execute({ id: id(), expiresAt, command: { op: 'cancel', session, params: {} } }))
    .toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  expect(f.submit).not.toHaveBeenCalled();
});

it('leaves a command retryable without dispatch or journaling until the host identity is known', async () => {
  const f = await fixture(); f.options.hostIdentity = () => undefined;
  const row = { id: id(), requester, expiresAt, command: { op: 'cancel', session, params: {} } as RemoteCommand };
  await expect(f.executor.execute(row)).rejects.toMatchObject({ code: 'unavailable' });
  expect(f.submit).not.toHaveBeenCalled(); expect(f.journal.get(row.id)).toBeUndefined();
  f.options.hostIdentity = () => ({ kind: 'personal', userId: requester });
  expect(await f.executor.execute(row)).toMatchObject({ outcome: 'accepted' });
  expect(f.submit).toHaveBeenCalledOnce();
});

it('passes a requested session ID only to root creation, including after journal recovery', async () => {
  const f = await fixture(); const requestedId = randomUUID();
  const row = await interrupted(f, { op: 'sessions.create', params: { project: 'open', sessionId: requestedId, prompt: { text: 'Begin' } } });
  f.submit.mockImplementation(async request => accepted(request));
  expect(await f.executor.execute(row)).toMatchObject({ outcome: 'accepted' });
  expect(f.submit.mock.calls[0]![1]).toMatchObject({ sessionId: requestedId, requireRetained: true });
  expect(f.submit.mock.calls[1]![1]).not.toHaveProperty('sessionId');
});

async function interrupted(f: Awaited<ReturnType<typeof fixture>>, command: RemoteCommand) {
  const row = { id: id(), requester, expiresAt, command }; let entry: RemoteCommandJournalEntry | undefined;
  f.submit.mockImplementationOnce(async () => { entry = f.journal.get(row.id); throw new Error('Crash after dispatch'); });
  await f.executor.execute(row);
  f.journal.write(entry!); f.submit.mockClear();
  return row;
}

it.each([true, false])('recovers a dispatching journal only when admission still retains the request: %s', async retained => {
  const f = await fixture(); const row = await interrupted(f, { op: 'prompt', session, params: { text: 'Once' } });
  f.options.lookup = () => retained; f.submit.mockImplementation(async request => accepted(request));
  f.options.clock = { now: () => Number.MAX_SAFE_INTEGER };
  const outcome = await new RemoteCommandExecutor(f.options).execute(row);
  expect(outcome).toMatchObject({ outcome: retained ? 'accepted' : 'indeterminate' });
  expect(f.submit).toHaveBeenCalledTimes(retained ? 1 : 0);
  if (retained) expect(f.submit.mock.calls[0]![1]).toMatchObject({ requireRetained: true });
  expect(parseRemoteCommandOutcome(outcome).outcome).toBe(outcome.outcome);
});

it('returns a durable completed outcome, rejects changed identity, and never dispatches duplicates', async () => {
  const f = await fixture(); const row = { id: id(), requester, expiresAt, command: { op: 'prompt', session, params: { text: 'Once' } } as RemoteCommand };
  const [first, second] = await Promise.all([f.executor.execute(row), f.executor.execute(row)]);
  expect(second).toEqual(first);
  expect(await new RemoteCommandExecutor(f.options).execute(row)).toEqual(first);
  expect(await f.executor.execute({ ...row, requester: randomUUID() })).toMatchObject({ error: { code: 'request_conflict' } });
  expect(f.submit).toHaveBeenCalledOnce();
  f.executor.forget(row.id); expect(f.journal.get(row.id)).toBeUndefined();
});

it('passes channel provenance and create instructions to admission and binds the channel to command identity', async () => {
  const f = await fixture(); const channel = { provider: 'slack' };
  const row = { id: id(), requester, expiresAt, channel,
    command: { op: 'sessions.create', params: { project: 'open', prompt: { text: 'Begin' }, instructions: 'Write Markdown only.' } } as RemoteCommand };
  expect(await f.executor.execute(row)).toEqual({ v: 1, re: row.id, outcome: 'accepted', result: { sessionId: session } });
  expect(f.submit.mock.calls.map(([request, remote]) => [request.op, remote.channel])).toEqual([['sessions.create', channel], ['prompt', channel]]);
  expect(f.submit.mock.calls[0]![0]).toMatchObject({ op: 'sessions.create', params: { cwd: '/opened', instructions: 'Write Markdown only.' } });
  const { channel: _, ...web } = row;
  expect(await f.executor.execute(web)).toMatchObject({ error: { code: 'request_conflict' } });
  await f.executor.execute({ id: id(), requester, expiresAt, command: { op: 'cancel', session, params: {} } });
  expect(f.submit.mock.calls.at(-1)![1]).not.toHaveProperty('channel');
  expect(f.submit).toHaveBeenCalledTimes(3);
});

it('keeps the journal identity format of commands without a channel', async () => {
  const f = await fixture(); const row = { id: id(), requester, expiresAt, command: { op: 'cancel', session, params: {} } as RemoteCommand };
  await f.executor.execute(row);
  const canonical = `{"command":{"op":"cancel","params":{},"session":${JSON.stringify(session)}},"requester":${JSON.stringify(requester)}}`;
  expect(f.journal.get(row.id)?.identity).toBe(createHash('sha256').update(canonical).digest('hex'));
});

it('keeps request identity stable when JSON key order changes', async () => {
  const f = await fixture(); const row = { id: id(), requester, expiresAt, command: { op: 'prompt', session, params: { text: 'Once' } } as RemoteCommand };
  const first = await f.executor.execute(row);
  expect(await f.executor.execute({ ...row, command: { params: { text: 'Once' }, session, op: 'prompt' } })).toEqual(first);
  expect(f.submit).toHaveBeenCalledOnce();
});

it('recovers the initial-prompt stage without creating a second session or prompt', async () => {
  const f = await fixture(); let interrupted: RemoteCommandJournalEntry | undefined;
  const row = { id: id(), requester, expiresAt, command: { op: 'sessions.create', params: { project: 'open', prompt: { text: 'Begin' } } } as RemoteCommand };
  f.submit.mockImplementation(async request => {
    if (request.op === 'prompt') { interrupted = f.journal.get(row.id); throw new Error('Interrupted prompt'); }
    return accepted(request);
  });
  await f.executor.execute(row); f.journal.write(interrupted!); f.submit.mockClear();
  f.submit.mockImplementation(async request => accepted(request));
  const outcome = await new RemoteCommandExecutor(f.options).execute(row);
  expect(outcome).toEqual({ v: 1, re: row.id, outcome: 'accepted', result: { sessionId: session } });
  expect(f.submit).toHaveBeenCalledOnce();
  expect(f.submit.mock.calls[0]![0]).toMatchObject({ op: 'prompt', id: remotePromptRequestId(row.id) });
  expect(f.submit.mock.calls[0]![1]).toMatchObject({ requireRetained: true });
});

it.each(['before_commit', 'after_commit'] as const)('does not submit when journaling fails at %s and recovers the committed state', async boundary => {
  const f = await fixture(at => { if (at === boundary) throw new Error('injected'); });
  const row = { id: id(), requester, expiresAt, command: { op: 'cancel', session, params: {} } as RemoteCommand };
  await expect(f.executor.execute(row)).rejects.toMatchObject({ code: 'storage_failure' });
  expect(f.submit).not.toHaveBeenCalled();
  const journal = new RemoteCommandJournal(f.reopen());
  expect(journal.get(row.id)).toEqual(boundary === 'before_commit' ? undefined : {
    id: row.id, identity: expect.stringMatching(/^[a-f0-9]{64}$/u), state: 'dispatching',
    request: { v: 1, id: row.id, ...row.command },
  });
  if (boundary === 'after_commit') {
    const executor = new RemoteCommandExecutor({ ...f.options, journal, lookup: () => false });
    expect(await executor.execute(row)).toMatchObject({ outcome: 'indeterminate' });
    expect(f.submit).not.toHaveBeenCalled();
  }
});

it('commits the dispatching journal before calling admission', async () => {
  const f = await fixture(); const row = { id: id(), requester, expiresAt, command: { op: 'cancel', session, params: {} } as RemoteCommand };
  f.submit.mockImplementation(async request => {
    expect(f.journal.get(row.id)).toMatchObject({ state: 'dispatching', request });
    expect(f.database.transaction(() => JSON.parse(f.database.record('command', row.id)!))).toMatchObject({ state: 'dispatching', request });
    return accepted(request);
  });
  expect(await f.executor.execute(row)).toMatchObject({ outcome: 'accepted' });
  expect(new RemoteCommandJournal(f.reopen()).get(row.id)).toMatchObject({ state: 'completed' });
});

it('bounds the private atomic journal and refuses corrupt recovery', async () => {
  const f = await fixture(); const row = { id: id(), requester, expiresAt, command: { op: 'cancel', session, params: {} } as RemoteCommand };
  const journal = new RemoteCommandJournal(f.database, 1);
  const executor = new RemoteCommandExecutor({ ...f.options, journal }); await executor.execute(row);
  expect(JSON.parse(f.database.record('command', row.id)!).state).toBe('completed');
  await expect(executor.execute({ ...row, id: id() })).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'request_capacity' } });
  expect(f.submit).toHaveBeenCalledOnce();
  f.database.transaction(() => f.database.putRecord('command', row.id, '{broken'));
  await expect(executor.execute(row)).rejects.toBeInstanceOf(RemoteIntegrityError);
  await expect(new RemoteCommandExecutor({ ...f.options, journal: new RemoteCommandJournal(f.database) }).execute(row)).rejects.toBeInstanceOf(RemoteIntegrityError);
  expect(f.database.record('command', row.id)).toBe('{broken');
  expect(f.submit).toHaveBeenCalledOnce();
});

async function realServer(options: Omit<Parameters<typeof serverFixture>[0], 'now' | 'onStream'> = {}) {
  const hold = gate(); const streamStarted = gate();
  const f = await serverFixture({ ...options, now: Date.now, onStream: () => { streamStarted.resolve(); return hold.promise; } });
  const prepareRoot = vi.fn<NonNullable<SessionServerOptions['prepareRoot']>>(async request => ({ cwd: request.cwd, extensionPaths: [] }));
  const server = new SessionServer({ registry: f.registry, configuration: new TestHostConfiguration({ definitions: [], assertCurrent: () => f.registry.assertAdmission() }),
    models: f.root.runtime.session.modelRuntime, version: 'test', prepareRoot });
  cleanups.push(async () => { hold.resolve(); server.close(); await f.dispose(); });
  return { ...f, server, hold, streamStarted, prepareRoot };
}

it('opens and replays the owner workspace command without admitting it as a session request', async () => {
  const command = { op: 'workspace.open', session, params: { access: 'view' } } as const;
  const f = await fixture();
  const open = vi.fn(async () => vi.fn());
  const options = { ...f.options, workspace: { access: () => 'control' as const, open } };
  const row = { id: id(), requester, expiresAt, command };
  const outcome = await new RemoteCommandExecutor(options).execute(row);
  expect(outcome).toEqual({ v: 1, re: row.id, outcome: 'accepted', result: { channel: row.id } });
  expect(await new RemoteCommandExecutor(options).execute(row)).toEqual(outcome);
  expect(open).toHaveBeenCalledExactlyOnceWith(row.id, session, requester, 'view');
  expect(f.submit).not.toHaveBeenCalled();

  const { server } = await realServer();
  const request = parseClientEnvelope({ v: 1, id: row.id, ...command });
  await expect(server.submitRemote(request, { command: row.id, user: requester })).resolves
    .toMatchObject({ outcome: 'rejected', error: { code: 'unsupported_operation' } });
  expect(server.hasRemoteRequest(row.id)).toBe(false);
});

it('passes the configured stream endpoint to the host without changing the outcome', async () => {
  const f = await fixture();
  const open = vi.fn<NonNullable<RemoteCommandDependencies['workspace']>['open']>(async () => vi.fn());
  const stream = { url: 'https://streams.example.test', key: 'stream-public' };
  const row = { id: id(), requester, expiresAt, command: { op: 'workspace.open', session, params: { access: 'view', stream } } } as const;
  const executor = new RemoteCommandExecutor({ ...f.options, workspace: { access: () => 'control', open } });
  expect(await executor.execute(row)).toEqual({ v: 1, re: row.id, outcome: 'accepted', result: { channel: row.id } });
  expect(open).toHaveBeenCalledExactlyOnceWith(row.id, session, requester, 'view', stream);
});

it.each([
  { owner: false, shared: true, access: 'control', requested: 'view', code: 'forbidden' },
  { owner: true, shared: false, access: 'control', requested: 'view', code: 'not_shared' },
  { owner: true, shared: true, access: 'off', requested: 'view', code: 'access_off' },
  { owner: true, shared: true, access: 'view', requested: 'control', code: 'forbidden' },
] as const)('rejects workspace.open with $code for owner=$owner, shared=$shared, $requested on $access', async input => {
  const f = await fixture();
  const open = vi.fn(async () => vi.fn());
  const executor = new RemoteCommandExecutor({ ...f.options, isShared: () => input.shared,
    workspace: { access: () => input.access, open } });
  await expect(executor.execute({ id: id(), requester: input.owner ? requester : randomUUID(), expiresAt,
    command: { op: 'workspace.open', session, params: { access: input.requested } } })).resolves
    .toMatchObject({ outcome: 'rejected', error: { code: input.code } });
  expect(open).not.toHaveBeenCalled();
  expect(f.submit).not.toHaveBeenCalled();
});

async function workspaceFolderFixture(kind: RemoteHostIdentity['kind'] = 'personal') {
  const f = await realServer(); const remote = await fixture();
  const project = { id: 'open', name: 'Trusted project', path: f.cwd };
  const settings = { access: 'control' as WorkspaceAccessSetting, shared: true, projects: [project] };
  const options: RemoteCommandDependencies = { ...remote.options,
    submit: (request, source) => f.server.submitRemote(request, source), lookup: request => f.server.hasRemoteRequest(request),
    hostIdentity: () => kind === 'personal' ? { kind, userId: requester } : { kind },
    capabilities: { ...capabilities, workspaceOperations: [...REMOTE_WORKSPACE_OPERATIONS] },
    projects: () => settings.projects, isShared: session => settings.shared && session === f.root.sessionId,
    workspace: { access: () => settings.access, open: () => { throw new Error('Unexpected workspace stream.'); } },
  };
  const executor = new RemoteCommandExecutor(options);
  return { ...f, settings, project, options, execute: (command: RemoteCommand, user = requester) => executor.execute({ id: id(), requester: user, expiresAt, command }) };
}

it.each(['personal', 'team'] as const)('moves a shared session inside a trusted project on a %s host', async kind => {
  const f = await workspaceFolderFixture(kind);
  const target = join(f.cwd, 'nested', 'target'); await mkdir(target, { recursive: true });
  await expect(f.execute({ op: 'session.move', session: f.root.sessionId, params: { project: f.project.id, path: 'nested/target' } }))
    .resolves.toMatchObject({ outcome: 'accepted', result: { state: 'moved' } });
  expect(f.store.sessionMetadata(f.root.sessionId).cwd).toBe(target);
  expect(f.prepareRoot).toHaveBeenCalledWith({ cwd: target }, { signal: expect.any(AbortSignal) });
});

it('refuses remote session moves outside the trusted project before preparing the target', async () => {
  const f = await workspaceFolderFixture();
  const outside = join(f.directory, 'outside'); await mkdir(outside);
  await symlink(outside, join(f.cwd, 'linked'), 'junction');
  const move = (path: string, project = f.project.id) => f.execute({ op: 'session.move', session: f.root.sessionId, params: { project, path } });
  await expect(move('linked')).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  await expect(move('../outside')).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'invalid_request' } });
  await expect(move('.', 'not-open')).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'not_found' } });
  expect(f.prepareRoot).not.toHaveBeenCalled();
  expect(f.store.sessionMetadata(f.root.sessionId).cwd).toBe(f.cwd);
});

it('cancels a queued remote move and drops a queued move if project trust is revoked before it runs', async () => {
  const f = await workspaceFolderFixture();
  const target = join(f.cwd, 'nested'); await mkdir(target);
  const run = await f.server.submitRemote({ v: 1, id: id(), op: 'prompt', session: f.root.sessionId, params: { text: 'Run' } }, { user: requester, command: id() });
  expect(run.outcome).toBe('accepted');
  await f.streamStarted.promise;
  const move = { op: 'session.move', session: f.root.sessionId, params: { project: f.project.id, path: 'nested' } } as const;
  const cancel = { op: 'session.move.cancel', session: f.root.sessionId, params: {} } as const;
  await expect(f.execute(move)).resolves.toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
  await expect(f.execute(cancel)).resolves.toMatchObject({ outcome: 'accepted' });
  expect(f.registry.projection(f.root.sessionId).snapshot()).not.toHaveProperty('pendingCwd');
  await expect(f.execute(move)).resolves.toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
  f.settings.projects = [];
  f.hold.resolve();
  await vi.waitFor(() => expect(f.registry.projection(f.root.sessionId).snapshot()).not.toHaveProperty('pendingCwd'));
  expect(f.store.sessionMetadata(f.root.sessionId).cwd).toBe(f.cwd);
});

it('requires a personal owner, a shared session and control for the new remote operations', async () => {
  const f = await workspaceFolderFixture();
  const move = { op: 'session.move', session: f.root.sessionId, params: { project: f.project.id, path: '.' } } as const;
  const list = { op: 'host.worktrees.list', params: { project: f.project.id, path: '.' } } as const;
  await expect(f.execute(move, randomUUID())).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  await expect(f.execute(list, randomUUID())).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  f.settings.shared = false;
  await expect(f.execute(move)).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  f.settings.shared = true;
  for (const access of ['view', 'off'] as const) {
    f.settings.access = access;
    await expect(f.execute(move)).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
    await expect(f.execute(list)).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  }
  expect(f.prepareRoot).not.toHaveBeenCalled();
});

it('keeps existing remote operations working on a host without workspace operation capabilities', async () => {
  const f = await fixture();
  await expect(f.executor.execute({ id: id(), requester, expiresAt,
    command: { op: 'host.worktrees.list', params: { project: 'open', path: '.' } } }))
    .resolves.toMatchObject({ outcome: 'rejected', error: { code: 'unsupported_operation' } });
  expect(f.submit).not.toHaveBeenCalled();
  await expect(f.executor.execute({ id: id(), requester, expiresAt, command: { op: 'cancel', session, params: {} } }))
    .resolves.toMatchObject({ outcome: 'accepted' });
  expect(f.submit).toHaveBeenCalledOnce();
});

it('creates, lists and removes remote worktrees without publishing paths outside the project', async () => {
  const f = await workspaceFolderFixture('team');
  const git = (...args: string[]) => promisify(execFile)('git', args, { cwd: f.cwd });
  await git('init', '-b', 'main');
  await git('-c', 'user.name=Test', '-c', 'user.email=test@example.test', 'commit', '--allow-empty', '-m', 'Initial commit');
  const outside = join(f.directory, 'other-checkout');
  await git('worktree', 'add', '-b', 'outside', '--', outside);
  await symlink(outside, join(f.cwd, 'outside-link'), 'junction');
  const params = { project: f.project.id, path: '.' };
  await expect(f.execute({ op: 'host.worktrees.list', params })).resolves.toMatchObject({ outcome: 'accepted',
    result: { root: '.', entries: [{ path: '.', main: true }] } });
  await expect(f.execute({ op: 'host.worktrees.remove', params: { ...params, worktree: 'outside-link', force: true } }))
    .resolves.toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  expect((await stat(outside)).isDirectory()).toBe(true);

  const branch = 'topic/test'; const path = '.git/felan-checkouts/topic-test';
  const create = { op: 'host.worktrees.create', params: { ...params, branch } } as const;
  const remove = { op: 'host.worktrees.remove', params: { ...params, worktree: path } } as const;
  await expect(f.execute(create)).resolves.toMatchObject({ outcome: 'accepted', result: { path, branch, created: true } });
  await expect(f.execute(create)).resolves.toMatchObject({ outcome: 'accepted', result: { path, branch, created: false } });
  expect((await git('status', '--porcelain', '--untracked-files=normal')).stdout.trim()).toMatch(/^\?\? outside-link\/?$/);
  await expect(f.execute({ op: 'host.worktrees.list', params })).resolves.toMatchObject({ outcome: 'accepted',
    result: { root: '.', entries: [{ path: '.', main: true }, { path, branch, main: false }] } });
  await writeFile(join(f.cwd, path, 'untracked.txt'), 'Keep unless forced');
  await expect(f.execute(remove)).resolves.toMatchObject({ outcome: 'accepted', result: { removed: false, dirty: true } });
  await expect(f.execute({ ...remove, params: { ...remove.params, force: true } })).resolves.toMatchObject({ outcome: 'accepted', result: { removed: true } });
  await expect(stat(join(f.cwd, path))).rejects.toMatchObject({ code: 'ENOENT' });
});

it('does not use a Git repository above the trusted project or a checkout directory redirected outside it', async () => {
  const f = await workspaceFolderFixture();
  const git = (...args: string[]) => promisify(execFile)('git', args, { cwd: f.directory });
  await git('init', '-b', 'main');
  await git('-c', 'user.name=Test', '-c', 'user.email=test@example.test', 'commit', '--allow-empty', '-m', 'Initial commit');
  const params = { project: f.project.id, path: '.' };
  await expect(f.execute({ op: 'host.worktrees.list', params })).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  await git('-C', f.cwd, 'init', '-b', 'main');
  await git('-C', f.cwd, '-c', 'user.name=Test', '-c', 'user.email=test@example.test', 'commit', '--allow-empty', '-m', 'Initial commit');
  const outside = join(f.directory, 'outside'); await mkdir(outside);
  await symlink(outside, join(f.cwd, '.git', 'felan-checkouts'), 'junction');
  await expect(f.execute({ op: 'host.worktrees.create', params: { ...params, branch: 'test' } }))
    .resolves.toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  await expect(stat(join(outside, 'test'))).rejects.toMatchObject({ code: 'ENOENT' });
});

it('uses shared admission without attachments and preserves web origin on runs and queued steering', async () => {
  const f = await realServer(); const command = id(); const origin = { kind: 'web', user: requester, command };
  const request = parseClientEnvelope({ v: 1, id: command, op: 'prompt', session: f.root.sessionId, params: { text: 'Run' } });
  const first = await f.server.submitRemote(request, { user: requester, command });
  expect(first.outcome).toBe('accepted');
  expect(f.store.session(f.root.sessionId).run.origin).toEqual(origin);
  expect(f.store.snapshot().requests.find(row => row.id === command)?.principal).toBe(`web:${requester}`);
  expect(await f.server.submitRemote(request, { user: requester, command })).toEqual(first);
  f.hold.resolve();
  await vi.waitFor(() => expect(f.store.session(f.root.sessionId).run.state).toBe('idle'));
  const steering = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: steering, op: 'steer', session: f.root.sessionId, params: { text: 'Steer' } }), { user: requester, command: steering })).toMatchObject({ outcome: 'accepted' });
  expect(f.registry.projection(f.root.sessionId).snapshot().queue[0]?.origin).toEqual({ ...origin, command: steering });
  expect(await f.server.submitRemote(request, { user: randomUUID(), command })).toMatchObject({ error: { code: 'request_conflict' } });
});

it('applies remote model and thinking changes only after admission and persists the model selection', async () => {
  const f = await realServer(); const session = f.root.sessionId;
  const before = f.root.runtime.session.sessionManager.getEntries();
  const rejectedId = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: rejectedId, op: 'set_model', session,
    params: { provider: 'missing', id: 'unknown' } }), { user: requester, command: rejectedId }))
    .toMatchObject({ outcome: 'rejected', error: { code: 'not_found' } });
  expect(f.root.runtime.session.sessionManager.getEntries()).toEqual(before);
  const checkAuth = vi.spyOn(f.root.runtime.session.modelRuntime, 'checkAuth').mockResolvedValue(false);
  const unavailableId = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: unavailableId, op: 'set_model', session,
    params: { provider: offlineModel.provider, id: offlineModel.id } }), { user: requester, command: unavailableId }))
    .toMatchObject({ outcome: 'rejected', error: { code: 'unavailable' } });
  expect(f.root.runtime.session.sessionManager.getEntries()).toEqual(before);
  checkAuth.mockRestore();

  const modelId = id();
  const publish = vi.spyOn(f.registry.projection(session), 'publish');
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: modelId, op: 'set_model', session,
    params: { provider: offlineModel.provider, id: offlineModel.id } }), { user: requester, command: modelId }))
    .toMatchObject({ outcome: 'accepted' });
  expect(f.root.runtime.session.sessionManager.getEntries().filter(entry => entry.type === 'model_change')).toHaveLength(before.filter(entry => entry.type === 'model_change').length + 1);
  expect(publish).toHaveBeenCalledWith({ type: 'model.updated', model: { provider: 'offline', id: 'fixture' }, thinking: 'off' });

  const thinkingId = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: thinkingId, op: 'set_thinking', session,
    params: { thinking: 'off' } }), { user: requester, command: thinkingId })).toMatchObject({ outcome: 'accepted' });
  expect(publish).toHaveBeenCalledWith({ type: 'model.updated', model: { provider: 'offline', id: 'fixture' }, thinking: 'off' });
});

async function compactingServer() {
  const entered = gate(); const release = gate();
  const f = await realServer({ compaction: { reserveTokens: 256, keepRecentTokens: 16 },
    extension: pi => pi.on('session_before_compact', async () => { entered.resolve(); await release.promise; }) });
  f.hold.resolve();
  for (const text of ['earlier context '.repeat(80), 'retained context '.repeat(80)]) {
    const command = id();
    expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'prompt', session: f.root.sessionId, params: { text } }),
      { user: requester, command })).toMatchObject({ outcome: 'accepted' });
    await vi.waitFor(() => expect(f.store.session(f.root.sessionId).run.state).toBe('idle'));
  }
  return { ...f, entered, release: release.resolve };
}
const compactions = (runtime: AgentSession) => runtime.sessionManager.getEntries().filter(entry => entry.type === 'compaction');
const userTexts = (runtime: AgentSession) => runtime.sessionManager.getEntries().flatMap(entry =>
  entry.type === 'message' && entry.message.role === 'user' ? [JSON.stringify(entry.message.content)] : []);

it('runs a remote compaction like local /compact and delivers remote input held during it afterwards', async () => {
  const f = await compactingServer(); const session = f.root.sessionId; const runtime = f.root.runtime.session;
  const compact = vi.spyOn(runtime, 'compact'); const command = id(); const instructions = 'Keep the API decisions.';
  const changes: unknown[] = []; cleanups.push(async () => unobserve());
  const unobserve = f.registry.observe(event => { if ('change' in event) changes.push(event.change); });
  const response = await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'compact', session,
    params: { method: 'summary', instructions } }), { user: requester, command });
  expect(response).toMatchObject({ outcome: 'accepted', result: { runId: expect.any(String) } });
  expect(f.store.session(session).run).toMatchObject({ state: 'running', origin: { kind: 'web', user: requester, command } });
  await f.entered.promise;
  const steering = id(); const following = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: steering, op: 'steer', session, params: { text: 'steer after compaction' } }),
    { user: requester, command: steering })).toMatchObject({ outcome: 'accepted', result: { itemId: expect.any(String) } });
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: following, op: 'follow_up', session, params: { text: 'follow up after compaction' } }),
    { user: requester, command: following })).toMatchObject({ outcome: 'accepted', result: { itemId: expect.any(String) } });
  expect(f.registry.projection(session).snapshot().queue).toMatchObject([{ kind: 'steer' }, { kind: 'follow_up' }]);
  expect(userTexts(runtime).some(text => text.includes('after compaction'))).toBe(false);
  f.release();
  await vi.waitFor(() => {
    expect(compactions(runtime)).toHaveLength(1);
    const texts = userTexts(runtime);
    expect(texts.findIndex(text => text.includes('steer after compaction'))).toBeGreaterThan(-1);
    expect(texts.findIndex(text => text.includes('follow up after compaction'))).toBeGreaterThan(texts.findIndex(text => text.includes('steer after compaction')));
    expect(f.store.session(session).run.state).toBe('idle');
    expect(f.registry.projection(session).snapshot().queue).toEqual([]);
  });
  expect(changes).toContainEqual(expect.objectContaining({ type: 'message.completed',
    message: expect.objectContaining({ role: 'system', entryId: compactions(runtime)[0]!.id }) }));
  expect(compact).toHaveBeenCalledExactlyOnceWith(instructions);
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'compact', session, params: { method: 'summary', instructions } }),
    { user: requester, command })).toEqual(response);
  expect(compact).toHaveBeenCalledOnce();
});

it.each(['active', 'starting'] as const)('rejects a remote compaction during a %s run as busy without changing the session', async state => {
  const f = await realServer(); const session = f.root.sessionId; const runtime = f.root.runtime.session;
  const acquired = gate(); const slot = gate();
  cleanups.push(async () => slot.resolve());
  if (state === 'starting') f.registry.options.acquireRun = async () => { acquired.resolve(); await slot.promise; return () => {}; };
  const prompt = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: prompt, op: 'prompt', session, params: { text: 'Run' } }),
    { user: requester, command: prompt })).toMatchObject({ outcome: 'accepted' });
  await (state === 'starting' ? acquired.promise : f.streamStarted.promise);
  if (state === 'starting') expect(f.registry.isRunPending(session)).toBe(true);
  const run = f.store.session(session).run; const entries = runtime.sessionManager.getEntries();
  const compact = vi.spyOn(runtime, 'compact'); const command = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'compact', session, params: {} }), { user: requester, command }))
    .toMatchObject({ outcome: 'rejected', error: { code: 'busy' } });
  expect(compact).not.toHaveBeenCalled();
  expect(f.store.session(session).run).toEqual(run);
  expect(runtime.sessionManager.getEntries()).toEqual(entries);
  slot.resolve(); f.hold.resolve();
  await vi.waitFor(() => expect(f.store.session(session).run.state).toBe('idle'));
  expect(compactions(runtime)).toEqual([]);
});

it('rejects a remote compaction of a session with nothing to summarize and explains why', async () => {
  const f = await realServer(); const session = f.root.sessionId; const runtime = f.root.runtime.session;
  f.hold.resolve();
  const prompt = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: prompt, op: 'prompt', session, params: { text: 'hi' } }),
    { user: requester, command: prompt })).toMatchObject({ outcome: 'accepted' });
  await vi.waitFor(() => expect(f.store.session(session).run.state).toBe('idle'));
  const run = f.store.session(session).run; const entries = runtime.sessionManager.getEntries();
  const compact = vi.spyOn(runtime, 'compact'); const command = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'compact', session, params: {} }), { user: requester, command }))
    .toMatchObject({ outcome: 'rejected', error: { code: 'unavailable',
      message: 'Nothing to compact yet. Compaction keeps the most recent 20,000 tokens of context, and this session has no older messages to summarize.' } });
  expect(compact).not.toHaveBeenCalled();
  expect(f.store.session(session).run).toEqual(run);
  expect(runtime.sessionManager.getEntries()).toEqual(entries);
});

it('restores an unloaded shared session before applying remote model selection', async () => {
  const f = await realServer(); const session = f.root.sessionId; await f.registry.evictIdle();
  expect(f.registry.binding(session)).toBeUndefined();
  const command = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'set_model', session,
    params: { provider: offlineModel.provider, id: offlineModel.id } }), { user: requester, command }))
    .toMatchObject({ outcome: 'accepted' });
  expect(f.registry.binding(session)?.runtime.session.sessionManager.getEntries().some(entry => entry.type === 'model_change')).toBe(true);
});

it('records a channel origin on runs and queued steering for channel-started commands', async () => {
  const f = await realServer(); const command = id(); const channel = { provider: 'slack' };
  const request = parseClientEnvelope({ v: 1, id: command, op: 'prompt', session: f.root.sessionId, params: { text: 'Run' } });
  expect(await f.server.submitRemote(request, { user: requester, command, channel })).toMatchObject({ outcome: 'accepted' });
  expect(f.store.session(f.root.sessionId).run.origin).toEqual({ kind: 'channel', provider: 'slack', user: requester, command });
  f.hold.resolve();
  await vi.waitFor(() => expect(f.store.session(f.root.sessionId).run.state).toBe('idle'));
  const steering = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: steering, op: 'steer', session: f.root.sessionId, params: { text: 'Steer' } }),
    { user: requester, command: steering, channel })).toMatchObject({ outcome: 'accepted' });
  expect(f.registry.projection(f.root.sessionId).snapshot().queue[0]?.origin).toEqual({ kind: 'channel', provider: 'slack', user: requester, command: steering });
  const malformed = id();
  expect(await f.server.submitRemote({ ...request, id: malformed } as ClientEnvelope, { user: requester, command: malformed, channel: { provider: '' } }))
    .toMatchObject({ outcome: 'rejected', error: { code: 'invalid_request' } });
});

it.each([
  { remote: { automation: { source: 'nightly' } }, origin: { kind: 'automation', source: 'nightly' } },
  { remote: { channel: { provider: 'slack' } }, origin: { kind: 'channel', provider: 'slack' } },
])('starts and queues remote follow-ups with $origin.kind provenance without a requester', async ({ remote, origin }) => {
  const f = await realServer(); const session = f.root.sessionId;
  const command = id();
  const started = await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'follow_up', session, params: { text: 'Start' } }), { command, ...remote });
  expect(started).toMatchObject({ outcome: 'accepted', result: { status: 'handled' } });
  expect(f.store.session(session).run).toMatchObject({ state: 'running', origin });
  if (origin.kind === 'channel') expect(f.store.session(session).run.origin).toMatchObject({ command });
  const queuedCommand = id();
  const queued = await f.server.submitRemote(parseClientEnvelope({ v: 1, id: queuedCommand, op: 'follow_up', session, params: { text: 'Next' } }), { command: queuedCommand, ...remote });
  expect(queued).toMatchObject({ outcome: 'accepted', result: { itemId: expect.any(String) } });
  expect(f.registry.projection(session).snapshot().queue[0]).toMatchObject({ kind: 'follow_up', origin });
  f.root.runtime.session.clearQueue();
  f.hold.resolve();
  await vi.waitFor(() => expect(f.store.session(session).run.state).toBe('idle'));
});

it.each([
  { initial: 'web', op: 'follow_up' },
  { initial: 'automation', op: 'follow_up' },
  { initial: 'web', op: 'steer' },
  { initial: 'automation', op: 'steer' },
] as const)('publishes a queued channel $op behind a $initial run as its own turn', async ({ initial, op }) => {
  const f = await realServer(); const session = f.root.sessionId;
  const changes: PublishedChange[] = [];
  f.registry.subscribe(session, event => {
    if (!('change' in event)) return;
    const change = publishableChange(event.change);
    if (change) changes.push(change);
  });
  const command = id(); const queuedCommand = id();
  const remote = initial === 'web' ? { user: requester } : { automation: { source: 'nightly' } };
  const initialOrigin = initial === 'web' ? { kind: 'web', user: requester, command } : { kind: 'automation', source: 'nightly' };
  const channelOrigin = { kind: 'channel', provider: 'slack', user: requester, command: queuedCommand };
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'prompt', session, params: { text: 'Start' } }),
    { command, ...remote })).toMatchObject({ outcome: 'accepted' });
  await f.streamStarted.promise;
  const runId = f.store.session(session).run.id;
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: queuedCommand, op, session, params: { text: 'Channel follow-up' } }),
    { command: queuedCommand, user: requester, channel: { provider: 'slack' } })).toMatchObject({ outcome: 'accepted', result: { itemId: expect.any(String) } });
  expect(f.registry.projection(session).snapshot().queue).toMatchObject([{ kind: op, origin: channelOrigin }]);
  f.hold.resolve();
  await vi.waitFor(() => expect(f.store.session(session).run.state).toBe('idle'));
  const messages = changes.filter(change => change.type === 'message.completed').map(change => change.message)
    .filter(message => message.role === 'user' || message.role === 'assistant');
  expect(messages.map(message => [message.role, message.origin])).toEqual([
    ['user', initialOrigin], ['assistant', initialOrigin], ['user', channelOrigin], ['assistant', channelOrigin],
  ]);
  const boundary = changes.findIndex(change => change.type === 'run.updated' && change.run.origin?.kind === 'channel');
  const before = changes.slice(0, boundary).filter(change => change.type === 'message.completed' && (change.message.role === 'user' || change.message.role === 'assistant'));
  const after = changes.slice(boundary + 1).filter(change => change.type === 'message.completed');
  expect(before).toHaveLength(2);
  expect(after).toHaveLength(2);
  const run = changes[boundary];
  expect(run).toMatchObject({ type: 'run.updated', run: { state: 'running', id: runId, turnId: expect.any(String), origin: channelOrigin } });
  if (run?.type !== 'run.updated') throw new Error('Missing queued turn boundary');
  expect(run.run.turnId).not.toBe(runId);
  expect(changes.filter(change => change.type === 'run.updated').at(-1))
    .toEqual({ type: 'run.updated', run: { ...run.run, state: 'idle' } });
  const snapshot = f.registry.projection(session).snapshot();
  expect(snapshot.queue).toEqual([]);
  expect(snapshot.run).toEqual({ ...run.run, state: 'idle' });
  expect(snapshot.history.entries.filter(message => message.role === 'user' || message.role === 'assistant').map(message => message.origin))
    .toEqual(messages.map(message => message.origin));
});

it('requires a requester for web origins, validates automation sources, and prefers automation over channel', async () => {
  const f = await realServer(); const session = f.root.sessionId;
  const request = () => parseClientEnvelope({ v: 1, id: id(), op: 'prompt', session, params: { text: 'Start' } });
  expect(await f.server.submitRemote(request(), { command: id() })).toMatchObject({ error: { code: 'invalid_request' } });
  expect(await f.server.submitRemote(request(), { command: id(), automation: { source: '' } })).toMatchObject({ error: { code: 'invalid_request' } });
  expect(await f.server.submitRemote(request(), { command: id(), automation: { source: 'nightly' }, channel: { provider: 'slack' } })).toMatchObject({ outcome: 'accepted' });
  expect(f.store.session(session).run.origin).toEqual({ kind: 'automation', source: 'nightly' });
});

it('creates the exact requested root session ID and refuses collisions or malformed IDs', async () => {
  const f = await realServer(); const sessionId = randomUUID(); const command = id();
  const request = parseClientEnvelope({ v: 1, id: command, op: 'sessions.create', params: { cwd: f.cwd } });
  const response = await f.server.submitRemote(request, { user: requester, command, sessionId });
  expect(response).toMatchObject({ outcome: 'accepted', result: { sessionId } });
  expect(f.store.session(sessionId)).toMatchObject({ id: sessionId, root: sessionId });
  expect(f.registry.binding(sessionId)?.runtime.session.sessionId).toBe(sessionId);
  expect(await f.server.submitRemote(request, { user: requester, command, sessionId })).toEqual(response);
  expect(await f.server.submitRemote({ ...request, id: id() }, { user: requester, command, sessionId })).toMatchObject({ error: { code: 'request_conflict' } });
  expect(await f.server.submitRemote({ ...request, id: id() }, { user: requester, command, sessionId: '../bad' })).toMatchObject({ error: { code: 'invalid_request' } });
});

it('appends remote create instructions to the root system prompt on every run path and keeps them after eviction', async () => {
  const f = await realServer(); f.hold.resolve(); const command = id();
  const instructions = 'Write Markdown only. Output <no_response/> when no reply is needed.';
  const response = await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'sessions.create', params: { cwd: f.cwd, instructions, model: { provider: offlineModel.provider, id: offlineModel.id } } }), { user: requester, command });
  if (response.outcome !== 'accepted') throw new Error('Create failed');
  const created = (response.result as { sessionId: string }).sessionId;
  expect(f.store.session(created).profile?.instructions).toBe(instructions);
  const first = f.registry.binding(created)!.runtime.session;
  expect(await sentSystemPrompt(first, () => first.prompt('hello'))).toContain(instructions);
  expect(first.systemPrompt).toContain(instructions);
  expect(await sentSystemPrompt(first, () => first.sendCustomMessage({ customType: 'completion', content: 'Execution completion: done', display: true }, { triggerTurn: true })))
    .toContain(instructions);
  expect(await f.registry.evictIdle()).toContain(created);
  const restored = (await f.registry.restore(created)).runtime.session;
  expect(restored).not.toBe(first);
  expect(await sentSystemPrompt(restored, () => restored.prompt('again'))).toContain(instructions);
  const root = f.root.runtime.session;
  expect(await sentSystemPrompt(root, () => root.prompt('unrelated'))).not.toContain(instructions);
});

async function sentSystemPrompt(session: AgentSession, run: () => Promise<unknown>): Promise<string> {
  const before = session.messages.length;
  await run();
  await vi.waitFor(() => expect(session.messages.slice(before).some(message => message.role === 'assistant')).toBe(true));
  await vi.waitFor(() => expect(session.isIdle).toBe(true));
  return session.agent.state.systemPrompt;
}

it('creates remotely with host paths and no prompt recipient, without preparing retained or replayed requests again', async () => {
  const f = await realServer(); const command = id();
  const path = join(f.cwd, 'host-extension.ts'); await writeFile(path, 'export default () => {};');
  f.prepareRoot.mockResolvedValue({ cwd: f.cwd, extensionPaths: [path] });
  const request = parseClientEnvelope({ v: 1, id: command, op: 'sessions.create', params: { cwd: f.cwd } });
  const response = await f.server.submitRemote(request, { user: requester, command });
  expect(response).toMatchObject({ outcome: 'accepted' }); if (response.outcome !== 'accepted') throw new Error('Create failed');
  expect(f.store.session((response.result as { sessionId: string }).sessionId).profile?.extensionPaths).toEqual([path]);
  expect(f.prepareRoot).toHaveBeenCalledExactlyOnceWith({ cwd: f.cwd }, { signal: expect.any(AbortSignal) });
  expect(await f.server.submitRemote(request, { user: requester, command })).toEqual(response);
  expect(await f.server.submitRemote(request, { user: requester, command, requireRetained: true })).toEqual(response);
  for (const extensions of [[], [path]]) {
    expect(await f.server.submitRemote({ ...request, id: id(), params: { ...request.params, extensions } } as ClientEnvelope, { user: requester, command })).toMatchObject({ error: { code: 'forbidden' } });
  }
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: id(), op: 'close', session: f.root.sessionId, params: {} }), { user: requester, command })).toMatchObject({ error: { code: 'forbidden' } });
  expect(await f.server.submitRemote({ ...request, id: id() }, { user: requester, command, requireRetained: true })).toMatchObject({ outcome: 'indeterminate' });
  f.server.sealCommands();
  expect(await f.server.submitRemote({ ...request, id: id() }, { user: requester, command })).toMatchObject({ error: { code: 'busy' } });
  expect(await f.server.submitRemote(request, { user: requester, command })).toMatchObject({ outcome: 'accepted' });
  expect(f.prepareRoot).toHaveBeenCalledOnce();
});

it('deduplicates concurrent remote preparation and rejects a prepared target mismatch', async () => {
  const f = await realServer(); const held = gate();
  f.prepareRoot.mockImplementationOnce(async request => { await held.promise; return { cwd: request.cwd, extensionPaths: [] }; });
  const command = id(); const request = parseClientEnvelope({ v: 1, id: command, op: 'sessions.create', params: { cwd: f.cwd } });
  const first = f.server.submitRemote(request, { user: requester, command });
  const second = f.server.submitRemote(request, { user: requester, command });
  expect(f.prepareRoot).toHaveBeenCalledOnce(); held.resolve();
  const response = await first; expect(response.outcome).toBe('accepted'); expect(await second).toEqual(response);
  f.prepareRoot.mockResolvedValueOnce({ cwd: f.directory, extensionPaths: [] });
  expect(await f.server.submitRemote({ ...request, id: id() }, { user: requester, command })).toMatchObject({ error: { code: 'target_mismatch' } });
});

it('restores unattached sessions and refuses new requests to deleted sessions', async () => {
  const f = await realServer(); const session = f.root.sessionId;
  await f.registry.evictIdle(); expect(f.registry.binding(session)).toBeUndefined();
  const restore = vi.spyOn(f.registry, 'restore'); const command = id();
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: command, op: 'steer', session, params: { text: 'Queued' } }), { user: requester, command })).toMatchObject({ outcome: 'accepted' });
  expect(restore).toHaveBeenCalledWith(session);
  f.registry.binding(session)!.runtime.session.clearQueue();
  const deletion = parseClientEnvelope({ v: 1, id: id(), op: 'session.delete', session, params: {} });
  expect(await new OrderedAdmission(f.store).submit(deletion, f.server.principal, admitted => ({ response: f.registry.deleteAdmitted(admitted.request.id, session).then(() => ({ v: 1, re: deletion.id, outcome: 'accepted', result: {} })) }))).toMatchObject({ outcome: 'accepted' });
  expect(await f.server.submitRemote(parseClientEnvelope({ v: 1, id: id(), op: 'prompt', session, params: { text: 'No' } }), { user: requester, command })).toMatchObject({ error: { code: 'not_found' } });
});

it.each([
  { claimedAt: 9_000, expiresAt: 9_500, batch: { startedAt: 10_000, receivedAt: 80_000 }, expected: 'accepted' },
  { claimedAt: 0, expiresAt: 6_000, batch: { startedAt: 10_000, receivedAt: 10_000 }, expected: 'accepted' },
  { claimedAt: 0, expiresAt: 5_000, batch: { startedAt: 10_000, receivedAt: 10_000 }, expected: 'rejected' },
])('uses server claim age and a fixed skew-adjusted batch time: $expected', async ({ claimedAt, expiresAt, batch, expected }) => {
  const f = await fixture(); f.options.clock = { now: () => 900_000 };
  const row = { id: id(), requester, claimedAt, expiresAt, command: { op: 'cancel', session, params: {} } as RemoteCommand };
  expect(await f.executor.execute(row, batch)).toMatchObject({ outcome: expected });
  expect(f.submit).toHaveBeenCalledTimes(expected === 'accepted' ? 1 : 0);
});

/** A real server whose lifecycle can hold admission, like the daemon service wires it. */
async function managedServer(holdTimeoutMs: number, prepareRoot?: SessionServerOptions['prepareRoot']) {
  const f = await serverFixture({ now: Date.now });
  let server!: SessionServer;
  const lifecycle = new HostLifecycle({ target: f.owner.target, identity: f.owner.identity, holdTimeoutMs,
    beginDrain: () => f.registry.beginDrain(), endDrain: () => f.registry.endDrain(), holdAdmission: () => f.registry.holdAdmission(),
    activity: () => server.activity(), settle: async () => {}, complete: async () => {} });
  server = new SessionServer({ registry: f.registry, configuration: new TestHostConfiguration({ definitions: [], assertCurrent: () => f.registry.assertAdmission() }),
    models: f.root.runtime.session.modelRuntime, version: 'test', management: { lifecycle, logs: () => ({ entries: [] }) }, ...(prepareRoot ? { prepareRoot } : {}) });
  cleanups.push(async () => { server.close(); await f.dispose(); });
  return { ...f, server, lifecycle };
}

it.each(['prompt', 'sessions.create'] as const)('defers a remote %s refused while a hold closes admission, and runs it once on the next claim', async op => {
  let beforeAdmission = async () => {};
  const f = await managedServer(200, async request => { await beforeAdmission(); return { cwd: request.cwd, extensionPaths: [] }; });
  const { database, reopen } = await openRemoteDatabase();
  const dependencies = (journal: RemoteCommandJournal): RemoteCommandDependencies => ({
    submit: (request, remote) => f.server.submitRemote(request, remote), lookup: request => f.server.hasRemoteRequest(request),
    hostIdentity: () => ({ kind: 'personal', userId: requester }),
    projects: () => [{ id: 'open', name: 'Open project', path: f.cwd }], isShared: () => true, markWebCreated: vi.fn(),
    capabilities: structuredClone(capabilities), journal });
  const submit = vi.spyOn(f.server, 'submitRemote');
  const commandId = id();
  const command: RemoteCommand = op === 'prompt' ? { op: 'prompt', session: f.root.sessionId, params: { text: 'Run once' } }
    : { op: 'sessions.create', params: { project: 'open' } };
  const row = { id: commandId, requester, expiresAt, command };
  // The hold lands after the server's first admission check and before the request is admitted.
  const restore = f.registry.restore.bind(f.registry);
  let holding: Promise<Response> | undefined;
  const hold = () => { holding ??= f.server.requestManagement({ v: 1, id: id(), op: 'host.restart', params: { expected: f.owner.identity, mode: 'hold' } }); return holding; };
  if (op === 'prompt') vi.spyOn(f.registry, 'restore').mockImplementationOnce(async session => { await hold(); return restore(session); });
  else beforeAdmission = async () => { beforeAdmission = async () => {}; await hold(); };
  const prompt = vi.spyOn(f.root.runtime.session, 'prompt');
  const created = f.store.snapshot().sessions.length;

  expect(await new RemoteCommandExecutor(dependencies(new RemoteCommandJournal(database))).execute(row)).toBeUndefined();
  expect(await holding).toMatchObject({ outcome: 'accepted', result: { held: { action: 'restart' } } });
  expect(f.store.request(commandId)).toBeUndefined();
  expect(new RemoteCommandJournal(database).get(commandId)).toMatchObject({ state: 'dispatching', deferred: true });
  expect(prompt).not.toHaveBeenCalled(); expect(f.store.snapshot().sessions).toHaveLength(created);

  // The hold expires without a stop; a new executor over the persisted journal stands in for the next daemon.
  await vi.waitFor(() => expect(f.lifecycle.state).toBe('ready'));
  const next = new RemoteCommandExecutor(dependencies(new RemoteCommandJournal(reopen())));
  const outcome = await next.execute(row);
  expect(outcome).toMatchObject({ re: commandId, outcome: 'accepted' });
  expect(await next.execute(row)).toEqual(outcome);
  expect(submit).toHaveBeenCalledTimes(2);
  if (op === 'prompt') expect(prompt).toHaveBeenCalledOnce();
  else expect(f.store.snapshot().sessions).toHaveLength(created + 1);
});

it('keeps a refused remote command deferred when the hold that closed admission is itself refused and reopens', async () => {
  const f = await managedServer(60_000); const { database } = await openRemoteDatabase();
  const journal = new RemoteCommandJournal(database);
  const checking = gate(); let hold: Promise<Response> | undefined;
  // The executor sees the refusal only after the busy hold has reopened admission.
  const executor = new RemoteCommandExecutor({ submit: async (request, remote) => { const response = await f.server.submitRemote(request, remote); await hold; return response; },
    lookup: request => f.server.hasRemoteRequest(request), hostIdentity: () => ({ kind: 'personal', userId: requester }), projects: () => [], isShared: () => true,
    markWebCreated: vi.fn(), capabilities: structuredClone(capabilities), journal });
  vi.spyOn(f.server, 'activity').mockImplementationOnce(async () => {
    await checking.promise; return { runs: 0, work: 1, workByKind: { sessions: 0, processes: 1, interactions: 0, providers: 0 } };
  });
  const withdraw = f.store.withdrawRequest.bind(f.store);
  vi.spyOn(f.store, 'withdrawRequest').mockImplementationOnce(request => { withdraw(request); checking.resolve(); });
  const restore = f.registry.restore.bind(f.registry);
  vi.spyOn(f.registry, 'restore').mockImplementationOnce(async session => {
    hold = f.server.requestManagement({ v: 1, id: id(), op: 'host.restart', params: { expected: f.owner.identity, mode: 'hold' } });
    await vi.waitFor(() => expect(f.server.admissionClosed()).toBe(true));
    return restore(session);
  });
  const prompt = vi.spyOn(f.root.runtime.session, 'prompt');
  const row = { id: id(), requester, expiresAt, command: { op: 'prompt', session: f.root.sessionId, params: { text: 'Run once' } } satisfies RemoteCommand };
  expect(await executor.execute(row)).toBeUndefined();
  expect(await hold).toMatchObject({ outcome: 'rejected', error: { code: 'busy' } });
  expect(f.server.admissionClosed()).toBe(false);
  expect(journal.get(row.id)).toMatchObject({ state: 'dispatching', deferred: true });
  expect(prompt).not.toHaveBeenCalled();
  expect(await executor.execute(row)).toMatchObject({ outcome: 'accepted' });
  expect(prompt).toHaveBeenCalledOnce();
});

it('expires a deferred remote command like a fresh one', async () => {
  const f = await fixture(); const commandId = id();
  f.submit.mockImplementationOnce(async request => deferredResponse({ v: 1, re: request.id, outcome: 'rejected', error: { code: 'busy', message: 'Daemon is draining.', retryable: false } }));
  vi.mocked(f.options.lookup).mockReturnValue(false);
  const row = { id: commandId, requester, expiresAt: 10_000, claimedAt: 1_000, command: { op: 'prompt', session, params: { text: 'Late' } } satisfies RemoteCommand };
  expect(await f.executor.execute(row, { startedAt: 2_000, receivedAt: 2_000 })).toBeUndefined();
  expect(await f.executor.execute(row, { startedAt: 60_000, receivedAt: 60_000 })).toMatchObject({ outcome: 'rejected', error: { code: 'expired' } });
  expect(f.submit).toHaveBeenCalledOnce();
  expect(f.journal.get(commandId)).toMatchObject({ state: 'completed' });
});

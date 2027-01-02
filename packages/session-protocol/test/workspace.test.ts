import { describe, expect, it, vi } from 'vitest';
import { Type } from 'typebox';
import { Value } from 'typebox/value';
import { deferredUnion } from '../src/deferred-union.js';
import {
  OPERATION_CATALOG, ROW_SCHEMA_VERSION, WORKSPACE_LIMITS, WORKSPACE_REALTIME_EVENTS, WorkspaceFrameDecoder, WorkspaceMethods, WorkspaceSendWindow,
  encodeWorkspaceFrame, parseClientCommandAccepted, parseClientCommandOutcomes, parseClientCommandRequest, parseClientEnvelope, parseClientSessionSummary, parseClientStoredSession, parseHostRegistration,
  parseOperationResult, parsePublishedSession, parseRemoteCommand, parseRemoteCommandOutcome, parseRemoteConfigureParams, parseRemoteStatus, parseServerEnvelope, parseSessionSnapshot,
  parseWorkspaceFrame, parseWorkspaceMessage, parseWorkspaceParams, parseWorkspaceResult, parseWorkspaceStreamConnection, parseWorkspaceStreamToken,
  utf8Bytes, workspaceTopic,
  type WorkspaceEvent, type WorkspaceFrame, type WorkspaceMethod, type WorkspaceParams, type WorkspaceRequest, type WorkspaceResponse, type WorkspaceResult,
} from '../src/index.js';
import { remoteStatus, request, snapshot, workspaceChannel } from './fixtures.js';

const file = { name: 'file.ts', path: 'src/file.ts', type: 'file' } as const;
const fileText = { kind: 'text', content: 'export {};\n', language: 'typescript' } as const;
const diff = { original: { kind: 'missing' } as const, modified: fileText };
const terminal = { id: 'terminal', session: 'session', folder: '.' };
const hash = 'a'.repeat(40);
const methods = {
  'files.list': ['view', { path: '.' }, { available: true, entries: [file] }],
  'files.read': ['view', { path: file.path }, fileText],
  'files.find': ['view', { query: 'file' }, [file]],
  'files.resolve': ['view', { paths: [file.path] }, [{ input: file.path, path: file.path, kind: 'file' }]],
  'git.repositories': ['view', {}, [{ path: 'example repo', name: 'example repo' }]],
  'git.status': ['view', {}, { available: true, repository: true, prefix: 'apps/desktop', branch: 'main', changes: [{ path: file.path, status: 'untracked', staged: false }] }],
  'git.diff': ['view', { path: file.path, staged: false }, diff],
  'git.log': ['view', { limit: 20 }, { commits: [{ hash, parents: [], refs: [], subject: 'Initial commit', message: '', author: 'Fixture', time: 1 }], more: false }],
  'git.branches': ['view', {}, [{ name: 'main', current: true }, { name: 'origin/main', current: false, remote: true }]],
  'git.commitFiles': ['view', { commit: hash }, [{ path: file.path, status: 'added' }]],
  'git.commitDiff': ['view', { commit: hash, path: file.path, oldPath: 'old.ts' }, diff],
  'git.pullRequestUrl': ['view', {}, 'https://example.test/pull/new/main'],
  'git.commitMessage': ['control', {}, 'fix: close the stream'],
  'git.action': ['control', { type: 'stage', paths: [file.path] }, null],
  'watch.start': ['view', {}, null],
  'watch.stop': ['view', {}, null],
  'terminal.open': ['control', { cols: 80, rows: 24 }, terminal],
  'terminal.list': ['control', {}, [terminal]],
  'terminal.read': ['control', { id: terminal.id, inspectChild: true }, { ...terminal, output: 'hello', offset: 7, hasChild: true }],
  'terminal.write': ['control', { id: terminal.id, data: '\u0003' }, null],
  'terminal.resize': ['control', { id: terminal.id, cols: 50, rows: 20 }, null],
  'terminal.close': ['control', { id: terminal.id }, null],
  'browser.attach': ['view', { id: 'view' }, null],
  'browser.send': ['control', { id: 'view', data: '{"x":12,"y":15}' }, null],
  'browser.detach': ['view', { id: 'view' }, null],
  'browser.status': ['view', {}, 'reported'],
} satisfies { [M in WorkspaceMethod]: [(typeof WorkspaceMethods)[M]['access'], WorkspaceParams<M>, WorkspaceResult<M>] };

it('builds a deferred union only when used and preserves it when TypeBox copies a containing schema', () => {
  const build = vi.fn(() => [Type.Literal('ready'), Type.Literal('closed')]);
  const schema = Type.Object({ state: deferredUnion<'ready' | 'closed'>(2, build) });
  expect(build).not.toHaveBeenCalled();
  const copy = Type.Unsafe<unknown>(schema);
  expect(Value.Check(copy, { state: 'ready' })).toBe(true);
  expect(Value.Check(copy, { state: 'unknown' })).toBe(false);
  expect(JSON.parse(JSON.stringify(schema))).toEqual(JSON.parse(JSON.stringify(copy)));
  expect(build).toHaveBeenCalledOnce();
});

describe('workspace methods', () => {
  it.each(Object.keys(methods) as WorkspaceMethod[])('validates %s params and result and declares its access', method => {
    const [access, params, result] = methods[method];
    expect(WorkspaceMethods[method].access).toBe(access);
    expect(parseWorkspaceParams(method, params)).toEqual(params);
    expect(parseWorkspaceResult(method, result)).toEqual(result);
    const request = { type: 'request', id: '1', method, params };
    const response = { type: 'response', re: '1', method, outcome: 'accepted', result };
    expect(parseWorkspaceFrame(request)).toEqual(request);
    expect(parseWorkspaceFrame(response)).toEqual(response);
    expect(() => parseWorkspaceFrame({ ...request, params: null })).toThrow();
    expect(() => parseWorkspaceFrame({ ...response, result: 42 })).toThrow();
  });

  it('only carries relative paths and full Git commit IDs', () => {
    for (const path of ['/etc/passwd', '../file', 'a/../file', 'a\n/../file', 'a/..', 'a\\..\\file', 'C:/file', 'C:file', '\\server\\file']) {
      expect(() => parseWorkspaceParams('files.read', { path })).toThrow();
      expect(() => parseWorkspaceParams('files.resolve', { paths: [path] })).toThrow();
      expect(() => parseWorkspaceResult('files.find', [{ ...file, path }])).toThrow();
    }
    expect(() => parseWorkspaceParams('git.commitFiles', { commit: '--all' })).toThrow();
  });

  it('accepts a direct repository selector on every Git call except discovery', () => {
    for (const [method, [, params]] of Object.entries(methods)) {
      if (!method.startsWith('git.') || method === 'git.repositories') continue;
      const request = { type: 'request', id: '1', method, params: { ...params, repository: 'example repo' } };
      expect(parseWorkspaceFrame(request)).toEqual(request);
      for (const repository of ['.', '..', 'a/b', '../repo', '/repo', 'a\\b', 'C:repo', null]) {
        expect(() => parseWorkspaceFrame({ ...request, params: { ...request.params, repository } })).toThrow();
      }
    }
    expect(() => parseWorkspaceParams('git.repositories', { repository: 'repo' })).toThrow();
    expect(() => parseWorkspaceResult('git.repositories', [{ path: 'nested/repo', name: 'repo' }])).toThrow();
    expect(() => parseWorkspaceResult('git.repositories', Array.from({ length: WORKSPACE_LIMITS.gitRepositories + 1 }, (_, index) => ({
      path: `repo-${index}`, name: `repo-${index}`,
    })))).toThrow();
  });

  it('uses a repository-relative Git prefix and reports missing folders without client-only reasons', () => {
    const status = methods['git.status'][2];
    expect(parseWorkspaceResult('git.status', { ...status, prefix: '' })).toMatchObject({ prefix: '' });
    expect(() => parseWorkspaceResult('git.status', { ...status, prefix: '/repo' })).toThrow();
    expect(() => parseWorkspaceResult('git.status', { ...status, prefix: undefined })).toThrow();
    const noRepository = { available: true, repository: false };
    expect(parseWorkspaceResult('git.status', noRepository)).toEqual(noRepository);
    for (const method of ['git.status', 'files.list'] as const) {
      const missing = { available: false, reason: 'folder-missing' };
      expect(parseWorkspaceResult(method, missing)).toEqual(missing);
      expect(() => parseWorkspaceResult(method, { ...missing, reason: 'not-on-this-device' })).toThrow();
    }
  });

  it('bounds UTF-8 data, directory entries, Git output and terminal counts', () => {
    expect(() => parseWorkspaceParams('terminal.write', { id: terminal.id, data: 'é'.repeat(WORKSPACE_LIMITS.terminalWriteBytes / 2 + 1) })).toThrow();
    expect(() => parseWorkspaceResult('files.read', { ...fileText, content: 'é'.repeat(WORKSPACE_LIMITS.fileBytes / 2 + 1) })).toThrow();
    expect(() => parseWorkspaceResult('files.find', Array.from({ length: WORKSPACE_LIMITS.directoryEntries + 1 }, () => file))).toThrow();
    expect(() => parseWorkspaceResult('terminal.list', Array.from({ length: WORKSPACE_LIMITS.terminalsPerSession + 1 }, () => terminal))).toThrow();
    expect(() => parseWorkspaceResult('terminal.read', { ...terminal, output: 'x'.repeat(WORKSPACE_LIMITS.scrollbackBytes + 1), offset: 0 })).toThrow();
    const log = { ...methods['git.log'][2], commits: [{ ...methods['git.log'][2].commits[0], message: 'x'.repeat(WORKSPACE_LIMITS.gitOutputBytes) }] };
    expect(() => parseWorkspaceResult('git.log', log)).toThrow('Encoded field limit');
  });

  it('parses pushed events and correlated failures', () => {
    const events: WorkspaceEvent[] = [
      { type: 'event', event: 'watch.changed', data: {} },
      { type: 'event', event: 'terminal.data', data: { id: terminal.id, data: 'hello', offset: 2 } },
      { type: 'event', event: 'terminal.exit', data: { ...terminal, exitCode: 0 } },
      { type: 'event', event: 'browser.event', data: { id: 'view', type: 'message', data: 'frame' } },
    ];
    for (const event of events) {
      expect(parseWorkspaceFrame(event)).toEqual(event);
      expect(() => parseWorkspaceFrame({ ...event, data: null })).toThrow();
    }
    const failure = { type: 'response', re: '1', method: 'git.action', outcome: 'rejected', error: { code: 'forbidden', message: 'Read only', retryable: false } };
    expect(parseWorkspaceFrame(failure)).toEqual(failure);
    expect(() => parseWorkspaceFrame({ ...failure, method: 'git.unknown' })).toThrow();
  });

  it('accepts only literal true for the terminal write inline output opt-in', () => {
    const request = { type: 'request', id: '1', method: 'terminal.write',
      params: { id: terminal.id, data: 'a', inlineOutput: true },
    } satisfies WorkspaceRequest<'terminal.write'>;
    expect(parseWorkspaceFrame(request)).toEqual(request);
    for (const inlineOutput of [false, null, 'true', 1]) {
      expect(() => parseWorkspaceFrame({ ...request, params: { ...request.params, inlineOutput } })).toThrow();
    }
  });

  it('carries terminal data on an accepted terminal write reply without changing its result', () => {
    const response = { type: 'response', re: '1', method: 'terminal.write', outcome: 'accepted', result: null } as const;
    const output = { id: terminal.id, data: 'é', offset: 2 };
    const inline = { ...response, output } satisfies WorkspaceResponse<'terminal.write'>;
    expect(parseWorkspaceFrame(response)).toEqual(response);
    expect(parseWorkspaceFrame(inline)).toEqual(inline);
    expect(parseWorkspaceMessage(encodeWorkspaceFrame(inline, 1)[0])).toEqual({ type: 'frame', sequence: 1, frame: inline });
    expect(() => parseWorkspaceFrame({ ...inline, output: { ...output, offset: -1 } })).toThrow();
    expect(() => parseWorkspaceFrame({ ...inline, output: { ...output, data: 'é'.repeat(WORKSPACE_LIMITS.scrollbackBytes / 2 + 1) } })).toThrow('UTF-8 field limit');
    expect(() => parseWorkspaceFrame({ ...response, result: output })).toThrow();

    const other = { ...response, method: 'terminal.resize' };
    const refused = { type: 'response', re: response.re, method: response.method, outcome: 'rejected',
      error: { code: 'forbidden', message: 'Read only', retryable: false } };
    expect(parseWorkspaceFrame({ ...other, output })).toEqual(other);
    expect(parseWorkspaceFrame({ ...refused, output })).toEqual(refused);
  });
});

const smallFrame = { type: 'event', event: 'watch.changed', data: {} } satisfies WorkspaceFrame;
const largeFrame = { type: 'response', re: 'file', method: 'files.read', outcome: 'accepted',
  result: { ...fileText, content: 'é\n😀'.repeat(150_000) } } satisfies WorkspaceFrame;

describe('workspace wire messages', () => {
  it('coalesces small messages, acknowledges the highest sequence on idle and ignores duplicate bytes', () => {
    const decoder = new WorkspaceFrameDecoder();
    const [first] = encodeWorkspaceFrame(smallFrame, 1);
    const [second] = encodeWorkspaceFrame(smallFrame, 2);
    expect(first).toEqual({ type: 'frame', sequence: 1, frame: smallFrame });
    expect(decoder.push(second, 0)).toEqual({ type: 'data', acknowledgementDue: false, frame: smallFrame });
    expect(decoder.push(second, 400)).toEqual({ type: 'data', acknowledgementDue: false });
    expect(decoder.push(first, 600)).toEqual({ type: 'data', acknowledgementDue: false, frame: smallFrame });
    expect(decoder.takeAcknowledgement(WORKSPACE_LIMITS.acknowledgementIdleMs - 1)).toBeUndefined();
    const ack = { type: 'ack', sequence: 2 };
    expect(decoder.takeAcknowledgement(WORKSPACE_LIMITS.acknowledgementIdleMs)).toEqual(ack);
    expect(decoder.push(first, 1500)).toEqual({ type: 'data', acknowledgementDue: false });
    expect(decoder.push(ack, 1600)).toEqual(ack);
    expect(decoder.takeAcknowledgement(3000)).toBeUndefined();
  });

  it('owes a cumulative acknowledgement at the byte threshold, even before idle', () => {
    const { acknowledgementBytes, messageBytes, unacknowledgedBytes } = WORKSPACE_LIMITS;
    expect(acknowledgementBytes).toBeLessThanOrEqual(unacknowledgedBytes - messageBytes);
    const decoder = new WorkspaceFrameDecoder();
    const blank = { type: 'event', event: 'browser.event', data: { id: 'view', type: 'message', data: '' } } satisfies WorkspaceFrame;
    const [first] = encodeWorkspaceFrame(smallFrame, 1);
    const overhead = utf8Bytes(JSON.stringify(encodeWorkspaceFrame(blank, 2)[0]));
    const payloadBytes = acknowledgementBytes - overhead - utf8Bytes(JSON.stringify(first));
    const [second] = encodeWorkspaceFrame({ ...blank, data: { ...blank.data, data: 'é'.repeat(Math.floor(payloadBytes / 2)) + 'x'.repeat(payloadBytes % 2) } }, 2);
    expect(decoder.push(first, 0)).toMatchObject({ acknowledgementDue: false });
    expect(decoder.takeAcknowledgement(0)).toBeUndefined();
    expect(decoder.push(second, 1)).toMatchObject({ acknowledgementDue: true });
    expect(decoder.takeAcknowledgement(1)).toEqual({ type: 'ack', sequence: 2 });
    expect(decoder.takeAcknowledgement(1)).toBeUndefined();
  });

  it('reassembles UTF-8 JSON parts out of order and never delivers duplicates', () => {
    const parts = encodeWorkspaceFrame(largeFrame, 1);
    expect(parts.length).toBeGreaterThan(2);
    for (const part of parts) {
      expect(part.type).toBe('part');
      expect(utf8Bytes(JSON.stringify(part))).toBeLessThanOrEqual(WORKSPACE_LIMITS.messageBytes);
    }
    const decoder = new WorkspaceFrameDecoder();
    for (const part of parts.slice(1).reverse()) {
      const result = decoder.push(part, 0);
      expect(result).not.toHaveProperty('frame');
      expect(decoder.push(part, 0)).toEqual(result);
    }
    expect(decoder.push(parts[0], 0)).toEqual({ type: 'data', acknowledgementDue: true, frame: largeFrame });
    expect(decoder.push(parts[0], 0)).toEqual({ type: 'data', acknowledgementDue: true });
    expect(decoder.takeAcknowledgement(0)).toEqual({ type: 'ack', sequence: parts.length });
    expect(decoder.lostMessages).toBe(0);
  });

  it('refuses oversized frames, part metadata and messages', () => {
    const first = encodeWorkspaceFrame(largeFrame, 1)[0]!;
    expect(() => new WorkspaceFrameDecoder().push({ ...first, size: WORKSPACE_LIMITS.frameBytes + 1 })).toThrow();
    expect(() => new WorkspaceFrameDecoder().push({ ...first, sequence: Number.MAX_SAFE_INTEGER })).toThrow();
    expect(() => parseWorkspaceMessage({ ...first, data: 'AA==' })).toThrow();
    expect(() => parseWorkspaceMessage({ type: 'frame', sequence: 1, frame: largeFrame })).toThrow();
    const oversize: WorkspaceFrame = { ...largeFrame, result: { ...fileText, content: 'x'.repeat(WORKSPACE_LIMITS.fileBytes + 1) } };
    expect(() => encodeWorkspaceFrame(oversize, 1)).toThrow();
  });

  it('advances past lost messages, drops incomplete frames and still delivers new frames', () => {
    const decoder = new WorkspaceFrameDecoder();
    const parts = encodeWorkspaceFrame(largeFrame, 1);
    decoder.push(parts[0]);
    for (const part of parts.slice(2)) expect(decoder.push(part)).not.toHaveProperty('frame');
    const send = (sequence: number) => decoder.push(encodeWorkspaceFrame(smallFrame, sequence)[0]);
    for (let sequence = parts.length + 1; sequence < 2 + WORKSPACE_LIMITS.reorderMessages; sequence++) {
      expect(send(sequence)).toMatchObject({ frame: smallFrame });
    }
    expect(decoder.lostMessages).toBe(0);
    const expiry = 2 + WORKSPACE_LIMITS.reorderMessages;
    expect(send(expiry)).toMatchObject({ frame: smallFrame });
    expect(decoder.lostMessages).toBe(1);
    expect(decoder.push(parts[1])).not.toHaveProperty('frame');
    expect(send(expiry)).not.toHaveProperty('frame');
    const next = encodeWorkspaceFrame(largeFrame, expiry + 1);
    for (const piece of next.slice(0, -1)) expect(decoder.push(piece)).not.toHaveProperty('frame');
    expect(decoder.push(next.at(-1))).toMatchObject({ frame: largeFrame });
    expect(send(10_000)).toMatchObject({ frame: smallFrame });
    expect(decoder.lostMessages).toBe(10_000 - WORKSPACE_LIMITS.reorderMessages - expiry - next.length + 1);
  });

  it('charges actual serialized bytes and releases all pending messages through the acknowledged sequence', () => {
    const window = new WorkspaceSendWindow();
    const [first, second, third] = encodeWorkspaceFrame(largeFrame, window.nextSequence);
    expect(window.trySend(first!)).toBe(true);
    expect(window.trySend(second!)).toBe(true);
    const pending = utf8Bytes(JSON.stringify(first)) + utf8Bytes(JSON.stringify(second));
    expect(window.unacknowledgedBytes).toBe(pending);
    expect(window.trySend(third!)).toBe(false);
    expect(window.nextSequence).toBe(3);
    expect(window.acknowledge({ type: 'ack', sequence: 3 })).toBe(false);
    expect(window.acknowledge({ type: 'ack', sequence: 2 })).toBe(true);
    expect(window.unacknowledgedBytes).toBe(0);
    expect(window.acknowledge({ type: 'ack', sequence: 2 })).toBe(false);
    expect(window.trySend(third!)).toBe(true);
    expect(window.unacknowledgedBytes).toBeLessThanOrEqual(WORKSPACE_LIMITS.unacknowledgedBytes);
    expect(window.acknowledge({ type: 'ack', sequence: 1 })).toBe(false);
    expect(window.acknowledge({ type: 'ack', sequence: 3 })).toBe(true);
    expect(window.unacknowledgedBytes).toBe(0);
  });
});

const session = '5273da38-b2a5-4db4-b6fc-303b9e50c4e7';
const hostId = 'c0d1d39c-e356-412e-8388-6489b0c42911';
const published = { schemaVersion: ROW_SCHEMA_VERSION, session, directory: 'project', shared: true, title: 'Title', state: 'open', runState: 'idle' } as const;
const summary = { session, host: { id: hostId, name: 'Host', kind: 'workstation', teamId: hostId }, title: 'Title', directory: 'project', state: 'open', runState: 'idle', updatedAt: 1 };
const registration = { name: 'Host', daemonVersion: '1', rowSchemaVersion: ROW_SCHEMA_VERSION, capabilities: { operations: ['prompt'], interactionKinds: [] }, projects: [] };

it('keeps publication, host capabilities, remote status and client replies compatible with omitted workspace fields', () => {
  const { schemaVersion: _, ...stored } = published;
  const storedSession = { ...stored, updatedAt: 1, lastSeq: 0 };
  expect(parsePublishedSession(published)).toEqual(published);
  expect(parseClientStoredSession(storedSession)).toEqual(storedSession);
  expect(parseClientSessionSummary(summary)).toEqual(summary);
  expect(parseHostRegistration(registration)).toEqual(registration);
  expect(parseRemoteStatus(remoteStatus)).toEqual(remoteStatus);
  expect(parseRemoteConfigureParams({ action: 'share', share: 'all' })).toEqual({ action: 'share', share: 'all' });

  const git = { repository: true, branch: 'main', worktree: true, ahead: 1, behind: 0, changes: 2 };
  expect(parsePublishedSession({ ...published, git }).git).toEqual(git);
  expect(parseClientStoredSession({ ...storedSession, git }).git).toEqual(git);
  expect(parseClientSessionSummary({ ...summary, git }).git).toEqual(git);
  expect(parseSessionSnapshot(snapshot)).toEqual(snapshot);
  expect(parseSessionSnapshot({ ...snapshot, git }).git).toEqual(git);
  const entry = { session: snapshot.session, root: snapshot.root, cwd: snapshot.cwd, title: snapshot.title, state: snapshot.state,
    residency: snapshot.residency, revision: snapshot.revision, run: snapshot.run, policy: snapshot.policy, lastActivity: 1 };
  expect(parseOperationResult('sessions.list', { entries: [entry] })).toEqual({ entries: [entry] });
  expect(parseOperationResult('sessions.list', { entries: [{ ...entry, git }] }).entries[0]?.git).toEqual(git);
  for (const access of ['off', 'view', 'control']) {
    const workspace = { access, views: ['files'] };
    expect(parseHostRegistration({ ...registration, capabilities: { ...registration.capabilities, workspace } }).capabilities.workspace).toEqual(workspace);
    expect(parseRemoteStatus({ ...remoteStatus, workspaceAccess: access }).workspaceAccess).toBe(access);
    expect(parseRemoteConfigureParams({ action: 'workspace', access })).toEqual({ action: 'workspace', access });
  }
  expect(() => parseHostRegistration({ ...registration, capabilities: { ...registration.capabilities, operations: ['workspace.open'] } })).toThrow();
});

it('parses workspace.open and requires remote results to echo the command ID as the channel', () => {
  const command = { op: 'workspace.open', session, params: { access: 'view' } };
  expect(parseRemoteCommand(command)).toEqual(command);
  expect(() => parseRemoteCommand({ ...command, session: undefined })).toThrow();
  expect(() => parseRemoteCommand({ ...command, params: { access: 'off' } })).toThrow();
  const id = '01961234-0000-7000-8000-000000000001';
  const outcome = { v: 1, re: id, outcome: 'accepted', result: { channel: id } };
  const outcomes = (result: unknown) => ({ commands: [{ id, session, op: command.op, state: 'completed', outcome: { ...outcome, result } }] });
  expect(parseRemoteCommandOutcome(outcome)).toEqual(outcome);
  expect(parseClientCommandOutcomes(outcomes(outcome.result)).commands[0]?.outcome).toEqual(outcome);
  expect(() => parseRemoteCommandOutcome({ ...outcome, result: { channel: workspaceChannel } })).toThrow('Workspace channel must match the remote command ID');
  expect(() => parseClientCommandOutcomes(outcomes({ channel: workspaceChannel }))).toThrow('Workspace channel must match the remote command ID');
  expect(() => parseClientCommandOutcomes(outcomes({}))).toThrow();
  expect(parseOperationResult('workspace.open', { channel: 'local-channel' })).toEqual({ channel: 'local-channel' });
  expect(workspaceTopic(workspaceChannel)).toBe(`workspace:${workspaceChannel}`);
  expect(() => workspaceTopic('not-a-channel')).toThrow();
  expect(WORKSPACE_REALTIME_EVENTS).toEqual({ client: 'workspace.client', host: 'workspace.host' });
});

it('accepts a stream project from the platform and ignores one supplied by a workspace viewer', () => {
  const id = '01961234-0000-7000-8000-000000000001';
  const endpoint = { url: 'https://stream.example.test', key: 'stream-publishable-key' };
  const command = { op: 'workspace.open', session, params: { access: 'view' } };
  const claimed = { ...command, params: { ...command.params, stream: endpoint } };
  expect(parseRemoteCommand(claimed)).toEqual(claimed);
  expect(parseClientCommandRequest({ id, command: claimed })).toEqual({ id, command });
  expect(parseClientCommandRequest({ id, command: { ...command, params: { ...command.params, stream: 'invalid' } } })).toEqual({ id, command });
  const token = { token: 'test-stream-token', expiresAt: 600_000 };
  const stream = { ...endpoint, ...token };
  const accepted = { id, state: 'pending', expiresAt: 30_000 };
  expect(parseClientCommandAccepted(accepted)).toEqual(accepted);
  expect(parseClientCommandAccepted({ ...accepted, stream })).toEqual({ ...accepted, stream });
  expect(parseWorkspaceStreamConnection(stream)).toEqual(stream);
  expect(parseWorkspaceStreamConnection({ ...stream, url: 'http://127.0.0.1:8000' }).url).toBe('http://127.0.0.1:8000');
  expect(parseWorkspaceStreamToken(token)).toEqual(token);
  expect(() => parseWorkspaceStreamToken({ ...token, expiresAt: '600000' })).toThrow();
  expect(() => parseClientCommandAccepted({ ...accepted, stream: endpoint })).toThrow();
  expect(() => parseWorkspaceStreamConnection({ ...stream, url: 'https://viewer@stream.example.test' })).toThrow();
  expect(() => parseWorkspaceStreamConnection({ ...stream, url: 'http://stream.example.test' })).toThrow();
});

it('carries workspace messages on the local socket without using session revisions', () => {
  expect(OPERATION_CATALOG['workspace.open']).toEqual({ scope: 'session', mutation: true, storage: 'connection' });
  const [message] = encodeWorkspaceFrame(smallFrame, 1);
  const channel = 'local-channel';
  const frame = request('workspace.send', { channel, message });
  expect(parseClientEnvelope(frame)).toEqual(frame);
  const notification = { v: 1, workspace: channel, message };
  expect(parseServerEnvelope(notification)).toEqual(notification);
  expect(() => parseServerEnvelope({ ...notification, workspace: '' })).toThrow();
});

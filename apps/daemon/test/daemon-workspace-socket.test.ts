import { once } from 'node:events';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { Type } from 'typebox';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { encodeFrame, encodeWorkspaceFrame, JsonLineDecoder, LIMITS, parseSchema, parseServerEnvelope, WORKSPACE_LIMITS, WorkspaceFrameDecoder,
  type ClientEnvelope, type Operation, type Response, type WorkspaceAccess, type WorkspaceFrame, type WorkspaceMessage, type WorkspaceRequest } from '@felan-ai/session-protocol';
import { connectLocalIpc, protocolTarget, type ResolvedDaemonTarget } from '../src/client.js';
import { DaemonOperationalLog } from '../src/daemon/operational-log.js';
import { BoundedDaemonLogs } from '../src/daemon/supervisor.js';
import { SessionServer } from '../src/daemon/server.js';
import { TestHostConfiguration } from './fixtures/host-services.js';
import { gate, requestId, serverFixture } from './fixtures/server.js';
import { offlineModel } from './fixtures/registry.js';

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

async function fixture() {
  const f = await serverFixture();
  const sink = new BoundedDaemonLogs(f.owner);
  const log = new DaemonOperationalLog(sink);
  const server = new SessionServer({ registry: f.registry, models: f.root.runtime.session.modelRuntime, version: 'fixture', workspaceLog: log,
    configuration: new TestHostConfiguration({ definitions: [], assertCurrent: () => f.registry.assertAdmission() }) });
  cleanups.push(async () => { server.close(); await server.settleCommands(); sink.close(); await f.dispose(); });
  await server.start();
  return { ...f, server, log, sink, connect: () => connect(f.owner.target), session: f.root.sessionId };
}

async function connect(target: ResolvedDaemonTarget) {
  const socket = await connectLocalIpc(target);
  cleanups.push(async () => { socket.destroy(); });
  const decoder = new JsonLineDecoder();
  const operations = new Map<string, Operation>();
  const responses = new Map<string, Response>();
  const channels = new Map<string, { decoder: WorkspaceFrameDecoder; messages: WorkspaceMessage[]; frames: WorkspaceFrame[] }>();
  const channelInbox = (channel: string) => {
    if (!channels.has(channel)) channels.set(channel, { decoder: new WorkspaceFrameDecoder(), messages: [], frames: [] });
    return channels.get(channel)!;
  };
  let failure: unknown;
  let rawHello: unknown;
  socket.on('error', error => { failure = error; });
  socket.on('data', chunk => {
    try {
      for (const data of decoder.push(chunk)) {
        const replyTo = data && typeof data === 'object' && 're' in data && typeof data.re === 'string' ? data.re : undefined;
        if (replyTo === 'hello') rawHello = data;
        const envelope = parseServerEnvelope(data, replyTo ? operations.get(replyTo) : undefined);
        if ('re' in envelope) responses.set(envelope.re, envelope);
        if ('workspace' in envelope) {
          const inbox = channelInbox(envelope.workspace);
          inbox.messages.push(envelope.message);
          const decoded = inbox.decoder.push(envelope.message);
          if (decoded.type === 'data' && decoded.frame) inbox.frames.push(decoded.frame);
        }
      }
    } catch (error) { failure = error; socket.destroy(); }
  });

  const waitFor = <T>(description: string, find: () => T | undefined) => vi.waitFor(() => {
    if (failure) throw failure;
    const result = find();
    expect(result, `Waiting for ${description}`).toBeDefined();
    return result!;
  }, { timeout: 10_000 });
  const send = (request: ClientEnvelope) => {
    operations.set(request.id, request.op);
    socket.write(encodeFrame(request));
    const name = request.op === 'workspace.send' ? `${request.op} ${request.params.message.type} ${request.params.message.sequence}` : request.op;
    return waitFor(`the daemon reply to ${name}`, () => responses.get(request.id));
  };
  const hello = await send({ v: 1, id: 'hello', op: 'hello', params: {
    target: protocolTarget(target), protocol: 1, clientVersion: 'fixture', kind: 'headless', interactionKinds: [],
  } });
  if (hello.outcome !== 'accepted') throw new Error(hello.error.message);
  const sendMessage = (channel: string, message: WorkspaceMessage) => send({ v: 1, id: requestId(), op: 'workspace.send', params: { channel, message } });
  const sendRequest = (channel: string, sequence: number, request: WorkspaceRequest) => {
    const messages = encodeWorkspaceFrame(request, sequence);
    expect(messages).toHaveLength(1);
    return sendMessage(channel, messages[0]!);
  };
  const nextFrame = (channel: string, description: string, match: (frame: WorkspaceFrame) => boolean) =>
    waitFor(description, () => channelInbox(channel).frames.find(match));
  const nextResponse = (channel: string, id: string) => nextFrame(channel, `the workspace response to ${id}`, frame => frame.type === 'response' && frame.re === id);
  const nextAck = (channel: string, sequence: number) => waitFor(`the workspace acknowledgement for inbound message ${sequence}`,
    () => channelInbox(channel).messages.find(message => message.type === 'ack' && message.sequence === sequence));
  return { socket, hello, rawHello, send, sendMessage, sendRequest, channelInbox, nextFrame, nextResponse, nextAck, waitFor,
    open: async (session: string, access: WorkspaceAccess = 'control') => {
      const response = await send({ v: 1, id: requestId(), op: 'workspace.open', session, params: { access } });
      expect(response).toMatchObject({ outcome: 'accepted', result: { channel: expect.any(String) } });
      return (response as { result: { channel: string } }).result.channel;
    },
    close: (channel: string) => send({ v: 1, id: requestId(), op: 'workspace.close', params: { channel } }),
    call: async (channel: string, sequence: number, request: WorkspaceRequest) => {
      expect(await sendRequest(channel, sequence, request)).toMatchObject({ outcome: 'accepted' });
      return nextResponse(channel, request.id);
    },
  };
}

function multipartResolveRequest(): WorkspaceRequest {
  // .git paths make the request large without sending any paths to the filesystem helper.
  const path = `.git/${'a'.repeat(LIMITS.pathBytes - 5)}`;
  return { type: 'request', id: 'resolve', method: 'files.resolve', params: { paths: Array.from({ length: 160 }, () => path) } };
}

describe('daemon workspace channels over the local socket', { timeout: 30_000 }, () => {
  it('lets the released hello schema read a reply that advertises workspace repositories', async () => {
    // Keep the accepted reply and its nested schemas from session-protocol 0.8.1 independent of the current schemas.
    const text = (bytes: number) => Type.String({ minLength: 1, maxLength: bytes, 'x-maxBytes': bytes });
    const id = text(128);
    const path = Type.String({ ...text(4096), pattern: '^(?:/|[a-zA-Z]:[\\\\/]|\\\\\\\\)[^\u0000]*$' });
    const digest = Type.String({ pattern: '^[a-f0-9]{64}$' });
    const schema = Type.Object({ v: Type.Literal(1), re: id, outcome: Type.Literal('accepted'), result: Type.Object({
      attachmentId: id, principal: id, daemonVersion: text(128), protocol: Type.Literal(1),
      identity: Type.Object({ namespaceId: id, instanceId: id, agentDir: path, rootSet: Type.Array(path, { minItems: 1, uniqueItems: true }) }),
      composition: Type.Optional(Type.Object({
        managerPackage: text(256), managerVersion: text(128), providerDigest: digest, configDigest: digest, restartRequired: Type.Optional(Type.Boolean()),
      })),
      operations: Type.Array(text(128), { uniqueItems: true }),
      interactionKinds: Type.Array(Type.Enum(['select', 'confirm', 'input', 'editor', 'tool_approval', 'dependency', 'form']), { maxItems: 32, uniqueItems: true }),
      capabilities: Type.Optional(Type.Array(Type.Enum(['ui.status', 'ui.progress', 'ui.document', 'ui.view', 'ui.action', 'native.events']), { maxItems: 32, uniqueItems: true })),
    }) });
    const f = await fixture();
    const { rawHello } = await f.connect();
    expect(rawHello).toMatchObject({ result: { features: ['workspace.repositories'] } });
    const hello = parseSchema(schema, rawHello);
    expect(hello.result.operations).toEqual(expect.arrayContaining(['workspace.open', 'workspace.send', 'workspace.close']));
    expect(hello.result).not.toHaveProperty('features');
  });

  it('starts without a workspace service and creates it once for concurrent opens', async () => {
    const f = await fixture();
    const observe = vi.spyOn(f.registry, 'observeWorkspaceDisposal');
    expect(observe).not.toHaveBeenCalled();
    const peer = await f.connect();
    expect(observe).not.toHaveBeenCalled();
    const first = f.server.getWorkspace();
    const channel = await peer.open(f.session, 'view');
    expect(await f.server.getWorkspace()).toBe(await first);
    expect(observe).toHaveBeenCalledOnce();
    expect(await peer.close(channel)).toMatchObject({ outcome: 'accepted' });
  });

  it('does not hand out a workspace service when shutdown wins the first open', async () => {
    const f = await fixture();
    const opening = f.server.getWorkspace();
    const closed = f.server.close();
    await expect(opening).rejects.toMatchObject({ code: 'unavailable' });
    await closed;
    await expect(f.server.getWorkspace()).rejects.toMatchObject({ code: 'unavailable' });
  });

  it('records local stream lifecycle and unexpected call failures in the operational log', async () => {
    const f = await fixture();
    const call = vi.fn().mockRejectedValue(new Error('private data from /checkout/file.txt'));
    vi.spyOn(await f.server.getWorkspace(), 'subscribe').mockReturnValueOnce({ call, close() {} });
    const peer = await f.connect();
    const channel = await peer.open(f.session, 'view');
    const request = { type: 'request', id: 'list', method: 'files.list', params: { path: 'private-file.txt' } } as const;
    expect(await peer.call(channel, 1, request)).toMatchObject({ outcome: 'rejected', error: { code: 'unavailable' } });
    expect(await peer.close(channel)).toMatchObject({ outcome: 'accepted' });
    expect(f.log.page({}).entries.map(({ level, message }) => [level, message])).toEqual([
      ['info', `Opening workspace stream over the local connection for session ${f.session} with control access.`],
      ['error', 'Workspace call files.list failed: unavailable.'],
      ['info', `Closed workspace stream over the local connection for session ${f.session}: client_closed.`],
    ]);
  });

  it('closes a workspace channel when the diagnostic sink is unavailable', async () => {
    const f = await fixture();
    const peer = await f.connect();
    const channel = await peer.open(f.session);
    f.sink.close();
    expect(await peer.close(channel)).toMatchObject({ outcome: 'accepted' });
    expect(await peer.close(channel)).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  });

  it('keeps a viewed draft resident and delivering file events until the last local channel closes', async () => {
    const f = await fixture();
    const draft = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, clientRoot: true, model: offlineModel });
    const session = draft.sessionId;
    await writeFile(join(f.cwd, 'note.txt'), 'before');
    const peer = await f.connect();
    const first = await peer.open(session);
    const last = await peer.open(session);
    expect(await peer.call(last, 1, { type: 'request', id: 'watch', method: 'watch.start', params: {} })).toMatchObject({ outcome: 'accepted' });
    expect(await peer.close(first)).toMatchObject({ outcome: 'accepted' });
    expect(await f.registry.evictIdle()).not.toContain(session);
    expect(f.registry.binding(session)).toBe(draft);
    expect(f.store.sessionMetadata(session)).toMatchObject({ draft: true, state: 'open' });
    await writeFile(join(f.cwd, 'note.txt'), 'after');
    expect(await peer.nextFrame(last, 'the draft file watch event', frame => frame.type === 'event')).toEqual({ type: 'event', event: 'watch.changed', data: {} });
    expect(await peer.call(last, 2, { type: 'request', id: 'read', method: 'files.read', params: { path: 'note.txt' } })).toMatchObject({
      outcome: 'accepted', result: { kind: 'text', content: 'after' },
    });
    expect(await peer.close(last)).toMatchObject({ outcome: 'accepted' });
    expect(await f.registry.evictIdle()).toContain(session);
    expect(f.store.sessionMetadata(session).deletedAt).toBeDefined();
  });

  it('lists files, reads Git status and pushes a watch event without a poll or revision change', async () => {
    const f = await fixture();
    const runtime = f.root.agentRuntime;
    expect(await runtime.exec('git', ['init', '--quiet'], { cwd: f.cwd, timeout: 10_000 })).toMatchObject({ code: 0 });
    await writeFile(join(f.cwd, 'note.txt'), 'hello\n');
    const peer = await f.connect();
    expect(peer.hello).toMatchObject({ outcome: 'accepted', result: {
      operations: expect.arrayContaining(['workspace.open', 'workspace.send', 'workspace.close']), features: ['workspace.repositories'],
    } });
    const revision = f.store.sessionMetadata(f.session).revision;
    const channel = await peer.open(f.session, 'view');
    expect(await peer.call(channel, 1, { type: 'request', id: 'list', method: 'files.list', params: { path: '.' } })).toMatchObject({
      outcome: 'accepted', method: 'files.list', result: { available: true, entries: [{ path: 'note.txt', type: 'file' }] },
    });
    expect(await peer.call(channel, 2, { type: 'request', id: 'stage', method: 'git.action', params: { type: 'stage', paths: ['note.txt'] } })).toMatchObject({
      outcome: 'accepted', method: 'git.action', result: null,
    });
    expect(await peer.call(channel, 3, { type: 'request', id: 'status', method: 'git.status', params: {} })).toMatchObject({
      outcome: 'accepted', method: 'git.status', result: { repository: true, changes: [{ path: 'note.txt', staged: true }] },
    });
    expect(await peer.call(channel, 4, { type: 'request', id: 'watch', method: 'watch.start', params: {} })).toMatchObject({ outcome: 'accepted' });
    await writeFile(join(f.cwd, 'note.txt'), 'changed\n');
    expect(await peer.nextFrame(channel, 'the file watch event', frame => frame.type === 'event')).toEqual({ type: 'event', event: 'watch.changed', data: {} });
    expect(await peer.nextAck(channel, 4))
      .toEqual({ type: 'ack', sequence: 4 });
    expect(f.store.sessionMetadata(f.session).revision).toBe(revision);
  });

  it('acknowledges received frame parts and waits for credit before sending the rest of a large result', async () => {
    const f = await fixture();
    const content = 'x'.repeat(2 * WORKSPACE_LIMITS.messageBytes + 64 * 1024);
    await writeFile(join(f.cwd, 'large.txt'), content);
    const peer = await f.connect();
    const channel = await peer.open(f.session);
    const inbound = encodeWorkspaceFrame(multipartResolveRequest(), 1);
    expect(inbound).toHaveLength(2);
    const { messages, frames } = peer.channelInbox(channel);
    expect(await peer.sendMessage(channel, inbound[0]!)).toMatchObject({ outcome: 'accepted' });
    await peer.nextAck(channel, 1);
    expect(frames).toEqual([]);
    expect(await peer.sendMessage(channel, inbound[1]!)).toMatchObject({ outcome: 'accepted' });
    expect(await peer.nextResponse(channel, 'resolve')).toMatchObject({ outcome: 'accepted', result: [] });
    const resolveCredit = { type: 'ack', sequence: 1 } as const;
    expect(await peer.sendMessage(channel, resolveCredit)).toMatchObject({ outcome: 'accepted' });

    expect(await peer.sendRequest(channel, 3, { type: 'request', id: 'read', method: 'files.read', params: { path: 'large.txt' } })).toMatchObject({ outcome: 'accepted' });
    await peer.waitFor('the second outbound part of the files.read response', () => messages.find(message => message.type === 'part' && message.sequence === 3));
    // The duplicate ACK adds no credit. Its reply follows any parts the daemon has already queued.
    expect(await peer.sendMessage(channel, resolveCredit)).toMatchObject({ outcome: 'accepted' });
    expect(messages.filter(message => message.type === 'part').map(part => part.sequence)).toEqual([2, 3]);
    expect(frames.map(frame => frame.type === 'response' && frame.re)).toEqual(['resolve']);
    expect(await peer.sendMessage(channel, { type: 'ack', sequence: 3 })).toMatchObject({ outcome: 'accepted' });
    const result = await peer.nextResponse(channel, 'read');
    expect(result).toMatchObject({ outcome: 'accepted', method: 'files.read', result: { kind: 'text' } });
    expect((result as { result: { content: string } }).result.content === content).toBe(true);
  });

  it('returns request_capacity at the connection request and byte limits', async () => {
    const f = await fixture();
    const peer = await f.connect();
    const channel = await peer.open(f.session);
    const release = gate();
    cleanups.push(async () => release.resolve());
    const list = vi.spyOn(f.root.agentRuntime, 'listFiles').mockImplementation(async () => { await release.promise; return []; });
    const capacity = LIMITS.inflightRequests - 1;
    await Promise.all(Array.from({ length: capacity }, async (_, index) => {
      const response = await peer.sendRequest(channel, index + 1, { type: 'request', id: `list-${index}`, method: 'files.list', params: { path: '.' } });
      expect(response).toMatchObject({ outcome: 'accepted' });
    }));
    await vi.waitFor(() => expect(list).toHaveBeenCalledTimes(capacity), { timeout: 10_000 });
    const extra = { type: 'request', id: 'extra', method: 'files.list', params: { path: '.' } } as const;
    expect(await peer.sendRequest(channel, capacity + 1, extra)).toMatchObject({ outcome: 'rejected', error: { code: 'request_capacity' } });
    release.resolve();
    await peer.nextFrame(channel, 'a workspace response after releasing a request slot', frame => frame.type === 'response');
    expect(await peer.call(channel, capacity + 1, extra)).toMatchObject({ outcome: 'accepted' });
    expect(await peer.send({ v: 1, id: requestId(), op: 'prompt', session: f.session, params: { text: 'x'.repeat(LIMITS.unsentBytes) } }))
      .toMatchObject({ outcome: 'rejected', error: { code: 'request_capacity' } });
  });

  it('rejects oversized messages and retires a channel with an incomplete frame outside the reorder window', async () => {
    const f = await fixture();
    const peer = await f.connect();
    const channel = await peer.open(f.session);
    const exec = vi.spyOn(f.root.agentRuntime, 'exec');
    const frame = multipartResolveRequest();
    const whole = { type: 'frame', sequence: 1, frame } as const;
    expect(Buffer.byteLength(JSON.stringify(whole))).toBeGreaterThan(WORKSPACE_LIMITS.messageBytes);
    expect(await peer.sendMessage(channel, whole)).toMatchObject({ outcome: 'rejected', error: { code: 'invalid_request' } });
    const [first, second] = encodeWorkspaceFrame(frame, 1);
    if (first?.type !== 'part' || second?.type !== 'part') throw new Error('Expected a multipart request.');
    expect(await peer.sendMessage(channel, { ...first, size: WORKSPACE_LIMITS.frameBytes + 1 }))
      .toMatchObject({ outcome: 'rejected', error: { code: 'invalid_request' } });
    expect(await peer.sendMessage(channel, first)).toMatchObject({ outcome: 'accepted' });
    await peer.nextAck(channel, 1);
    expect(peer.channelInbox(channel).frames).toEqual([]);

    const list = { type: 'request', id: 'list', method: 'files.list', params: { path: '.' } } as const;
    expect(await peer.sendRequest(channel, WORKSPACE_LIMITS.reorderMessages + 2, list))
      .toMatchObject({ outcome: 'rejected', error: { code: 'resync_required' } });
    expect(await peer.sendMessage(channel, second)).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
    expect(exec).not.toHaveBeenCalled();
  });

  it('keeps channels private to their sockets and releases delivery on close or disconnect', async () => {
    const f = await fixture();
    const runtime = f.root.agentRuntime;
    const watch = runtime.watch!.bind(runtime);
    const stopped = vi.fn();
    vi.spyOn(runtime, 'watch').mockImplementation(async (...args) => {
      const close = await watch(...args);
      return () => { close(); stopped(); };
    });
    const first = await f.connect(); const other = await f.connect();
    const channel = await first.open(f.session);
    const start = { type: 'request', id: 'watch', method: 'watch.start', params: {} } as const;
    expect(await other.sendRequest(channel, 1, start)).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
    expect(await other.close(channel)).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
    expect(await first.call(channel, 1, start)).toMatchObject({ outcome: 'accepted' });
    expect(await first.close(channel)).toMatchObject({ outcome: 'accepted' });
    expect(stopped).toHaveBeenCalledOnce();
    expect(await first.sendRequest(channel, 2, start)).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });

    const reopened = await first.open(f.session);
    expect(await first.call(reopened, 1, start)).toMatchObject({ outcome: 'accepted' });
    const close = once(first.socket, 'close');
    first.socket.destroy(); await close;
    await vi.waitFor(() => expect(stopped).toHaveBeenCalledTimes(2), { timeout: 10_000 });
    expect(await other.open(f.session)).not.toBe(reopened);
  });
});

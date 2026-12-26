import { methods } from '@agentclientprotocol/sdk/unstable';
import { Type } from 'typebox';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { gate } from '../../daemon/test/fixtures/server.js';
import { AcpSessionRegistry } from '../src/acp/session-registry.js';
import { acpDaemonFixture } from './acp-daemon-fixture.js';

const cleanups: Array<() => Promise<void>> = [];
const releases: Array<() => void> = [];
const wait = (check: () => void) => vi.waitFor(check, { timeout: 5000 });
const text = (value: string) => ({ type: 'text' as const, text: value });
const prompt = (sessionId: string, value: string) => ({ sessionId, prompt: [text(value)] });
const allow = { state: 'answered', answer: { kind: 'tool_approval', optionId: 'allow-once' } };

afterEach(async () => {
  for (const release of releases.splice(0)) release();
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

function hold() {
  const pending = gate();
  releases.push(pending.resolve);
  return pending;
}

async function fixture(options: Parameters<typeof acpDaemonFixture>[0] = {}, subagents = true) {
  const f = await acpDaemonFixture(options);
  const sessions = new AcpSessionRegistry({ createClient: f.createClient });
  cleanups.push(() => f.dispose(), () => sessions.dispose());
  sessions.initialize({ ...(subagents ? { subagents: {} } : {}), elicitation: { form: {} } });
  const rootId = f.root.sessionId;
  const params = (sessionId: string) => ({ sessionId, cwd: f.cwd, mcpServers: [] });
  const daemon = () => f.clients[0]!;
  const announcements = (session: string) => f.updates.flatMap(({ sessionId: parent, update }, index) =>
    update.sessionUpdate === 'subagent_update' && update.sessionId === session ? [{ parent, update, index }] : []);
  const state = (session: string) => announcements(session).flatMap(({ update }) => update.state ? [update.state] : []).at(-1);
  const updatesFor = (session: string) => f.updates.flatMap(({ sessionId, update }) => sessionId === session ? [update] : []);
  const running = (session: string) => wait(() => {
    expect(state(session)).toMatchObject({ state: 'running' });
    expect(daemon().readAttachment(session)?.state.status).toBe('live');
  });
  const approval = (session: string, toolCallId: string) => f.broker.request({ kind: 'tool_approval', toolCallId,
    toolName: 'bash', summary: 'Needs permission', options: [{ id: 'reject-once', title: 'Reject' }, { id: 'allow-once', title: 'Allow once' }] },
    { kind: 'session', session, root: rootId });
  async function spawn(parent: string, description: string, input = description) {
    const result = await f.registry.executionHost(parent).spawnSession({ prompt: input, description, label: 'general', notifyOnCompletion: false });
    if (!result.ok) throw new Error(result.error.message);
    return result.value.sessionId;
  }
  return { ...f, sessions, rootId, params, daemon, announcements, state, updatesFor, running, approval, spawn,
    load: () => sessions.loadSession(params(rootId), f.editor) };
}

describe('ACP subagent sessions', () => {
  it('announces ancestors after load and routes each child transcript through its immediate parent', async () => {
    const stream = hold();
    const f = await fixture({ onStream: () => stream.promise });
    const child = await f.spawn(f.rootId, 'Review the code', 'Read the diff');
    const grandchild = await f.spawn(child, 'Review the tests', 'Check the fixtures');

    await f.load();
    expect(f.announcements(child)).toEqual([]);
    expect(f.announcements(grandchild)).toEqual([]);
    await f.running(child);
    await f.running(grandchild);

    for (const [id, parent, description, delegated] of [
      [child, f.rootId, 'Review the code', 'Read the diff'],
      [grandchild, child, 'Review the tests', 'Check the fixtures'],
    ] as const) {
      const announced = f.announcements(id)[0]!;
      expect(announced.parent).toBe(parent);
      expect(announced.update).toMatchObject({ title: 'general', description });
      expect(f.announcements(id).map(({ update }) => update.capabilities)).toContainEqual({ cancel: {} });
      await wait(() => expect(f.updatesFor(id)).toContainEqual(expect.objectContaining({ sessionUpdate: 'session_message',
        senderSessionId: parent, content: [text(delegated)] })));
      expect(f.updates.findIndex(({ sessionId }) => sessionId === id)).toBeGreaterThan(announced.index);
    }
    expect(f.announcements(grandchild)[0]!.index).toBeGreaterThan(f.announcements(child)[0]!.index);

    stream.resolve();
    for (const [id, parent] of [[child, f.rootId], [grandchild, child]] as const) {
      await wait(() => {
        expect(f.state(id)).toMatchObject({ state: 'idle', stopReason: 'end_turn' });
        expect(f.daemon().readAttachment(id)).toBeUndefined();
        expect(f.updatesFor(id)).toContainEqual(expect.objectContaining({ sessionUpdate: 'agent_message_chunk', content: text('done') }));
      });
      const updates = f.updatesFor(id);
      expect(updates.findIndex(update => update.sessionUpdate === 'session_message'))
        .toBeLessThan(updates.findIndex(update => update.sessionUpdate === 'agent_message_chunk'));
      expect(updates.map(update => update.sessionUpdate)).not.toContain('user_message_chunk');
      expect(updates.map(update => update.sessionUpdate)).not.toContain('available_commands_update');
      expect(new Set(f.announcements(id).map(item => item.parent))).toEqual(new Set([parent]));
      const config = updates.find(update => update.sessionUpdate === 'config_option_update');
      const model = config?.configOptions.find(option => option.id === 'model');
      if (model?.type !== 'select') throw new Error('Missing child model select option');
      expect(model.currentValue).toBe('offline/fixture');
      expect(model.options.flatMap(option => 'value' in option ? [option.value] : option.options.map(value => value.value)))
        .toEqual([model.currentValue]);
    }
    expect(f.updatesFor(f.rootId).map(update => update.sessionUpdate)).not.toContain('agent_message_chunk');
  });

  it('replays a child that finishes before discovery without exposing older finished children', async () => {
    const catalog = hold();
    const f = await fixture();
    const older = await f.spawn(f.rootId, 'Already finished');
    const host = f.registry.executionHost(f.rootId);
    await wait(() => {
      const row = host.getExecution(older);
      expect(row?.status).toBe('completed');
      expect(Date.now()).toBeGreaterThan(Date.parse(row!.completedAt!));
    });

    await f.sessions.listSessions({ cwd: f.cwd });
    const daemon = f.daemon();
    const attach = vi.spyOn(daemon, 'attach');
    const request = daemon.request.bind(daemon);
    const listEntered = vi.fn();
    vi.spyOn(daemon, 'request').mockImplementation(async (...args) => {
      if (args[0] === 'executions.list') { listEntered(); await catalog.promise; }
      return request(...args);
    });
    await f.load();
    const quick = await f.spawn(f.rootId, 'Quick child', 'Finish before discovery');
    await wait(() => {
      expect(listEntered).toHaveBeenCalled();
      expect(host.getExecution(quick)?.status).toBe('completed');
    });
    expect(f.announcements(quick)).toEqual([]);
    catalog.resolve();

    await wait(() => {
      expect(f.state(quick)).toMatchObject({ state: 'idle', stopReason: 'end_turn' });
      expect(f.updatesFor(quick)).toEqual(expect.arrayContaining([
        expect.objectContaining({ sessionUpdate: 'session_message', senderSessionId: f.rootId, content: [text('Finish before discovery')] }),
        expect.objectContaining({ sessionUpdate: 'agent_message_chunk', content: text('done') }),
      ]));
      expect(daemon.readAttachment(quick)).toBeUndefined();
    });
    expect(attach.mock.calls.map(([session]) => session)).toContain(quick);
    expect(attach.mock.calls.map(([session]) => session)).not.toContain(older);
    expect(f.announcements(older)).toEqual([]);
    expect(f.updatesFor(older)).toEqual([]);
    expect(f.updates.findIndex(({ sessionId }) => sessionId === quick)).toBeGreaterThan(f.announcements(quick)[0]!.index);
  });

  it('reports a failed child with an error and detaches it', async () => {
    const stream = hold();
    const f = await fixture({ onStream: () => stream.promise, respond: () => [text('   ')] });
    await f.load();
    const child = await f.spawn(f.rootId, 'Empty result');
    await f.running(child);
    stream.resolve();

    await wait(() => {
      expect(f.registry.executionHost(f.rootId).getExecution(child)?.status).toBe('failed');
      expect(f.state(child)).toMatchObject({ state: 'idle', stopReason: 'error', error: {
        code: expect.any(Number), message: expect.stringMatching(/without (?:an assistant response|a final result)/u),
      } });
      expect(f.daemon().readAttachment(child)).toBeUndefined();
    });
    expect(f.daemon().readAttachment(f.rootId)?.state.status).toBe('live');
  });

  it('routes approval and elicitation to a child, reports requires_action, and inherits auto mode', async () => {
    const stream = hold();
    const reply = hold();
    const f = await fixture({ onStream: () => stream.promise });
    const child = await f.spawn(f.rootId, 'Approval child');
    const request = vi.mocked(f.editor.request);
    let announcedAtRequest = false;
    request.mockImplementationOnce(async () => {
      announcedAtRequest = f.announcements(child).length > 0;
      await reply.promise;
      return { outcome: { outcome: 'selected', optionId: 'allow-once' } } as never;
    });
    // The daemon asks for a subagent's approval only under strict approvals, which the editor's attachment turns on.
    await f.load();
    const approval = f.approval(child, 'first-tool');
    await wait(() => {
      expect(request).toHaveBeenCalledWith(methods.client.session.requestPermission,
        expect.objectContaining({ sessionId: child, toolCall: expect.objectContaining({ title: 'bash' }) }), expect.anything());
      expect(f.state(child)).toMatchObject({ state: 'requires_action' });
    });
    expect(announcedAtRequest).toBe(true);
    reply.resolve();
    await expect(approval).resolves.toEqual(allow);
    await f.running(child);

    request.mockResolvedValueOnce({ action: 'accept', content: { value: 'chosen' } } as never);
    const answer = f.broker.request({ kind: 'input', title: 'Name' }, { kind: 'session', session: child, root: f.rootId });
    await wait(() => expect(request).toHaveBeenLastCalledWith(methods.client.elicitation.create,
      expect.objectContaining({ sessionId: child, mode: 'form', message: 'Name' }), expect.anything()));
    await expect(answer).resolves.toEqual({ state: 'answered', answer: { kind: 'input', text: 'chosen' } });

    await f.sessions.setMode({ sessionId: f.rootId, modeId: 'auto' });
    const automatic = f.approval(child, 'auto-tool');
    await wait(() => expect(f.broker.pending()).toEqual([]));
    await expect(automatic).resolves.toEqual(allow);
    expect(request).toHaveBeenCalledTimes(2);
    expect(f.store.session(f.rootId).policy.effective).toBe('acp-strict');
  });

  it('cancels the targeted child while its parent and sibling keep running', async () => {
    const rootStream = hold();
    const childStream = hold();
    const siblingStream = hold();
    const onStream = vi.fn(() => siblingStream.promise)
      .mockImplementationOnce(() => rootStream.promise).mockImplementationOnce(() => childStream.promise);
    const f = await fixture({ onStream });
    await f.load();
    const parentPrompt = f.sessions.prompt(prompt(f.rootId, 'Keep working'), f.editor);
    void parentPrompt.catch(() => {});
    await wait(() => expect(onStream).toHaveBeenCalledTimes(1));
    const child = await f.spawn(f.rootId, 'Cancel this child');
    await wait(() => expect(onStream).toHaveBeenCalledTimes(2));
    const sibling = await f.spawn(f.rootId, 'Keep this child');
    await wait(() => expect(onStream).toHaveBeenCalledTimes(3));
    await f.running(child);
    await f.running(sibling);

    const childSession = f.registry.binding(child)!.runtime.session;
    const abort = childSession.abort.bind(childSession);
    const abortChild = vi.spyOn(childSession, 'abort').mockImplementationOnce(() => {
      const aborted = abort();
      childStream.resolve();
      return aborted;
    });
    await f.sessions.cancel(child);
    expect(abortChild).toHaveBeenCalled();
    await wait(() => {
      expect(f.state(child)).toMatchObject({ state: 'idle', stopReason: 'cancelled' });
      expect(f.daemon().readAttachment(child)).toBeUndefined();
    });
    expect(f.store.session(f.rootId).run.state).toBe('running');
    expect(f.store.session(sibling).run.state).toBe('running');
    expect(f.state(sibling)).toMatchObject({ state: 'running' });
    rootStream.resolve();
    siblingStream.resolve();
    await expect(parentPrompt).resolves.toEqual({ stopReason: 'end_turn' });
    await wait(() => expect(f.state(sibling)).toMatchObject({ state: 'idle', stopReason: 'end_turn' }));
  });

  it('resumes the same child after daemon steering without replaying its first delegation', async () => {
    let stream = hold();
    let answer = 'First result';
    const f = await fixture({ onStream: () => stream.promise, respond: () => [text(answer)] });
    await f.load();
    const child = await f.spawn(f.rootId, 'Review', 'First assignment');
    await f.running(child);
    stream.resolve();
    await wait(() => {
      expect(f.state(child)).toMatchObject({ state: 'idle', stopReason: 'end_turn' });
      expect(f.daemon().readAttachment(child)).toBeUndefined();
    });

    const host = f.registry.executionHost(f.rootId);
    await host.settle();
    stream = hold();
    answer = 'Second result';
    await expect(host.steer(child, 'Continue the review')).resolves.toMatchObject({ ok: true, value: { sessionId: child } });
    await f.running(child);
    stream.resolve();
    await wait(() => {
      expect(f.state(child)).toMatchObject({ state: 'idle', stopReason: 'end_turn' });
      expect(f.updatesFor(child)).toContainEqual(expect.objectContaining({ sessionUpdate: 'agent_message_chunk', content: text('Second result') }));
      expect(f.daemon().readAttachment(child)).toBeUndefined();
    });
    const firstDelegation = f.updatesFor(child).filter(update => update.sessionUpdate === 'session_message'
      && update.content?.some(part => part.type === 'text' && part.text === 'First assignment'));
    expect(firstDelegation).toHaveLength(1);
    expect(f.updatesFor(child)).toContainEqual(expect.objectContaining({ sessionUpdate: 'session_message', senderSessionId: f.rootId,
      recipientSessionId: child, content: [text('Continue the review')] }));
    expect(host.listExecutions().map(row => row.sessionId)).toEqual([child]);
  });

  it('clears confirmed activity on daemon connection loss and recovers without replaying messages', async () => {
    const stream = hold();
    const f = await fixture({ onStream: () => stream.promise });
    await f.load();
    const child = await f.spawn(f.rootId, 'Survive a lost connection');
    await f.running(child);
    await wait(() => expect(f.updatesFor(child).filter(update => update.sessionUpdate === 'session_message')).toHaveLength(1));

    f.server.close();
    await wait(() => expect(f.state(child)).toEqual({ state: 'unknown' }));
    expect(f.announcements(child).at(-1)?.update).not.toHaveProperty('capabilities');
    await f.restartServer();
    await f.running(child);
    stream.resolve();

    await wait(() => expect(f.state(child)).toMatchObject({ state: 'idle', stopReason: 'end_turn' }));
    expect(f.updatesFor(child).filter(update => update.sessionUpdate === 'session_message')).toHaveLength(1);
    expect(f.updatesFor(child).filter(update => update.sessionUpdate === 'agent_message_chunk')).toHaveLength(1);
  });

  it('links the Agent tool result only after the referenced child is announced', async () => {
    const catalog = hold();
    let child: string;
    const f = await fixture({
      extension(pi) {
        pi.registerTool({ name: 'Agent', label: 'Agent', description: 'Delegate work', parameters: Type.Object({}),
          async execute() {
            child = await f.spawn(f.rootId, 'Review the code');
            return { content: [text('Started a child')], details: { agentId: child } };
          } });
      },
      respond(context) {
        const last = context.messages.at(-1);
        return last?.role === 'user' && (typeof last.content === 'string' ? last.content === 'Delegate'
          : last.content.some(part => part.type === 'text' && part.text === 'Delegate'))
          ? [{ type: 'toolCall', id: 'delegate', name: 'Agent', arguments: {} }] : [text('done')];
      },
    });
    await f.sessions.listSessions({ cwd: f.cwd });
    const daemon = f.daemon();
    const request = daemon.request.bind(daemon);
    vi.spyOn(daemon, 'request').mockImplementation(async (...args) => {
      if (args[0] === 'executions.list') await catalog.promise;
      return request(...args);
    });
    await f.load();
    const delegation = f.sessions.prompt(prompt(f.rootId, 'Delegate'), f.editor);
    await wait(() => expect(f.updatesFor(f.rootId)).toContainEqual(expect.objectContaining({ sessionUpdate: 'tool_call_update',
      toolCallId: 'delegate', status: 'completed', content: [{ type: 'content', content: text('Started a child') }] })));
    expect(f.announcements(child!)).toEqual([]);
    catalog.resolve();

    let reference = -1;
    await wait(() => {
      reference = f.updates.findIndex(({ sessionId, update }) => sessionId === f.rootId && update.sessionUpdate === 'tool_call_update'
        && update.toolCallId === 'delegate' && update.content?.some(item => item.type === 'session' && item.sessionId === child));
      expect(reference).toBeGreaterThan(-1);
    });
    expect(reference).toBeGreaterThan(f.announcements(child!)[0]!.index);
    await expect(delegation).resolves.toEqual({ stopReason: 'end_turn' });
  });

  it('rejects all client requests except cancel for an exposed child', async () => {
    const stream = hold();
    const f = await fixture({ onStream: () => stream.promise });
    await f.load();
    const child = await f.spawn(f.rootId, 'Owned by the parent');
    await f.running(child);
    const params = f.params(child);
    const rejected = [
      ['prompt', () => f.sessions.prompt(prompt(child, 'Unauthorized input'), f.editor)],
      ['load', () => f.sessions.loadSession(params, f.editor)],
      ['resume', () => f.sessions.resumeSession(params, f.editor)],
      ['fork', () => f.sessions.forkSession(params, f.editor)],
      ['set_title', () => f.sessions.setTitle({ sessionId: child, title: 'Unauthorized title' })],
      ['set_mode', () => f.sessions.setMode({ sessionId: child, modeId: 'auto' })],
      ['set_config_option', () => f.sessions.setConfigOption({ sessionId: child, configId: 'model', value: 'offline/fixture' })],
      ['close', () => f.sessions.closeSession({ sessionId: child })],
      ['delete', () => f.sessions.deleteSession(child)],
    ] as const;
    for (const [method, request] of rejected) await expect(request(), method).rejects.toMatchObject({ code: -32602 });
    expect(f.daemon().readAttachment(child)?.state.status).toBe('live');
    stream.resolve();
    await wait(() => {
      expect(f.state(child)).toMatchObject({ state: 'idle', stopReason: 'end_turn' });
      expect(f.daemon().readAttachment(child)).toBeUndefined();
    });
    await expect(f.sessions.loadSession(params, f.editor)).rejects.toMatchObject({ code: -32602 });
  });

  it('keeps processing siblings when one child attachment fails', async () => {
    const stream = hold();
    const f = await fixture({ onStream: () => stream.promise });
    const broken = await f.spawn(f.rootId, 'Cannot attach');
    await wait(() => expect(f.store.session(broken).run.state).toBe('running'));
    const sibling = await f.spawn(f.rootId, 'Can attach');
    await f.sessions.listSessions({ cwd: f.cwd });
    const daemon = f.daemon();
    const attach = daemon.attach.bind(daemon);
    const attachFailed = vi.fn();
    vi.spyOn(daemon, 'attach').mockImplementation(async (session, options) => {
      if (session === broken) { attachFailed(); throw new Error('Fixture refuses this attachment'); }
      return attach(session, options);
    });
    await f.load();
    await wait(() => expect(attachFailed).toHaveBeenCalled());
    await f.running(sibling);
    expect(daemon.readAttachment(broken)).toBeUndefined();
    stream.resolve();
    await wait(() => {
      expect(f.state(sibling)).toMatchObject({ state: 'idle', stopReason: 'end_turn' });
      expect(f.updatesFor(sibling)).toContainEqual(expect.objectContaining({ sessionUpdate: 'agent_message_chunk', content: text('done') }));
      expect(daemon.readAttachment(sibling)).toBeUndefined();
    });
  });

  it('keeps the legacy parent approval and emits no child updates without subagent support', async () => {
    const stream = hold();
    const f = await fixture({ onStream: () => stream.promise }, false);
    await f.load();
    const child = await f.spawn(f.rootId, 'Legacy child');
    const answer = f.approval(child, 'legacy-tool');
    await wait(() => expect(f.editor.request).toHaveBeenCalledWith(methods.client.session.requestPermission,
      expect.objectContaining({ sessionId: f.rootId, toolCall: expect.objectContaining({ title: 'Subagent: bash' }) }), expect.anything()));
    await expect(answer).resolves.toEqual(allow);
    stream.resolve();
    await wait(() => expect(f.daemon().readAttachment(child)).toBeUndefined());
    expect(f.updatesFor(child)).toEqual([]);
    expect(f.updates.map(({ update }) => update.sessionUpdate)).not.toContain('subagent_update');
    expect(f.updates.map(({ update }) => update.sessionUpdate)).not.toContain('session_message');
    expect(f.updates.map(({ update }) => update.sessionUpdate)).not.toContain('session_message_chunk');
  });

  it.each(['close', 'dispose'] as const)('detaches the root and its nested children on %s', async operation => {
    const stream = hold();
    const f = await fixture({ onStream: () => stream.promise });
    await f.load();
    const child = await f.spawn(f.rootId, 'First child');
    const grandchild = await f.spawn(child, 'Nested child');
    await f.running(child);
    await f.running(grandchild);
    const attached = () => [f.rootId, child, grandchild].map(id => f.registry.attachmentCount(id));
    expect(attached()).toEqual([1, 1, 1]);

    if (operation === 'close') await f.sessions.closeSession({ sessionId: f.rootId });
    else await f.sessions.dispose();
    await wait(() => expect(attached()).toEqual([0, 0, 0]));
  });
});

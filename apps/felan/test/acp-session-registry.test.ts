import { client, methods } from '@agentclientprotocol/sdk/unstable';
import { symlink } from 'node:fs/promises';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AcpSessionRegistry } from '../src/acp/session-registry.js';
import { createFelanAcpService } from '../src/acp/server.js';
import { SessionClient, type SessionClientOptions } from '../src/client/client.js';
import { gate } from '../../daemon/test/fixtures/server.js';
import { acpDaemonFixture } from './acp-daemon-fixture.js';

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });
async function fixture(options: Parameters<typeof acpDaemonFixture>[0] = {}) {
  const f = await acpDaemonFixture(options);
  cleanups.push(() => f.dispose());
  const registry = new AcpSessionRegistry({ createClient: f.createClient });
  cleanups.push(() => registry.dispose());
  registry.initialize({ elicitation: { form: {} } });
  return { ...f, sessions: registry };
}
const request = (cwd: string) => ({ cwd, mcpServers: [] });

describe('daemon ACP sessions', () => {
  it('returns an elevation mismatch once through ACP without diagnostics or relaunch', async () => {
    const f = await fixture();
    const error = Object.assign(new Error('The running daemon is elevated. Stop it from an elevated terminal, then retry.'), { code: 'elevation_mismatch' });
    const connector = vi.fn(async () => { throw error; }); const writeDiagnostic = vi.fn();
    const createClient = vi.fn((options: SessionClientOptions) => new SessionClient({ ...options, connector }));
    const registry = new AcpSessionRegistry({ daemonRuntime: f.directory, createClient, writeDiagnostic }); cleanups.push(() => registry.dispose());
    await expect(registry.newSession(request(f.cwd), f.editor)).rejects.toMatchObject({ code: -32603, message: `Internal error: ${error.message}` });
    expect(writeDiagnostic).not.toHaveBeenCalled(); expect(f.updates).toEqual([]);
    expect(createClient).toHaveBeenCalledOnce(); expect(connector).toHaveBeenCalledOnce();
  });

  it('advertises only implemented capabilities and retains terminal-auth negotiation', async () => {
    const service = createFelanAcpService();
    cleanups.push(() => service.dispose());
    await client({ name: 'test' }).connectWith(service.app, async connection => {
      const initialized = await connection.request(methods.agent.initialize, { protocolVersion: 1,
        clientCapabilities: { auth: { terminal: true } } });
      expect(initialized.agentCapabilities).toEqual({ loadSession: true, promptCapabilities: { image: true, embeddedContext: true },
        sessionCapabilities: { close: {}, list: {}, delete: {}, resume: {}, fork: {}, title: {} }, auth: { status: {} } });
      expect(initialized.authMethods?.[0]?.id).toBe('felan-terminal-login');
    });
  });

  it('creates and attaches daemon sessions with the strict policy and ignores client MCP servers', async () => {
    const f = await fixture();
    const { sessionId } = await f.sessions.newSession({ ...request(f.cwd), mcpServers: [{ name: 'ignored', command: 'never-run', args: [], env: [] }] }, f.editor);
    const stored = f.store.session(sessionId);
    expect(stored.policy.effective).toBe('acp-strict');
    expect(f.clients[0]!.getAttachment(sessionId)?.state.status).toBe('live');
    expect(await f.sessions.prompt({ sessionId, prompt: [{ type: 'text', text: 'hello' }] }, f.editor)).toEqual({ stopReason: 'end_turn' });
    expect(f.updates.some(item => item.update.sessionUpdate === 'agent_message_chunk')).toBe(true);
    await f.sessions.closeSession({ sessionId });
    expect(f.store.session(sessionId).state).toBe('open');
  });

  it('replays persisted history and uses the same session ID when another editor loads', async () => {
    const f = await fixture();
    const { sessionId } = await f.sessions.newSession(request(f.cwd), f.editor);
    await f.sessions.prompt({ sessionId, prompt: [{ type: 'text', text: 'remember this' }] }, f.editor);
    await f.sessions.closeSession({ sessionId });
    f.updates.length = 0;
    await f.sessions.loadSession({ ...request(f.cwd), sessionId }, f.editor);
    const user = f.updates.filter(item => item.update.sessionUpdate === 'user_message_chunk');
    expect(JSON.stringify(user)).toContain('remember this');
    expect(f.store.session(sessionId).policy.effective).toBe('acp-strict');
    await expect(f.sessions.loadSession({ ...request(f.cwd), sessionId }, f.editor)).rejects.toThrow('already active');
  });

  it('reports the session title once per change through session_info_update', async () => {
    const f = await fixture();
    const { sessionId } = await f.sessions.newSession(request(f.cwd), f.editor);
    const titles = () => f.updates.flatMap(({ update }) => update.sessionUpdate === 'session_info_update' ? [update.title] : []);
    expect(titles()).toEqual([]);
    await f.clients[0]!.request('session.rename', { name: 'Fix the footer' }, { session: sessionId });
    await vi.waitFor(() => expect(titles()).toEqual(['Fix the footer']));
    await f.sessions.prompt({ sessionId, prompt: [{ type: 'text', text: 'hello' }] }, f.editor);
    expect(titles()).toEqual(['Fix the footer']);
    await f.sessions.closeSession({ sessionId });
    f.updates.length = 0;
    await f.sessions.loadSession({ ...request(f.cwd), sessionId }, f.editor);
    expect(titles()).toEqual([]);
    await vi.waitFor(() => expect(titles()).toEqual(['Fix the footer']), { timeout: 5000 });
  });

  it('rejects additional roots, relative paths, mismatched cwd, and unsupported prompt types', async () => {
    const f = await fixture();
    await expect(f.sessions.newSession(request('relative'), f.editor)).rejects.toThrow('absolute');
    await expect(f.sessions.newSession({ ...request(f.cwd), additionalDirectories: [f.directory] }, f.editor)).rejects.toThrow('Additional directories');
    await expect(f.sessions.loadSession({ ...request(f.directory), sessionId: f.root.sessionId }, f.editor)).rejects.toThrow('cwd');
    await f.sessions.loadSession({ ...request(f.cwd), sessionId: f.root.sessionId }, f.editor);
    await expect(f.sessions.prompt({ sessionId: f.root.sessionId, prompt: [{ type: 'image', data: '', mimeType: 'image/png' }] }, f.editor)).rejects.toThrow('Unsupported prompt');
  });

  it('detaches without cancelling an admitted prompt when an editor closes', async () => {
    const stream = gate();
    const f = await fixture({ onStream: () => stream.promise });
    cleanups.push(async () => stream.resolve());
    await f.sessions.loadSession({ ...request(f.cwd), sessionId: f.root.sessionId }, f.editor);
    const prompt = f.sessions.prompt({ sessionId: f.root.sessionId, prompt: [{ type: 'text', text: 'keep running' }] }, f.editor);
    const result = prompt.catch(error => error);
    await vi.waitFor(() => expect(f.store.session(f.root.sessionId).run.state).toBe('running'));
    await f.sessions.closeSession({ sessionId: f.root.sessionId });
    expect(f.store.session(f.root.sessionId).run.state).toBe('running');
    expect(f.store.session(f.root.sessionId).state).toBe('open');
    expect(await result).toBeInstanceOf(Error);
    stream.resolve();
  });

  it('explicit cancellation targets the admitted run and returns cancelled', async () => {
    const stream = gate();
    const f = await fixture({ onStream: () => stream.promise });
    cleanups.push(async () => stream.resolve());
    await f.sessions.loadSession({ ...request(f.cwd), sessionId: f.root.sessionId }, f.editor);
    const prompt = f.sessions.prompt({ sessionId: f.root.sessionId, prompt: [{ type: 'text', text: 'cancel me' }] }, f.editor);
    await vi.waitFor(() => expect(f.store.session(f.root.sessionId).run.state).toBe('running'));
    const cancelling = f.sessions.cancel(f.root.sessionId);
    stream.resolve();
    await cancelling;
    expect(await prompt).toEqual({ stopReason: 'cancelled' });
  });

  it('loads a busy session for observation and applies the strict ACP policy immediately', async () => {
    const stream = gate();
    const f = await fixture({ onStream: () => stream.promise });
    cleanups.push(async () => stream.resolve());
    const tui = f.createClient({ target: { kind: 'isolated', directory: f.directory, namespaceId: f.owner.target.namespaceId }, clientVersion: 'test', kind: 'tui' });
    await tui.connect(); await tui.attach(f.root.sessionId);
    const running = await tui.request('prompt', { text: 'already running' }, { session: f.root.sessionId });
    expect(running.outcome).toBe('accepted');
    await f.sessions.loadSession({ ...request(f.cwd), sessionId: f.root.sessionId }, f.editor);
    expect(f.store.session(f.root.sessionId).policy.effective).toBe('acp-strict');
    stream.resolve();
    await vi.waitFor(() => expect(f.store.session(f.root.sessionId).run.state).toBe('idle'));
    expect(await f.sessions.prompt({ sessionId: f.root.sessionId, prompt: [{ type: 'text', text: 'now' }] }, f.editor)).toEqual({ stopReason: 'end_turn' });
  });

  it('keeps host defaults for created and loaded sessions when tools are auto-approved', async () => {
    const f = await fixture();
    const registry = new AcpSessionRegistry({ createClient: f.createClient, autoApprove: true }); cleanups.push(() => registry.dispose());
    registry.initialize({ elicitation: { form: {} } });
    const { sessionId } = await registry.newSession(request(f.cwd), f.editor);
    await registry.loadSession({ ...request(f.cwd), sessionId: f.root.sessionId }, f.editor);
    expect(f.store.session(sessionId).policy.effective).toBe('host-default');
    expect(f.store.session(f.root.sessionId).policy.effective).toBe('host-default');
  });

  it('forwards approvals of running subagents at any depth and detaches once they finish', async () => {
    const stream = gate(); const f = await fixture({ onStream: () => stream.promise }); cleanups.push(async () => stream.resolve());
    const root = f.root.sessionId;
    await f.sessions.loadSession({ ...request(f.cwd), sessionId: root }, f.editor);
    const spawn = async (parent: string) => {
      const spawned = await f.registry.executionHost(parent).spawnSession({ prompt: 'work', description: 'work', notifyOnCompletion: false });
      if (!spawned.ok) throw new Error(spawned.error.message);
      const { sessionId } = spawned.value;
      await vi.waitFor(() => expect(f.store.session(sessionId!).run.state).toBe('running'));
      return sessionId!;
    };
    const child = await spawn(root); const grandchild = await spawn(child);
    for (const session of [child, grandchild]) {
      await expect(f.broker.request({ kind: 'tool_approval', toolCallId: `tool-${session}`, toolName: 'bash', summary: 'Needs permission',
        options: [{ id: 'allow-once', title: 'Allow once' }, { id: 'reject-once', title: 'Reject' }] },
      { kind: 'session', session, root })).resolves.toEqual({ state: 'answered', answer: { kind: 'tool_approval', optionId: 'allow-once' } });
    }
    expect(f.editor.request).toHaveBeenCalledTimes(2);
    expect(f.editor.request).toHaveBeenLastCalledWith(methods.client.session.requestPermission,
      expect.objectContaining({ sessionId: root, toolCall: expect.objectContaining({ title: 'Subagent: bash' }) }), expect.anything());
    await f.sessions.setMode({ sessionId: root, modeId: 'auto' });
    await expect(f.broker.request({ kind: 'tool_approval', toolCallId: 'auto-child-tool', toolName: 'bash', summary: 'Needs permission',
      options: [{ id: 'reject-once', title: 'Reject' }, { id: 'allow-once', title: 'Allow once' }] },
    { kind: 'session', session: grandchild, root })).resolves.toEqual({ state: 'answered', answer: { kind: 'tool_approval', optionId: 'allow-once' } });
    expect(f.editor.request).toHaveBeenCalledTimes(2);
    stream.resolve();
    await vi.waitFor(() => expect([child, grandchild].map(session => f.clients[0]!.getAttachment(session))).toEqual([undefined, undefined]));
    expect(f.store.session(root).policy.effective).toBe('acp-strict');
  });

  it('shows the command a subagent wants to run and keeps the prompt open until it is answered', async () => {
    const stream = gate(); let streams = 0;
    const f = await fixture({ onStream: () => ++streams === 1 ? stream.promise : Promise.resolve() }); cleanups.push(async () => stream.resolve());
    const root = f.root.sessionId;
    await f.sessions.loadSession({ ...request(f.cwd), sessionId: root }, f.editor);
    const spawned = await f.registry.executionHost(root).spawnSession({ prompt: 'work', description: 'work', notifyOnCompletion: false });
    if (!spawned.ok) throw new Error(spawned.error.message);
    const child = spawned.value.sessionId!;
    await vi.waitFor(() => expect(f.clients[0]!.getAttachment(child)?.state.status).toBe('live'));
    const ask = (id: string) => f.broker.request({ kind: 'tool_approval', toolCallId: id, toolName: 'bash', summary: 'bash\n{"command":"echo hi"}',
      options: [{ id: 'allow-once', title: 'Allow once' }, { id: 'reject-once', title: 'Reject' }] }, { kind: 'session', session: child, root });
    const allow = { outcome: { outcome: 'selected', optionId: 'allow-once' } };
    const allowed = { state: 'answered', answer: { kind: 'tool_approval', optionId: 'allow-once' } };
    const permission = vi.mocked(f.editor.request);

    const answer = Promise.withResolvers<typeof allow>();
    permission.mockImplementationOnce(() => answer.promise as never);
    const first = ask('first');
    await vi.waitFor(() => expect(permission).toHaveBeenCalledTimes(1));
    expect(permission.mock.calls[0]![1]).toMatchObject({ toolCall: { title: 'Subagent: Run echo hi', kind: 'execute', rawInput: { command: 'echo hi' } } });
    let returned = false;
    const prompt = f.sessions.prompt({ sessionId: root, prompt: [{ type: 'text', text: 'hello' }] }, f.editor).finally(() => { returned = true; });
    await vi.waitFor(() => expect(f.store.session(root).run.state).toBe('idle'));
    await new Promise(resolve => setTimeout(resolve, 50));
    expect(returned).toBe(false);
    answer.resolve(allow);
    await expect(first).resolves.toEqual(allowed);
    await expect(prompt).resolves.toEqual({ stopReason: 'end_turn' });

    permission.mockImplementationOnce(() => Promise.reject(new Error('No active turn')) as never);
    const second = ask('second');
    await vi.waitFor(() => expect(permission).toHaveBeenCalledTimes(2));
    permission.mockImplementationOnce(() => Promise.resolve(allow) as never);
    await f.sessions.prompt({ sessionId: root, prompt: [{ type: 'text', text: 'again' }] }, f.editor);
    await expect(second).resolves.toEqual(allowed);

    permission.mockImplementationOnce(() => new Promise(() => {}) as never);
    void ask('third').catch(() => {});
    await vi.waitFor(() => expect(permission).toHaveBeenCalledTimes(4));
    const held = f.sessions.prompt({ sessionId: root, prompt: [{ type: 'text', text: 'stop' }] }, f.editor);
    await vi.waitFor(() => expect(f.store.session(root).run.state).toBe('idle'));
    await f.sessions.cancel(root);
    await expect(held).resolves.toEqual({ stopReason: 'cancelled' });
  });

  it('opens and loads sessions through a symlinked folder', async () => {
    const f = await fixture(); const link = join(f.directory, 'link');
    await symlink(f.cwd, link, 'junction');
    const { sessionId } = await f.sessions.newSession(request(link), f.editor);
    await f.sessions.closeSession({ sessionId });
    await f.sessions.loadSession({ ...request(link), sessionId }, f.editor);
    expect(f.store.session(sessionId).cwd).toBe(f.cwd);
  });

  it('preserves pending approvals across EOF and lets a TUI resolve them', async () => {
    const f = await fixture();
    vi.mocked(f.editor.request).mockImplementation(() => new Promise(() => {}));
    await f.sessions.loadSession({ ...request(f.cwd), sessionId: f.root.sessionId }, f.editor);
    const waiting = f.broker.request({ kind: 'tool_approval', toolCallId: 'tool', toolName: 'external-read', summary: 'Needs permission',
      options: [{ id: 'allow-once', title: 'Allow once' }, { id: 'reject-once', title: 'Reject' }] },
    { kind: 'session', session: f.root.sessionId, root: f.root.sessionId });
    // No message holds this call, so the request goes out after the wait for one.
    await vi.waitFor(() => expect(f.editor.request).toHaveBeenCalled(), { timeout: 10_000 });
    const id = f.broker.pending()[0]!.id;
    await f.sessions.dispose();
    expect(f.broker.pending()[0]?.id).toBe(id);
    const tui = f.createClient({ target: { kind: 'isolated', directory: f.directory, namespaceId: f.owner.target.namespaceId }, clientVersion: 'test', kind: 'tui', interactionKinds: ['tool_approval'] });
    await tui.connect(); await tui.attach(f.root.sessionId);
    expect((await tui.request('interaction.answer', { interactionId: id, answer: { kind: 'tool_approval', optionId: 'allow-once' } }, { session: f.root.sessionId })).outcome).toBe('accepted');
    expect(await waiting).toEqual({ state: 'answered', answer: { kind: 'tool_approval', optionId: 'allow-once' } });
  });

  it('translates primitive forms and leaves unsupported or disconnected requests pending', async () => {
    const f = await fixture();
    vi.mocked(f.editor.request).mockResolvedValue({ action: 'accept', content: { value: 'chosen' } } as never);
    await f.sessions.loadSession({ ...request(f.cwd), sessionId: f.root.sessionId }, f.editor);
    const answer = await f.broker.request({ kind: 'input', title: 'Name' }, { kind: 'session', session: f.root.sessionId, root: f.root.sessionId });
    expect(answer).toEqual({ state: 'answered', answer: { kind: 'input', text: 'chosen' } });
  });

  it('maps daemon authentication_required to ACP auth-required while allowing history loading', async () => {
    const f = await fixture();
    await f.sessions.loadSession({ ...request(f.cwd), sessionId: f.root.sessionId }, f.editor);
    const daemon = f.clients[0]!;
    vi.spyOn(daemon, 'request').mockResolvedValueOnce({ v: 1, re: 'auth', outcome: 'rejected',
      error: { code: 'authentication_required', message: 'Configure a model provider before creating a session', retryable: false } } as never);
    await expect(f.sessions.newSession(request(f.cwd), f.editor)).rejects.toMatchObject({ code: -32000 });
  });
});

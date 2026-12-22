import { client, methods, RequestError, type ClientContext, type ClientCapabilities, type SessionNotification } from '@agentclientprotocol/sdk/unstable';
import { createAssistantMessageEventStream } from '@felan-ai/agent-core';
import { COMPACTION_MESSAGE_TYPE, compactionPresentation } from '@felan-ai/ext-session-compaction/view';
import { randomUUID } from 'node:crypto';
import { afterEach, expect, it, vi } from 'vitest';
import { createRegistryInteractionBroker } from '../../daemon/src/daemon/broker.js';
import { createDaemonExecutionServices } from '../../daemon/src/daemon/execution-services.js';
import type { HostSetup } from '../../daemon/src/daemon/host-services.js';
import type { SessionRuntime } from '../../daemon/src/daemon/session-runtime.js';
import { createTestHostServices, TestHostConfiguration } from '../../daemon/test/fixtures/host-services.js';
import { assistant, offlineModel } from '../../daemon/test/fixtures/registry.js';
import { gate } from '../../daemon/test/fixtures/server.js';
import { createTestSessionRuntime } from '../../daemon/test/fixtures/session-runtime.js';
import { accepted } from '../src/acp/daemon-session.js';
import { createFelanAcpService } from '../src/acp/server.js';
import { acpDaemonFixture } from './acp-daemon-fixture.js';

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });
const session = methods.agent.session;
const wait = (check: () => void) => vi.waitFor(check, { timeout: 5000 });
const missing = { code: RequestError.resourceNotFound('').code };
const invalid = { code: -32602 };
const prompt = (sessionId: string, text: string) => ({ sessionId, prompt: [{ type: 'text' as const, text }] });

async function fixture(options: Parameters<typeof acpDaemonFixture>[0] = {}, autoApprove = false, setup?: HostSetup) {
  const f = await acpDaemonFixture(options, setup);
  const diagnostic = vi.fn();
  const service = createFelanAcpService({ createClient: f.createClient, autoApprove, writeDiagnostic: diagnostic });
  cleanups.push(() => f.dispose(), () => service.dispose());
  const updates: SessionNotification[] = [];
  const editor = client({ name: 'test' }).onNotification(methods.client.session.update, ({ params }) => { updates.push(params); });
  const attach = { cwd: f.cwd, mcpServers: [] };
  async function connect(run: (wire: ClientContext) => Promise<void>, capabilities: ClientCapabilities = {}) {
    return editor.connectWith(service.app, async wire => {
      await wire.request(methods.agent.initialize, { protocolVersion: 1, clientCapabilities: capabilities });
      await run(wire);
    });
  }
  return { ...f, attach, diagnostic, editor, updates, connect };
}

it('orders new and fork responses before live updates, replays only load, and closes and deletes idempotently', async () => {
  const f = await fixture();
  const order = () => f.updates.map(({ sessionId, update }) => `${sessionId}:${update.sessionUpdate}`);
  await f.connect(async wire => {
    const newSession = await wire.request(session.new, f.attach);
    const { sessionId } = newSession;
    expect(newSession).toMatchObject({ modes: { currentModeId: 'ask' }, configOptions: [{ id: 'mode' }, { id: 'model' }] });
    expect(order()).toEqual([]);
    await wait(() => expect(order()).toEqual([`${sessionId}:available_commands_update`]));
    await expect(wire.request(session.prompt, prompt(sessionId, 'persist this history')), 'seed history').resolves.toEqual({ stopReason: 'end_turn' });
    await expect(wire.request(session.setTitle, { sessionId, title: 'Source' }), 'write source title').resolves.toEqual({ title: 'Source' });
    const params = { ...f.attach, sessionId };
    await expect(wire.request(session.close, { sessionId }), 'detach source').resolves.toEqual({});
    await expect(wire.request(session.close, { sessionId }), 'detach a second time').resolves.toEqual({});
    await expect(wire.request(session.close, { sessionId: randomUUID() }), 'detach unknown id').resolves.toEqual({});

    f.updates.length = 0;
    const forking = wire.request(session.fork, params);
    await expect(forking, 'fork from the detached source').resolves.toHaveProperty('sessionId');
    const fork = await forking;
    expect(fork).toMatchObject({ modes: newSession.modes, configOptions: newSession.configOptions });
    expect(fork.sessionId).not.toBe(sessionId);
    expect(order()).toEqual([]);
    await wait(() => expect(order()).toContain(`${fork.sessionId}:available_commands_update`));
    expect(order().filter(event => event.includes('_message_chunk'))).toEqual([]);
    expect(f.clients[0]!.readAttachment(sessionId)).toBeUndefined();

    f.updates.length = 0;
    await expect(wire.request(session.resume, params), 'resume source').resolves.toEqual({ modes: newSession.modes, configOptions: newSession.configOptions });
    await wait(() => expect(order()).toContain(`${sessionId}:available_commands_update`));
    expect(order().filter(event => event.includes('_message_chunk'))).toEqual([]);
    await expect(wire.request(session.close, { sessionId }), 'detach resumed source').resolves.toEqual({});

    f.updates.length = 0;
    await expect(wire.request(session.load, params), 'load source').resolves.toEqual({ modes: newSession.modes, configOptions: newSession.configOptions });
    expect(order()).toEqual([`${sessionId}:user_message_chunk`, `${sessionId}:agent_message_chunk`]);
    await wait(() => expect(order()).toEqual([`${sessionId}:user_message_chunk`, `${sessionId}:agent_message_chunk`,
      `${sessionId}:session_info_update`, `${sessionId}:available_commands_update`]));

    const listed = await wire.request(session.list, { cwd: f.cwd });
    expect(listed.sessions).toContainEqual(expect.objectContaining({ sessionId, title: 'Source' }));
    await expect(wire.request(session.delete, { sessionId }), 'delete active source').resolves.toEqual({});
    expect(f.clients[0]!.readAttachment(sessionId)).toBeUndefined();
    await expect(wire.request(session.delete, { sessionId }), 'delete a second time').resolves.toEqual({});
    await expect(wire.request(session.resume, params)).rejects.toMatchObject(missing);
    expect((await wire.request(session.list, {})).sessions.some(row => row.sessionId === sessionId)).toBe(false);
  });
});

it('validates unsupported setup fields and unknown session requests through ACP', async () => {
  const f = await fixture();
  await f.connect(async wire => {
    const params = { ...f.attach, sessionId: f.root.sessionId };
    for (const unsupported of [{ additionalDirectories: [f.directory] }, { systemPrompt: { mode: 'append', content: [] } }]) {
      await expect(wire.request(session.new, { ...f.attach, ...unsupported })).rejects.toMatchObject(invalid);
      await expect(wire.request(session.load, { ...params, ...unsupported })).rejects.toMatchObject(invalid);
      await expect(wire.request(session.resume, { ...params, ...unsupported })).rejects.toMatchObject(invalid);
      await expect(wire.request(session.fork, { ...params, ...unsupported })).rejects.toMatchObject(invalid);
    }
    await expect(wire.request(session.fork, { ...params, cursorId: 'unsupported' })).rejects.toMatchObject(invalid);
    await expect(wire.request(session.fork, { ...params, cwd: f.directory })).rejects.toMatchObject(invalid);
    await expect(wire.request(session.list, { cursor: '?' })).rejects.toMatchObject(invalid);
    await expect(wire.request(session.setTitle, { ...params, title: ' \t ' })).rejects.toMatchObject(invalid);
    await expect(wire.request(session.setMode, { ...params, modeId: 'ask' })).rejects.toMatchObject(missing);
    await expect(wire.request(session.setConfigOption, { ...params, configId: 'model', value: 'offline/fixture' })).rejects.toMatchObject(missing);
    const unknown = { ...params, sessionId: randomUUID() };
    await expect(wire.request(session.setTitle, { ...unknown, title: 'Unknown' })).rejects.toMatchObject(missing);
    await expect(wire.request(session.fork, unknown)).rejects.toMatchObject(missing);
    await expect(wire.request(methods.agent.auth.status, {})).resolves.toEqual({ state: 'unknown' });
  });
});

it('reads daemon auth status before opening any sessions', async () => {
  const { setup } = createTestHostServices(new TestHostConfiguration({ definitions: [], assertCurrent() {} }));
  vi.spyOn(setup, 'status').mockResolvedValueOnce({ providers: [], dependencies: [], credentials: [
    { id: 'offline', label: 'Offline', type: 'api_key', subscription: false },
  ] });
  const f = await fixture({}, false, setup);
  await f.connect(async wire => {
    expect(await wire.request(methods.agent.auth.status, {})).toEqual({ state: 'authenticated', accounts: [{ label: 'Offline', description: 'API key' }] });
    expect(await wire.request(methods.agent.auth.status, {})).toEqual({ state: 'unauthenticated', accounts: [] });
    expect(f.clients).toHaveLength(1);
    expect(f.clients[0]!.readAttachment(f.root.sessionId)).toBeUndefined();
  });
});

it('serializes a temporary title attachment against a concurrent load', async () => {
  const f = await fixture();
  await f.connect(async wire => {
    const { sessionId } = f.root;
    await wire.request(session.list, {});
    const daemon = f.clients[0]!;
    const renameEntered = gate(); const release = gate();
    const request = daemon.request.bind(daemon);
    vi.spyOn(daemon, 'request').mockImplementation(async (...args) => {
      const response = await request(...args);
      if (args[0] === 'session.rename') { renameEntered.resolve(); await release.promise; }
      return response;
    });
    const renamed = wire.request(session.setTitle, { sessionId, title: '  New   title ' });
    await renameEntered.promise;
    const temporary = daemon.readAttachment(sessionId)?.id;
    expect(temporary).toBeDefined();
    const loaded = wire.request(session.load, { ...f.attach, sessionId });
    void loaded.catch(() => {});
    try {
      await wire.request(session.list, {});
      expect(daemon.readAttachment(sessionId)?.id).toBe(temporary);
    } finally { release.resolve(); }
    expect(await renamed).toEqual({ title: 'New title' });
    expect(await loaded).toMatchObject({ modes: { currentModeId: 'ask' } });
    expect(daemon.readAttachment(sessionId)?.id).not.toBe(temporary);
    await wait(() => expect(f.updates).toContainEqual({ sessionId, update: { sessionUpdate: 'session_info_update', title: 'New title' } }));
  });
});

it('round trips model and thinking config, including external changes during a prompt', async () => {
  const stream = gate();
  const f = await fixture({ onStream: () => stream.promise });
  cleanups.push(async () => stream.resolve());
  const runtime = f.root.runtime.session;
  const reasoner = { ...offlineModel, provider: 'offline-extra', id: 'reasoner', name: 'Reasoner', reasoning: true };
  runtime.modelRuntime.registerProvider(reasoner.provider, { api: reasoner.api, baseUrl: reasoner.baseUrl, apiKey: 'fixture', models: [reasoner],
    streamSimple() {
      const events = createAssistantMessageEventStream();
      void stream.promise.then(() => events.push({ type: 'done', reason: 'stop', message: assistant() }));
      return events;
    } });
  await runtime.modelRuntime.getAvailable();
  f.registry.projection(f.root.sessionId).refresh();
  await f.connect(async wire => {
    const { sessionId } = f.root;
    await wire.request(session.resume, { ...f.attach, sessionId });
    const updates = () => f.updates.flatMap(({ update }) => update.sessionUpdate === 'config_option_update' ? [update.configOptions] : []);
    const set = (configId: string, value: string) => wire.request(session.setConfigOption, { sessionId, configId, value });
    await expect(set('model', 'does/not-exist')).rejects.toMatchObject(invalid);
    await expect(set('thinking', 'infinity')).rejects.toMatchObject(invalid);
    await expect(wire.request(session.setMode, { sessionId, modeId: 'invalid' })).rejects.toMatchObject(invalid);
    const model = await set('model', 'offline-extra/reasoner');
    expect(model.configOptions).toMatchObject([{ id: 'mode', currentValue: 'ask' }, { id: 'model', currentValue: 'offline-extra/reasoner' }, { id: 'thinking' }]);
    const running = wire.request(session.prompt, prompt(sessionId, 'hold while config changes'));
    await wait(() => expect(f.store.session(sessionId).run.state).toBe('running'));
    const changed = await set('thinking', 'high');
    expect(changed.configOptions?.find(option => option.id === 'thinking')).toMatchObject({ currentValue: 'high' });
    const tui = f.createClient({ target: { kind: 'isolated', directory: f.directory, namespaceId: f.owner.target.namespaceId }, clientVersion: 'test', kind: 'tui' });
    await tui.connect(); await tui.attach(sessionId);
    accepted(await tui.request('set_thinking', { thinking: 'low' }, { session: sessionId }));
    await wait(() => expect(updates()).toEqual([model.configOptions, changed.configOptions, expect.arrayContaining([expect.objectContaining({ id: 'thinking', currentValue: 'low' })])]));
    stream.resolve();
    expect(await running).toEqual({ stopReason: 'end_turn' });
    expect(updates()).toHaveLength(3);
  });
});

it('cancels a shown approval when switching to auto and still elicits forms', async () => {
  const f = await fixture();
  const shown = vi.fn(); const cancelled = vi.fn(); const form = vi.fn();
  f.editor.onRequest(methods.client.session.requestPermission, ({ params, signal }) => {
    shown(params);
    if (params.options.every(option => option.kind === 'reject_once')) return { outcome: { outcome: 'selected', optionId: params.options[0]!.optionId } };
    return new Promise(resolve => signal.addEventListener('abort', () => { cancelled(); resolve({ outcome: { outcome: 'cancelled' } }); }, { once: true }));
  }).onRequest(methods.client.elicitation.create, ({ params }) => {
    form(params); return { action: 'accept', content: params.requestedSchema.properties.choice ? { choice: 'send' } : { value: 'client answer' } };
  });
  await f.connect(async wire => {
    const { sessionId } = f.root;
    await wire.request(session.resume, { ...f.attach, sessionId });
    const scope = { kind: 'session' as const, session: sessionId, root: sessionId };
    const approval = { kind: 'tool_approval' as const, toolCallId: 'tool', toolName: 'external-read', summary: 'Permission required',
      options: [{ id: 'reject', title: 'Reject' }, { id: 'allow-once', title: 'Allow once' }] };
    const waiting = f.broker.request(approval, scope);
    await wait(() => expect(shown).toHaveBeenCalledOnce());
    expect(await wire.request(session.setMode, { sessionId, modeId: 'auto' })).toEqual({});
    await wait(() => expect(cancelled).toHaveBeenCalledOnce());
    expect(await waiting).toEqual({ state: 'answered', answer: { kind: 'tool_approval', optionId: 'allow-once' } });
    const onlyReject = { ...approval, toolCallId: 'another-tool', options: [approval.options[0]!] };
    expect(await f.broker.request(onlyReject, scope)).toEqual({ state: 'answered', answer: { kind: 'tool_approval', optionId: 'reject' } });
    expect(shown).toHaveBeenCalledTimes(2);
    expect(await f.broker.request({ kind: 'form', form: { title: 'Name', markdown: 'Enter the name', fallback: 'Enter the name', input: {
      fields: [{ id: 'value', kind: 'string', label: 'Name', required: true, maxLength: 100 }],
    }, actions: [{ id: 'send', label: 'Send', target: 'element', outcome: 'submit' }] } }, scope)).toEqual({ state: 'answered',
      answer: { kind: 'form', outcome: 'submit', actionId: 'send', values: { value: 'client answer' } } });
    expect(form).toHaveBeenCalledTimes(2);
    const modes = f.updates.flatMap(({ update }) => update.sessionUpdate === 'current_mode_update' ? [update.currentModeId] : []);
    expect(modes).toEqual(['auto']);
  }, { elicitation: { form: {} } });
});

it('tightens host-default to ask during a run and does not report ask on failure', async () => {
  const stream = gate();
  const f = await fixture({ onStream: () => stream.promise }, true);
  cleanups.push(async () => stream.resolve());
  await f.connect(async wire => {
    const { sessionId } = f.root;
    expect(await wire.request(session.resume, { ...f.attach, sessionId })).toMatchObject({ modes: { currentModeId: 'auto' } });
    const running = wire.request(session.prompt, prompt(sessionId, 'hold while policy changes'));
    await wait(() => expect(f.store.session(sessionId).run.state).toBe('running'));
    vi.spyOn(f.clients[0]!, 'tightenPolicy').mockRejectedValueOnce(new Error('Cannot tighten'));
    await expect(wire.request(session.setMode, { sessionId, modeId: 'ask' })).rejects.toMatchObject({ code: -32603 });
    expect(f.updates.filter(({ update }) => update.sessionUpdate === 'current_mode_update')).toEqual([]);
    expect(await wire.request(session.setConfigOption, { sessionId, configId: 'mode', value: 'ask' })).toMatchObject({ configOptions: [{ id: 'mode', currentValue: 'ask' }, { id: 'model' }] });
    expect(f.store.session(sessionId)).toMatchObject({ run: { state: 'running' }, policy: { effective: 'acp-strict' } });
    await wait(() => expect(f.updates.filter(({ update }) => update.sessionUpdate === 'current_mode_update')).toEqual([
      { sessionId, update: { sessionUpdate: 'current_mode_update', currentModeId: 'ask' } },
    ]));
    stream.resolve();
    expect(await running).toEqual({ stopReason: 'end_turn' });
  });
});

it('runs image prompts, skills and extension commands and sends catalog changes once', async () => {
  const invoked = vi.fn();
  let registerLate!: () => void;
  const f = await fixture({ skill: true, extension: pi => {
    pi.registerCommand('sample', { description: 'Sample command', handler: async args => { invoked(args); } });
    registerLate = () => pi.registerCommand('late', { description: 'A new command', handler: async () => {} });
  } });
  await f.connect(async wire => {
    const { sessionId } = f.root;
    await wire.request(session.resume, { ...f.attach, sessionId });
    const updates = () => f.updates.map(item => item.update);
    const commands = () => updates().filter(update => update.sessionUpdate === 'available_commands_update');
    await wait(() => expect(commands()).toMatchObject([{ availableCommands: expect.arrayContaining([
      expect.objectContaining({ name: 'sample' }), expect.objectContaining({ name: 'skill:shared-test-skill' }), expect.objectContaining({ name: 'compact' }),
    ]) }]));
    f.root.runtime.session.settingsManager.setImageAutoResize(false);
    const image = { type: 'image' as const, mimeType: 'image/png', data: 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Y9Zl1EAAAAASUVORK5CYII=' };
    expect(await wire.request(session.prompt, { sessionId, prompt: [image] })).toEqual({ stopReason: 'end_turn' });
    expect(f.registry.projection(sessionId).snapshot().history.entries).toContainEqual(expect.objectContaining({ role: 'user', content: expect.arrayContaining([image]) }));
    expect(await wire.request(session.prompt, prompt(sessionId, '/skill:shared-test-skill ' + 'Arguments '.repeat(80)))).toEqual({ stopReason: 'end_turn' });
    expect(JSON.stringify(f.registry.projection(sessionId).snapshot().history)).toContain('Loaded skill instructions from private fixture');
    expect(await wire.request(session.prompt, prompt(sessionId, '/sample command arguments'))).toEqual({ stopReason: 'end_turn' });
    expect(invoked).toHaveBeenCalledExactlyOnceWith('command arguments');
    expect(updates()).toContainEqual(expect.objectContaining({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: '/sample has no output to show in this client.' } }));
    expect(commands()).toHaveLength(1);
    registerLate();
    f.registry.projection(sessionId).refresh();
    await wait(() => expect(commands().at(-1)).toMatchObject({ availableCommands: expect.arrayContaining([expect.objectContaining({ name: 'late' })]) }));
    await wire.request(session.prompt, prompt(sessionId, 'one more turn'));
    expect(commands()).toHaveLength(2);
  });
});

it('invokes compact and reports the persisted summary before the prompt ends', async () => {
  const f = await fixture({ compaction: { reserveTokens: 256, keepRecentTokens: 16 }, createComposition: runtimeFactory => ({
    ...createTestSessionRuntime({ runtimeFactory }), projectMessage: (entry, message) => entry.type === 'compaction'
      ? { ...message, customType: COMPACTION_MESSAGE_TYPE, details: { ...compactionPresentation(entry) } } : message,
  }) });
  await f.connect(async wire => {
    const { sessionId } = f.root;
    await wire.request(session.resume, { ...f.attach, sessionId });
    await wire.request(session.prompt, prompt(sessionId, 'earlier context '.repeat(80)));
    await wire.request(session.prompt, prompt(sessionId, 'retained context '.repeat(80)));
    const compact = vi.spyOn(f.root.runtime.session, 'compact');
    expect(await wire.request(session.prompt, prompt(sessionId, '/compact Retain only the facts'))).toEqual({ stopReason: 'end_turn' });
    expect(compact).toHaveBeenCalledExactlyOnceWith('Retain only the facts');
    expect(f.root.runtime.session.sessionManager.getEntries().filter(entry => entry.type === 'compaction')).toHaveLength(1);
    expect(f.updates.map(item => item.update)).toContainEqual(expect.objectContaining({ sessionUpdate: 'compaction_update', status: 'completed' }));
  }, { session: { compaction: {} } });
});

it('dismisses the real /tasks view in a session with no presenter and completes the prompt', async () => {
  let composition!: SessionRuntime;
  const f = await fixture({ deferActivation: true, extensionPackages: ['@felan-ai/ext-tasks'],
    createComposition: runtimeFactory => composition = createTestSessionRuntime({ runtimeFactory, importExtension: () => import('@felan-ai/ext-tasks') }),
    servicesFactory: registry => createDaemonExecutionServices(registry, createRegistryInteractionBroker(registry), composition),
  });
  await f.connect(async wire => {
    const { sessionId } = f.root;
    await wire.request(session.resume, { ...f.attach, sessionId });
    const projection = f.registry.projection(sessionId);
    const published = vi.spyOn(projection, 'setPresentation');
    expect(await wire.request(session.prompt, prompt(sessionId, '/tasks'))).toEqual({ stopReason: 'end_turn' });
    expect(published).toHaveBeenCalledWith(expect.objectContaining({ kind: 'view', actions: expect.arrayContaining([expect.objectContaining({ outcome: 'cancel' })]) }));
    expect(f.store.session(sessionId).run.state).toBe('idle');
    expect(projection.snapshot().presentation.filter(element => element.kind === 'view')).toEqual([]);
    expect(f.updates).toContainEqual({ sessionId, update: expect.objectContaining({ sessionUpdate: 'agent_message_chunk',
      content: { type: 'text', text: '/tasks has no output to show in this client.' } }) });
    expect(f.diagnostic).not.toHaveBeenCalled();
  });
});

it('cancels the run returned by command.invoke', async () => {
  const stream = gate();
  const f = await fixture({ skill: true, onStream: () => stream.promise });
  cleanups.push(async () => stream.resolve());
  await f.connect(async wire => {
    const { sessionId } = f.root;
    await wire.request(session.resume, { ...f.attach, sessionId });
    const running = wire.request(session.prompt, prompt(sessionId, '/skill:shared-test-skill'));
    await wait(() => expect(f.store.session(sessionId).run.state).toBe('running'));
    await wire.notify(session.cancel, { sessionId });
    await wait(() => expect(f.store.session(sessionId).run.state).toBe('cancelling'));
    stream.resolve();
    expect(await running).toEqual({ stopReason: 'cancelled' });
  });
});

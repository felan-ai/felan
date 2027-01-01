import { mkdir, readFile, stat, symlink, unlink, writeFile } from 'node:fs/promises';
import { basename, join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Type } from 'typebox';
import { AgentSession, HostAgentRuntime, RUN_HOLD_EVENT, type Context, type RunHoldEvent } from '@felan-ai/agent-core';
import type { KnownSessionChange } from '@felan-ai/session-protocol';
import { SessionClient } from '../../felan/src/client/client.js';
import { createRegistryInteractionBroker, type InteractionBroker } from '../src/daemon/broker.js';
import { createDaemonExecutionServices } from '../src/daemon/execution-services.js';
import type { SessionRuntime } from '../src/daemon/session-runtime.js';
import { SessionServer, type SessionServerOptions } from '../src/daemon/server.js';
import { RUN_CONTINUED_TEXT } from '../src/daemon/run-hold.js';
import { TestHostConfiguration } from './fixtures/host-services.js';
import { requestId } from './fixtures/registry.js';
import { git } from './fixtures/git.js';
import { gate, serverFixture } from './fixtures/server.js';
import { createTestSessionRuntime } from './fixtures/session-runtime.js';

const cleanups: Array<() => void | Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

/** Text as it appears inside serialized messages, where JSON escapes the backslashes of a Windows path. */
const serialized = (text: string) => JSON.stringify(text).slice(1, -1);

async function initGit(cwd: string) {
  await git(cwd, '-c', 'init.defaultBranch=main', 'init', '--quiet');
  await git(cwd, 'config', '--local', 'user.name', 'Session Test');
  await git(cwd, 'config', '--local', 'user.email', 'session@example.test');
  // The code under test runs Git with the machine's configuration, which converts line endings at checkout on Windows.
  await git(cwd, 'config', '--local', 'core.autocrlf', 'false');
  await writeFile(join(cwd, 'tracked.txt'), 'content in the worktree\n');
  await git(cwd, 'add', '--', 'tracked.txt');
  await git(cwd, 'commit', '--quiet', '-m', 'Initial commit');
}

async function fixture(options: Parameters<typeof serverFixture>[0] & Pick<SessionServerOptions, 'prepareRoot' | 'broker'> = {}) {
  const f = await serverFixture({ ...options, now: Date.now });
  cleanups.push(f.dispose);
  const server = new SessionServer({ registry: f.registry, models: f.root.runtime.session.modelRuntime, version: 'fixture',
    configuration: new TestHostConfiguration({ definitions: [], assertCurrent: () => f.registry.assertAdmission() }),
    ...(options.prepareRoot ? { prepareRoot: options.prepareRoot } : {}), ...(options.broker ? { broker: options.broker } : {}), });
  cleanups.push(() => server.close());
  await server.start();
  async function connect({ native = false, select = false }: { native?: boolean; select?: boolean } = {}) {
    const client = new SessionClient({ target: { kind: 'isolated', directory: f.directory, namespaceId: f.owner.target.namespaceId, storeRoots: [f.directory] },
      expected: f.owner.identity, clientVersion: 'fixture', kind: native ? 'headless' : 'tui',
      capabilities: native ? ['native.events'] : [], interactionKinds: select ? ['select'] : [] });
    cleanups.push(() => client.close());
    await client.connect(); return client;
  }
  return { ...f, server, connect, session: f.root.sessionId };
}

function expectIdle(f: Awaited<ReturnType<typeof fixture>>, client: SessionClient, content: string, session = f.session) {
  return vi.waitFor(() => {
    const state = client.getAttachment(session)?.state;
    expect(state?.status).toBe('live');
    expect(state?.snapshot?.run.state).toBe('idle');
    expect(JSON.stringify(state?.snapshot?.history.entries)).toContain(content);
    expect(state?.snapshot?.revision).toBe(f.store.sessionMetadata(session).revision);
  }, WAIT);
}

const WAIT = { timeout: 20_000 };

async function toolFixture(args: { branch: string; start_from?: string }, options: {
  enableWorktreeTool?: true;
  prepareRoot?: SessionServerOptions['prepareRoot'];
  readAfterMove?: boolean;
} = { enableWorktreeTool: true }) {
  let composition!: SessionRuntime;
  let broker!: InteractionBroker;
  const firstStep = gate(); const release = gate();
  const contexts: Context[] = [];
  const f = await fixture({ deferActivation: true,
    createComposition(runtimeFactory) {
      composition = { ...createTestSessionRuntime({ runtimeFactory }), ...('enableWorktreeTool' in options ? { enableWorktreeTool: options.enableWorktreeTool } : {}) };
      return composition;
    },
    servicesFactory(registry) {
      broker = createRegistryInteractionBroker(registry);
      return createDaemonExecutionServices(registry, broker, composition, options.prepareRoot);
    },
    async onStream() { if (!contexts.length) { firstStep.resolve(); await release.promise; } },
    respond(context) {
      contexts.push(structuredClone(context));
      if (contexts.length === 1) return [{ type: 'toolCall', id: 'tool-move', name: 'move_to_worktree', arguments: args }];
      if (contexts.length === 2 && options.readAfterMove) return [{ type: 'toolCall', id: 'tool-read', name: 'read', arguments: { path: 'tracked.txt' } }];
      return [{ type: 'text', text: 'answer after tool' }];
    },
  });
  cleanups.push(() => broker.drain());
  cleanups.push(release.resolve);
  const client = await f.connect(); await client.attach(f.session);
  async function run(session = f.session) {
    if (session !== f.session) await client.attach(session);
    expect(await client.request('prompt', { text: 'Work in the requested worktree' }, { session })).toMatchObject({ outcome: 'accepted' });
    await firstStep.promise;
    const id = f.store.sessionMetadata(session).run.id;
    expect(id).toBeDefined();
    release.resolve();
    const snapshot = await vi.waitFor(() => {
      const snapshot = client.getAttachment(session)?.state.snapshot;
      expect(snapshot).toMatchObject({ run: { id, state: 'idle' }, revision: f.store.sessionMetadata(session).revision });
      expect(JSON.stringify(snapshot?.history.entries)).toContain('answer after tool');
      return snapshot!;
    }, WAIT);
    const result = snapshot.history.entries.flatMap(message => message.content)
      .find(part => part.type === 'tool_result' && part.id === 'tool-move');
    expect(result).toBeDefined();
    return { snapshot, result };
  }
  return { ...f, client, run, contexts };
}

describe('moving to a worktree with an agent tool', { timeout: 60_000 }, () => {
  const tool = 'move_to_worktree';
  const moveType = 'felan.session-moved.v1';

  it('only registers the tool and catalog entry in roots of opted-in hosts', async () => {
    const f = await toolFixture({ branch: 'main' });
    const snapshot = f.client.getAttachment(f.session)?.state.snapshot;
    expect(snapshot?.catalog.tools).toContainEqual(expect.objectContaining({ name: tool, active: true }));
    expect(f.root.runtime.session.getToolDefinition(tool)?.executionMode).toBe('sequential');
    const child = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, parentSessionId: f.session, rootSessionId: f.session, allowedTools: ['read'] });
    expect(child.runtime.session.getAllTools().some(entry => entry.name === tool)).toBe(false);
    expect(child.runtime.session.getActiveToolNames()).toEqual(['read']);
    const off = await toolFixture({ branch: 'main' }, {});
    expect(off.client.getAttachment(off.session)?.state.snapshot?.catalog.tools.some(entry => entry.name === tool)).toBe(false);
    expect(off.root.runtime.session.getToolDefinition(tool)).toBeUndefined();
  });

  it('creates a new worktree, keeps uncommitted changes in the old folder, and continues the same run in the target', async () => {
    const prepareRoot = vi.fn<NonNullable<SessionServerOptions['prepareRoot']>>();
    const branch = 'fix/retry-ceiling';
    const f = await toolFixture({ branch, start_from: 'main' }, { enableWorktreeTool: true, prepareRoot, readAfterMove: true });
    await initGit(f.cwd);
    await writeFile(join(f.cwd, 'tracked.txt'), 'uncommitted edit\n');
    const extension = join(f.directory, 'prepared.mjs'); await writeFile(extension, 'export default function () {}');
    prepareRoot.mockImplementation(async ({ cwd }) => ({ cwd, extensionPaths: [extension] }));
    const path = join(f.owner.target.agentDir, 'worktrees', basename(f.cwd), 'fix-retry-ceiling');
    const { result, snapshot } = await f.run();
    expect(result).toEqual({ type: 'tool_result', id: 'tool-move', isError: false, details: { kind: 'session-move', path, branch, created: true },
      text: `Worktree ${path} on branch ${branch} is ready (created from main). This session moves there when this step ends. Until the host confirms the move, your tools still run in ${f.cwd}. The current folder has 1 uncommitted change. They stay there.` });
    expect(await git(path, 'branch', '--show-current')).toBe(branch);
    expect(await readFile(join(f.cwd, 'tracked.txt'), 'utf8')).toBe('uncommitted edit\n');
    expect(snapshot.cwd).toBe(path);
    expect(snapshot).not.toHaveProperty('pendingCwd');
    expect(f.registry.binding(f.session)?.agentRuntime.cwd).toBe(path);
    expect(f.store.sessionMetadata(f.session).profile?.extensionPaths).toEqual([extension]);
    expect(prepareRoot.mock.calls).toEqual([[{ cwd: path }, { signal: expect.any(AbortSignal) }]]);
    expect(snapshot.history.entries.filter(message => message.customType === moveType)).toEqual([expect.objectContaining({
      role: 'custom', details: { by: 'agent', from: { cwd: f.cwd, branch: 'main' }, to: { cwd: path, branch, worktree: true } },
      content: [{ type: 'text', text: expect.stringMatching(/Continue the task\.$/u) }],
    })]);
    expect(JSON.stringify(f.contexts[1]!.messages)).toContain('Continue the task.');
    expect(JSON.stringify(f.contexts[2]!.messages)).toContain('content in the worktree');
    expect(JSON.stringify(f.contexts[2]!.messages)).not.toContain('uncommitted edit');
  });

  it('moves to a worktree Git already registered outside the managed directory', async () => {
    const branch = 'elsewhere';
    const f = await toolFixture({ branch }); await initGit(f.cwd);
    const path = join(f.directory, 'manually-created');
    await git(f.cwd, 'worktree', 'add', '-b', branch, '--', path);
    const { result, snapshot } = await f.run();
    expect(result).toEqual({ type: 'tool_result', id: 'tool-move', isError: false, details: { kind: 'session-move', path, branch, created: false },
      text: `Worktree ${path} on branch ${branch} is ready (already existed). This session moves there when this step ends. Until the host confirms the move, your tools still run in ${f.cwd}.` });
    expect(snapshot.cwd).toBe(path);
    await expect(stat(join(f.owner.target.agentDir, 'worktrees'))).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('creates a checkout of an existing local branch at its own commit, ignoring start_from', async () => {
    const branch = 'existing-branch';
    const f = await toolFixture({ branch, start_from: 'not-a-ref' }); await initGit(f.cwd);
    await git(f.cwd, 'branch', branch);
    await git(f.cwd, 'commit', '--quiet', '--allow-empty', '-m', 'Advance main');
    const { result, snapshot } = await f.run();
    const path = join(f.owner.target.agentDir, 'worktrees', basename(f.cwd), branch);
    expect(result).toMatchObject({ isError: false, details: { kind: 'session-move', path, branch, created: true },
      text: expect.stringContaining(`is ready (created from ${branch}).`) });
    expect(snapshot.cwd).toBe(path);
    expect(await git(path, 'rev-parse', 'HEAD')).toBe(await git(f.cwd, 'rev-parse', branch));
  });

  it('returns the current worktree without requesting a move', async () => {
    const branch = 'already-there';
    const f = await toolFixture({ branch }); await initGit(f.cwd);
    const path = join(f.directory, 'manually-created');
    await git(f.cwd, 'worktree', 'add', '-b', branch, '--', path);
    const client = await f.connect();
    expect(await client.request('session.move', { cwd: path }, { session: f.session })).toMatchObject({ outcome: 'accepted' });
    const requestMove = vi.spyOn(f.registry, 'requestMove');
    const { result, snapshot } = await f.run();
    expect(result).toEqual({ type: 'tool_result', id: 'tool-move', isError: false, details: { kind: 'session-move', path, branch, created: false },
      text: `This session already runs in ${path} on branch ${branch}.` });
    expect(requestMove).not.toHaveBeenCalled();
    expect(snapshot.history.entries.filter(message => message.customType === moveType)).toHaveLength(1);
  });

  it.each([
    { location: 'a Git checkout', branch: 'invalid branch', error: 'Invalid Git branch name' },
    { location: 'a folder outside Git', branch: 'valid-branch', error: 'Choose a folder in a Git checkout' },
    { location: 'a Git checkout', branch: 'missing-start', start_from: 'missing-ref', error: 'does not resolve to a commit' },
    { location: 'an occupied destination', branch: 'taken', error: 'because that path already exists' },
    { location: 'a redirected managed directory', branch: 'redirected', error: 'outside the daemon worktrees directory' },
  ])('does not request a move for $branch in $location', async ({ branch, start_from, location, error }) => {
    const f = await toolFixture(start_from === undefined ? { branch } : { branch, start_from });
    if (location !== 'a folder outside Git') await initGit(f.cwd);
    const managed = join(f.owner.target.agentDir, 'worktrees', basename(f.cwd));
    if (location === 'an occupied destination') await mkdir(join(managed, branch), { recursive: true });
    const outside = join(f.owner.target.agentDir, 'outside');
    if (location === 'a redirected managed directory') {
      await mkdir(outside); await mkdir(join(f.owner.target.agentDir, 'worktrees'));
      await symlink(outside, managed, process.platform === 'win32' ? 'junction' : 'dir');
    }
    const requestMove = vi.spyOn(f.registry, 'requestMove');
    const { result, snapshot } = await f.run();
    expect(result).toMatchObject({ type: 'tool_result', isError: true, text: expect.stringContaining(error) });
    expect(requestMove).not.toHaveBeenCalled();
    expect(snapshot.cwd).toBe(f.cwd);
    expect(snapshot).not.toHaveProperty('pendingCwd');
    expect(snapshot.history.entries.some(message => message.customType === moveType)).toBe(false);
    if (location === 'a redirected managed directory') await expect(stat(join(outside, branch))).rejects.toMatchObject({ code: 'ENOENT' });
  });
});

async function runningFixture(options: Parameters<typeof fixture>[0] = {}) {
  const toolEntered = gate(); const toolExit = gate();
  const contexts: Context[] = [];
  const heldAtRequest: string[][] = [];
  let readHeld: () => string[];
  const f = await fixture({ ...options, respond: context => {
    contexts.push(structuredClone(context)); heldAtRequest.push(readHeld());
    return options.respond?.(context) ?? (contexts.length === 1
      ? [{ type: 'toolCall', id: 'tool-wait', name: 'wait', arguments: {} }]
      : [{ type: 'text', text: 'continued answer' }]);
  }, extension: pi => {
    pi.registerTool({ name: 'wait', label: 'wait', description: 'Waits for the test to release the step.', parameters: Type.Object({}),
      async execute(_id, _params, signal, _update, ctx) {
        toolEntered.resolve();
        await new Promise<void>(resolve => {
          if (signal?.aborted) resolve();
          else signal?.addEventListener('abort', () => resolve(), { once: true });
          void toolExit.promise.then(resolve);
        });
        return { content: [{ type: 'text', text: `waited in ${ctx.cwd}` }], details: {} };
      } });
    options.extension?.(pi);
  } });
  readHeld = () => f.store.heldRuns().map(record => record.session);
  cleanups.push(toolExit.resolve);
  const client = await f.connect(); await client.attach(f.session);
  const target = join(f.directory, 'target'); await mkdir(target);
  const send = async () => {
    expect(await client.request('prompt', { text: 'Move after this tool' }, { session: f.session })).toMatchObject({ outcome: 'accepted' });
    await toolEntered.promise;
    return f.store.sessionMetadata(f.session).run.id;
  };
  const move = (cwd = target) => client.request('session.move', { cwd }, { session: f.session });
  const hold = (signal = new AbortController().signal) => {
    f.registry.holdAdmission();
    return f.registry.holdRuns(signal, async () => ({ busy: false, questions: 0 }));
  };
  const restart = async () => {
    const next = await f.restartRegistry();
    readHeld = () => next.store.heldRuns().map(record => record.session);
    await next.registry.restoreRecovered();
    return next;
  };
  return { ...f, client, target, toolExit, send, move, hold, restart, contexts, heldAtRequest };
}

describe('moving while the daemon holds runs', { timeout: 60_000 }, () => {
  it('lets a hold take a pending move’s step and continues once after a restart', async () => {
    const f = await runningFixture(); const id = await f.send();
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    expect(f.registry.projection(f.session).snapshot().pendingCwd).toBe(f.target);
    const held = f.hold(); f.toolExit.resolve();
    await expect(held).resolves.toBe(1);
    expect(f.store.heldRuns()).toEqual([expect.objectContaining({ session: f.session, run: expect.objectContaining({ id }) })]);
    expect(f.contexts).toHaveLength(1);
    const next = await f.restart();
    await vi.waitFor(() => expect(next.store.sessionMetadata(f.session)).toMatchObject({ cwd: f.cwd, run: { id, state: 'idle' } }), WAIT);
    expect(next.registry.projection(f.session).snapshot()).not.toHaveProperty('pendingCwd');
    expect(f.contexts).toHaveLength(2);
    expect(JSON.stringify(f.contexts[1]!.messages)).toContain(RUN_CONTINUED_TEXT);
    expect(f.heldAtRequest).toEqual([[], []]);
  });

  it('waits for a relocation already in progress without taking its continue record', async () => {
    const f = await runningFixture(); const id = await f.send();
    const manager = f.root.runtime.session.sessionManager;
    await f.root.runtime.session.sendCustomMessage({ customType: 'fixture.context', content: 'Context saved at the end of the step.', display: false }, { triggerTurn: false });
    const entered = gate(); const exit = gate(); cleanups.push(exit.resolve);
    const open = f.profile.openSession.bind(f.profile);
    vi.spyOn(f.profile, 'openSession').mockImplementation(async request => {
      if (request.resources.cwd === f.target) { entered.resolve(); await exit.promise; }
      return open(request);
    });
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    f.toolExit.resolve(); await entered.promise;
    const held = f.hold();
    const leaf = manager.getEntries().at(-1);
    expect(leaf).toMatchObject({ customType: 'fixture.context' });
    expect(f.store.heldRuns()).toEqual([expect.objectContaining({ session: f.session, leaf: leaf?.id, run: expect.objectContaining({ id }) })]);
    expect(f.contexts).toHaveLength(1);
    exit.resolve(); await expect(held).resolves.toBe(0);
    await expectIdle(f, f.client, 'continued answer');
    expect(f.registry.projection(f.session).snapshot()).toMatchObject({ cwd: f.target, run: { id, state: 'idle' } });
    expect(f.registry.projection(f.session).snapshot()).not.toHaveProperty('pendingCwd');
    expect(f.contexts).toHaveLength(2);
    expect(f.heldAtRequest).toEqual([[], []]);
  });

  it('refuses a move when the daemon already holds the run and releases it exactly once', async () => {
    const f = await runningFixture(); const id = await f.send();
    const held = f.hold(); f.toolExit.resolve();
    await expect(held).resolves.toBe(1);
    await expect(f.registry.requestMove(f.session, f.target, 'agent')).rejects.toMatchObject({ code: 'busy' });
    expect(f.registry.projection(f.session).snapshot()).not.toHaveProperty('pendingCwd');
    f.registry.endDrain();
    await expectIdle(f, f.client, 'continued answer');
    expect(f.registry.projection(f.session).snapshot()).toMatchObject({ cwd: f.cwd, run: { id, state: 'idle' } });
    expect(f.registry.projection(f.session).snapshot()).not.toHaveProperty('pendingCwd');
    expect(f.contexts).toHaveLength(2);
    expect(f.heldAtRequest).toEqual([[], []]);
  });

  it('keeps the move’s record when a daemon hold is abandoned during reopen', async () => {
    const f = await runningFixture(); const id = await f.send();
    const entered = gate(); const exit = gate(); cleanups.push(exit.resolve);
    const open = f.profile.openSession.bind(f.profile);
    vi.spyOn(f.profile, 'openSession').mockImplementation(async request => {
      if (request.resources.cwd === f.target) { entered.resolve(); await exit.promise; }
      return open(request);
    });
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    f.toolExit.resolve(); await entered.promise;
    const abort = new AbortController(); const held = f.hold(abort.signal);
    abort.abort(); await expect(held).rejects.toMatchObject({ name: 'AbortError' });
    f.registry.endDrain();
    expect(f.store.heldRuns()).toEqual([expect.objectContaining({ session: f.session, run: expect.objectContaining({ id }) })]);
    exit.resolve(); await expectIdle(f, f.client, 'continued answer');
    expect(f.registry.projection(f.session).snapshot()).toMatchObject({ cwd: f.target, run: { id, state: 'idle' } });
    expect(f.registry.projection(f.session).snapshot()).not.toHaveProperty('pendingCwd');
    expect(f.contexts).toHaveLength(2);
    expect(f.heldAtRequest).toEqual([[], []]);
  });
});

describe('moving a running daemon session', { timeout: 60_000 }, () => {
  it('keeps the run running through reopen and takes its next step in the target with one displayed move message', async () => {
    const reading = gate(); const read = gate();
    const f = await runningFixture({ respond: context => {
      switch (context.messages.filter(message => message.role === 'assistant').length) {
        case 0: return [{ type: 'toolCall', id: 'tool-wait', name: 'wait', arguments: {} }];
        case 1: return [{ type: 'toolCall', id: 'tool-read', name: 'read', arguments: { path: 'place.txt' } }];
        default: return [{ type: 'text', text: 'continued answer' }];
      }
    }, extension: pi => {
      pi.on('tool_result', async event => {
        if (event.toolName === 'read') { reading.resolve(); await read.promise; }
      });
    } });
    cleanups.push(read.resolve);
    await initGit(f.cwd);
    await writeFile(join(f.cwd, 'place.txt'), 'old checkout'); await git(f.cwd, 'add', '--', 'place.txt'); await git(f.cwd, 'commit', '-m', 'Add source file');
    await git(f.cwd, 'worktree', 'add', '-b', 'new-place', '--', f.target);
    await writeFile(join(f.target, 'place.txt'), 'destination checkout');
    const entered = gate(); const exit = gate(); cleanups.push(exit.resolve);
    const open = f.profile.openSession.bind(f.profile);
    vi.spyOn(f.profile, 'openSession').mockImplementation(async request => {
      if (request.resources.cwd === f.target) { entered.resolve(); await exit.promise; }
      return open(request);
    });
    const id = await f.send();
    const events: KnownSessionChange[] = [];
    f.registry.subscribe(f.session, event => { if ('change' in event) events.push(event.change as KnownSessionChange); });
    const clientRuns: Array<{ id?: string; state: string }> = [];
    const statuses: Array<string | undefined> = [];
    f.client.subscribe(() => {
      const state = f.client.getAttachment(f.session)?.state;
      statuses.push(state?.status); if (state?.snapshot) clientRuns.push(state.snapshot.run);
    });
    const listStates: unknown[] = [];
    async function listRun() {
      const listing = await f.client.request('sessions.list', {});
      if (listing.outcome !== 'accepted') throw new Error(JSON.stringify(listing));
      listStates.push(listing.result.entries.find(row => row.session === f.session)?.run);
    }
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    expect(f.client.getAttachment(f.session)?.state.snapshot).toMatchObject({ cwd: f.cwd, pendingCwd: f.target, run: { id, state: 'running' } });
    const late = await f.connect();
    expect(await late.attach(f.session)).toMatchObject({ outcome: 'accepted', result: { snapshot: { cwd: f.cwd, pendingCwd: f.target } } });
    late.close();
    await listRun(); f.toolExit.resolve(); await entered.promise;
    expect(f.registry.binding(f.session)).toBeUndefined();
    expect(await f.registry.evictIdle()).not.toContain(f.session);
    await listRun();
    expect(f.store.heldRuns()).toEqual([expect.objectContaining({ session: f.session, run: expect.objectContaining({ id }) })]);
    expect(f.contexts).toHaveLength(1);
    exit.resolve(); await reading.promise;
    await listRun();
    expect(listStates).toEqual(Array(3).fill(expect.objectContaining({ id, state: 'running' })));
    expect(events.filter(event => event.type === 'run.updated')).toEqual(expect.arrayContaining([{ type: 'run.updated', run: expect.objectContaining({ id, state: 'running' }) }]));
    expect(events.filter(event => event.type === 'run.updated').every(event => event.run.id === id && event.run.state === 'running')).toBe(true);
    expect(clientRuns.every(run => run.id === id && run.state === 'running')).toBe(true);
    expect(statuses.every(status => status === 'live')).toBe(true);
    expect(f.heldAtRequest).toEqual([[], []]);
    read.resolve(); await expectIdle(f, f.client, 'continued answer');
    const snapshot = f.client.getAttachment(f.session)!.state.snapshot!;
    expect(snapshot).toMatchObject({ cwd: f.target, run: { id, state: 'idle' } });
    expect(snapshot).not.toHaveProperty('pendingCwd');
    expect(events.filter(event => event.type === 'cwd.updated')).toEqual([
      { type: 'cwd.updated', cwd: f.cwd, pendingCwd: f.target }, { type: 'cwd.updated', cwd: f.target },
    ]);
    const notice = `Notice from the session host: the user moved this session to ${f.target} on branch new-place. Your tools now run there. The session was in ${f.cwd} on branch main. Continue the task.`;
    const history = snapshot.history.entries;
    const moves = history.filter(message => message.role === 'custom' && message.customType === 'felan.session-moved.v1');
    expect(moves).toEqual([expect.objectContaining({ role: 'custom', content: [{ type: 'text', text: notice }],
      details: { by: 'user', from: { cwd: f.cwd, branch: 'main' }, to: { cwd: f.target, branch: 'new-place', worktree: true } } })]);
    expect(history[history.indexOf(moves[0]!) + 1]?.role).toBe('assistant');
    const movedAt = events.findIndex(event => event.type === 'cwd.updated' && event.cwd === f.target);
    const displayedAt = events.findIndex(event => event.type === 'message.completed' && event.message.id === moves[0]!.id);
    const followingAssistantAt = events.findIndex(event => event.type === 'message.completed' && event.message.id === history[history.indexOf(moves[0]!) + 1]?.id);
    expect(movedAt).toBeGreaterThan(-1);
    expect(displayedAt).toBeGreaterThan(movedAt);
    expect(followingAssistantAt).toBeGreaterThan(displayedAt);
    expect(JSON.stringify(f.contexts[1]!.messages)).toContain(serialized(notice));
    expect(JSON.stringify(f.contexts[2]!.messages)).toContain('destination checkout');
    expect(JSON.stringify(f.contexts)).not.toContain(RUN_CONTINUED_TEXT);
  });

  it.each(['cancel operation', 'current folder'])('clears a pending target with %s and keeps the original run in place', async how => {
    const f = await runningFixture(); const id = await f.send();
    const replacement = join(f.directory, 'replacement'); await mkdir(replacement);
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    expect(await f.move(replacement)).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    expect(f.client.getAttachment(f.session)?.state.snapshot?.pendingCwd).toBe(replacement);
    const cancelled = how === 'current folder' ? f.move(f.cwd) : f.client.request('session.move.cancel', {}, { session: f.session });
    expect(await cancelled).toMatchObject({ outcome: 'accepted' });
    expect(f.client.getAttachment(f.session)?.state.snapshot).not.toHaveProperty('pendingCwd');
    f.toolExit.resolve(); await expectIdle(f, f.client, 'continued answer');
    expect(f.registry.binding(f.session)).toBe(f.root);
    expect(f.store.sessionMetadata(f.session)).toMatchObject({ cwd: f.cwd, run: { id, state: 'idle' } });
    expect(f.contexts).toHaveLength(2);
    expect(f.store.heldRuns()).toEqual([]);
  });

  it('still moves at idle when Stop cancels a run with a pending move', async () => {
    const f = await runningFixture(); const id = await f.send();
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    expect(await f.client.request('cancel', {}, { session: f.session })).toMatchObject({ outcome: 'accepted' });
    await expectIdle(f, f.client, 'felan.session-moved.v1');
    expect(f.client.getAttachment(f.session)?.state.snapshot).not.toHaveProperty('pendingCwd');
    expect(f.store.sessionMetadata(f.session)).toMatchObject({ cwd: f.target, run: { id, state: 'idle' } });
    expect(f.contexts).toHaveLength(1);
    expect(f.store.heldRuns()).toEqual([]);
  });

  it('moves after an extension-started run ends without parking', async () => {
    const entered = gate(); const release = gate();
    const stream = vi.fn(async () => { entered.resolve(); await release.promise; });
    const f = await fixture({ onStream: stream }); cleanups.push(release.resolve);
    const client = await f.connect(); await client.attach(f.session);
    const target = join(f.directory, 'target'); await mkdir(target);
    const run = f.root.runtime.session.sendCustomMessage({ customType: 'fixture.finish', content: 'Background command finished.', display: true }, { triggerTurn: true });
    await entered.promise;
    const id = f.store.sessionMetadata(f.session).run.id;
    expect(await f.registry.requestMove(f.session, target, 'agent')).toBe('pending');
    release.resolve(); await run;
    await expectIdle(f, client, 'felan.session-moved.v1');
    expect(client.getAttachment(f.session)?.state.snapshot).not.toHaveProperty('pendingCwd');
    expect(f.store.sessionMetadata(f.session)).toMatchObject({ cwd: target, run: { id, state: 'idle' } });
    expect(stream).toHaveBeenCalledOnce();
  });

  it('leaves a refused step running in place and moves after the run settles', async () => {
    const f = await runningFixture({ extension: pi => pi.events.on(RUN_HOLD_EVENT, event => (event as RunHoldEvent).refuse('test')) });
    const id = await f.send();
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    await f.client.detach(f.session);
    expect(await f.registry.evictIdle()).not.toContain(f.session);
    f.toolExit.resolve();
    await vi.waitFor(() => expect(f.store.sessionMetadata(f.session)).toMatchObject({ cwd: f.target, run: { id, state: 'idle' } }), WAIT);
    await f.registry.settleWriters();
    expect(f.registry.projection(f.session).snapshot()).not.toHaveProperty('pendingCwd');
    expect(JSON.stringify(f.contexts[1]!.messages)).not.toContain('felan.session-moved.v1');
    expect(f.heldAtRequest).toEqual([[], []]);
    expect(await f.registry.evictIdle()).toContain(f.session);
  });

  it('continues under the same run in the old folder when the new folder fails to activate', async () => {
    const f = await runningFixture(); const id = await f.send();
    const open = f.profile.openSession.bind(f.profile);
    vi.spyOn(f.profile, 'openSession').mockImplementation(async request => {
      const binding = await open(request);
      return request.resources.cwd === f.target ? { ...binding, activate: async () => { throw new Error('Cannot activate target.'); } } : binding;
    });
    const changes: KnownSessionChange[] = [];
    f.registry.subscribe(f.session, event => { if ('change' in event) changes.push(event.change as KnownSessionChange); });
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    f.toolExit.resolve(); await expectIdle(f, f.client, 'continued answer');
    expect(f.client.getAttachment(f.session)?.state.snapshot).not.toHaveProperty('pendingCwd');
    expect(f.store.sessionMetadata(f.session)).toMatchObject({ cwd: f.cwd, run: { id, state: 'idle' } });
    expect(f.registry.binding(f.session)?.runtime.session.sessionManager.getCwd()).toBe(f.cwd);
    expect(changes.filter(event => event.type === 'run.updated').slice(0, -1).every(event => event.run.id === id && event.run.state === 'running')).toBe(true);
    expect(changes.filter(event => event.type === 'cwd.updated')).toEqual([
      { type: 'cwd.updated', cwd: f.cwd, pendingCwd: f.target }, { type: 'cwd.updated', cwd: f.cwd },
    ]);
    const messages = JSON.stringify(f.contexts[1]!.messages);
    expect(messages).toContain(serialized(`Notice from the session host, not from the user: the move to ${f.target} failed: Cannot activate target. This session still runs in ${f.cwd}. Continue the task.`));
    expect(messages).not.toContain('felan.session-moved.v1');
    expect(f.heldAtRequest).toEqual([[], []]);
  });

  it('interrupts without a stale hold when neither folder can open', async () => {
    const f = await runningFixture(); const id = await f.send();
    vi.spyOn(f.profile, 'openSession').mockRejectedValueOnce(new Error('Cannot open target.')).mockRejectedValueOnce(new Error('Cannot reopen source.'));
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    f.toolExit.resolve();
    await vi.waitFor(() => expect(f.client.getAttachment(f.session)?.state.snapshot).toMatchObject({ cwd: f.cwd, residency: 'evicted', run: { id, state: 'interrupted' } }), WAIT);
    expect(f.client.getAttachment(f.session)?.state.snapshot).not.toHaveProperty('pendingCwd');
    expect(f.contexts).toHaveLength(1);
    expect(f.store.heldRuns()).toEqual([]);
    expect(await f.registry.restore(f.session)).toBeDefined();
  });

  it('keeps already queued input and admits new steering against the reopened runtime', async () => {
    const entered = vi.fn(); const exit = gate(); const nextReply = gate();
    let turns = 0;
    const f = await runningFixture({ onStream: async () => {
      if (++turns === 2) await nextReply.promise;
    } });
    cleanups.push(exit.resolve, nextReply.resolve);
    await f.send();
    const params = { session: f.session };
    expect(await f.client.request('steer', { text: 'steering saved by move' }, params)).toMatchObject({ outcome: 'accepted', result: { itemId: expect.any(String) } });
    const open = f.profile.openSession.bind(f.profile);
    vi.spyOn(f.profile, 'openSession').mockImplementation(async request => {
      if (request.resources.cwd === f.target) { entered(); await exit.promise; }
      return open(request);
    });
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    f.toolExit.resolve();
    await vi.waitFor(() => expect(entered, 'replacement runtime did not start opening').toHaveBeenCalledOnce(), WAIT);
    expect(f.store.heldRuns()[0]?.queue).toEqual([expect.objectContaining({ kind: 'steer', message: expect.objectContaining({ role: 'user', content: [{ type: 'text', text: 'steering saved by move' }] }) })]);
    expect(await f.client.request('session.move.cancel', {}, params)).toMatchObject({ outcome: 'accepted' });
    expect(await f.move(f.cwd)).toMatchObject({ outcome: 'accepted', result: { state: 'moved' } });
    const restoring = vi.spyOn(f.registry, 'restore');
    const steering = f.client.request('steer', { text: 'steering during the move' }, params);
    await vi.waitFor(() => expect(restoring, 'steer did not reach the daemon').toHaveBeenCalledWith(f.session), WAIT);
    exit.resolve();
    await vi.waitFor(() => expect(turns, 'continued model request did not start').toBe(2), WAIT);
    let response: Awaited<typeof steering> | undefined;
    void steering.then(value => { response = value; });
    await vi.waitFor(() => expect(response, 'steer did not queue in the replacement runtime').toMatchObject({ outcome: 'accepted', result: { itemId: expect.any(String) } }), WAIT);
    nextReply.resolve(); await expectIdle(f, f.client, 'steering during the move');
    const snapshot = f.client.getAttachment(f.session)!.state.snapshot!;
    expect(snapshot.cwd).toBe(f.target);
    expect(snapshot).not.toHaveProperty('pendingCwd');
    expect(snapshot.queue).toEqual([]);
    const history = snapshot.history.entries;
    expect(history.filter(message => message.role === 'user' && JSON.stringify(message.content).includes('steering saved by move'))).toHaveLength(1);
    expect(history.filter(message => message.role === 'user' && JSON.stringify(message.content).includes('steering during the move'))).toHaveLength(1);
    expect(f.store.heldRuns()).toEqual([]);
  });

  it('uses the agent’s prepared extension paths for a pending move and drops them without preparation', async () => {
    const f = await runningFixture(); await f.send();
    const instructions = 'Keep these instructions.';
    const path = join(f.target, 'extension.ts'); await writeFile(path, 'export default () => {};');
    const prepare = vi.fn(async (cwd: string) => ({ cwd, extensionPaths: [path] }));
    const { title, state, residency } = f.store.sessionMetadata(f.session);
    f.registry.projection(f.session).publish({ type: 'metadata.updated', title, state, residency }, { profile: { instructions } });
    expect(await f.registry.requestMove(f.session, f.target, 'agent', prepare)).toBe('pending');
    expect(prepare).toHaveBeenCalledExactlyOnceWith(f.target);
    f.toolExit.resolve(); await expectIdle(f, f.client, 'continued answer');
    expect(f.store.sessionMetadata(f.session).profile).toEqual({ instructions, extensionPaths: [path] });
    expect(f.client.getAttachment(f.session)?.state.snapshot?.history.entries).toContainEqual(expect.objectContaining({ customType: 'felan.session-moved.v1', details: expect.objectContaining({ by: 'agent' }) }));
    expect(await f.registry.requestMove(f.session, f.cwd, 'agent')).toBe('moved');
    expect(f.store.sessionMetadata(f.session)).toMatchObject({ cwd: f.cwd, title, state, residency, profile: { instructions } });
    expect(f.store.sessionMetadata(f.session).profile).not.toHaveProperty('extensionPaths');
    expect(prepare).toHaveBeenCalledOnce();
  });

  it('keeps a child running in its old folder and delivers completion to the new root after the handoff', async () => {
    const parentOpening = gate(); const openExit = gate(); const childStarted = gate(); const childExit = gate();
    const delivered: Array<{ id: string; cwd: string }> = [];
    const childCwds: string[] = [];
    const f = await runningFixture({ respond: context => {
      const child = JSON.stringify(context.messages).includes('child move fixture');
      const first = !context.messages.some(message => message.role === 'assistant');
      if (child && first) return [{ type: 'toolCall', id: 'tool-child-wait', name: 'child_wait', arguments: {} }];
      if (first) return [{ type: 'toolCall', id: 'tool-wait', name: 'wait', arguments: {} }];
      return [{ type: 'text', text: child ? 'child finished' : 'continued answer' }];
    }, extension: pi => {
      pi.registerTool({ name: 'child_wait', label: 'child_wait', description: 'Keeps a child at its first step.', parameters: Type.Object({}),
        async execute(_id, _params, _signal, _update, ctx) {
          childCwds.push(ctx.cwd); childStarted.resolve(); await childExit.promise;
          return { content: [{ type: 'text', text: `child waited in ${ctx.cwd}` }], details: {} };
        } });
    } });
    cleanups.push(openExit.resolve, childExit.resolve);
    await f.send();
    f.registry.executionHost(f.session).attachParent({ deliverCompletion: async notice => {
      delivered.push({ id: notice.executionId, cwd: f.cwd }); return 'delivered';
    } });
    const child = await f.registry.executionHost(f.session).spawnSession({ prompt: 'child move fixture', description: 'child step', label: 'general',
      model: { provider: 'offline', id: 'fixture' }, notifyOnCompletion: true });
    if (!child.ok) throw new Error(child.error.message);
    const childId = child.value.executionId;
    await childStarted.promise;
    const childBinding = f.registry.binding(childId);
    const open = f.profile.openSession.bind(f.profile);
    vi.spyOn(f.profile, 'openSession').mockImplementation(async request => {
      if (request.resources.cwd !== f.target) return open(request);
      parentOpening.resolve(); await openExit.promise;
      const binding = await open(request);
      return { ...binding, activate: async () => {
        await binding.activate?.();
        f.registry.executionHost(f.session).attachParent({ deliverCompletion: async notice => {
          delivered.push({ id: notice.executionId, cwd: binding.agentRuntime.cwd });
          await binding.runtime.session.sendCustomMessage({ customType: 'fixture.child-completed', content: notice.summary!, display: true }, { triggerTurn: false });
          return 'delivered';
        } });
      } };
    });
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    f.toolExit.resolve(); await parentOpening.promise;
    expect(f.registry.binding(childId)).toBe(childBinding);
    expect(f.store.sessionMetadata(childId)).toMatchObject({ cwd: f.cwd, run: { state: 'running' } });
    childExit.resolve();
    await vi.waitFor(() => expect(f.store.sessionMetadata(childId).execution).toMatchObject({ outcome: 'completed', completionPending: true }), WAIT);
    expect(delivered).toEqual([]);
    openExit.resolve();
    await expectIdle(f, f.client, 'child finished');
    await vi.waitFor(() => expect(f.store.sessionMetadata(childId).execution?.completionPending).toBe(false), WAIT);
    expect(childCwds).toEqual([f.cwd]);
    expect(delivered).toEqual([{ id: childId, cwd: f.target }]);
    expect(f.registry.binding(childId)).toBe(childBinding);
  });

  it.each([
    ['close', 'pending'], ['close', 'moving'], ['session.delete', 'pending'], ['session.delete', 'moving'],
  ] as const)('%s settles a %s move without leaking the hold or transcript claim', async (operation, phase) => {
    const f = await runningFixture(); await f.send();
    const entered = gate(); const exit = gate(); cleanups.push(exit.resolve);
    const closeStarted = gate(); const close = f.registry.close.bind(f.registry);
    vi.spyOn(f.registry, 'close').mockImplementation(id => { closeStarted.resolve(); return close(id); });
    const open = f.profile.openSession.bind(f.profile);
    vi.spyOn(f.profile, 'openSession').mockImplementation(async request => {
      if (request.resources.cwd === f.target) { entered.resolve(); await exit.promise; }
      return open(request);
    });
    const piPath = f.store.sessionMetadata(f.session).piPath;
    expect(await f.move()).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    if (phase === 'moving') { f.toolExit.resolve(); await entered.promise; expect(f.store.heldRuns()).toHaveLength(1); }
    const response = f.client.request(operation, {}, { session: f.session });
    await closeStarted.promise; exit.resolve();
    expect(await response).toMatchObject({ outcome: 'accepted' });
    expect(f.store.heldRuns()).toEqual([]);
    expect(f.registry.binding(f.session)).toBeUndefined();
    expect(f.contexts).toHaveLength(1);
    const row = f.store.sessionMetadata(f.session);
    expect(row).toMatchObject({ state: 'closed', residency: 'evicted', cwd: f.cwd });
    expect(f.client.getAttachment(f.session)?.state.snapshot?.pendingCwd).toBeUndefined();
    if (operation === 'close') expect(await f.registry.restore(f.session)).toHaveProperty('sessionId', f.session);
    else {
      expect(row.deletedAt).toBeDefined();
      await expect(stat(piPath)).rejects.toMatchObject({ code: 'ENOENT' });
    }
  });
});

describe('daemon session moves', { timeout: 20_000 }, () => {
  it.each(['ready', 'late'] as const)('moves an attached idle session when Git is %s, preserves its transcript, and reads the destination with the next tool call', async gitTiming => {
    const contexts: Context[] = [];
    const f = await fixture({ respond: context => {
      contexts.push(structuredClone(context));
      if (contexts.length === 2) return [{ type: 'toolCall', id: 'tool-read', name: 'read', arguments: { path: 'tracked.txt' } }];
      return [{ type: 'text', text: `answer ${contexts.length}` }];
    } });
    await initGit(f.cwd);
    const target = join(f.directory, 'linked');
    await git(f.cwd, 'worktree', 'add', '-b', 'fix/read', '--', target);
    await writeFile(join(f.cwd, 'tracked.txt'), 'content that must stay in the old checkout\n');

    await f.registry.sessionGit.refresh(f.session);
    const enteredGit = gate(); const releaseGit = gate();
    if (gitTiming === 'late') {
      const exec = HostAgentRuntime.prototype.exec;
      const spy = vi.spyOn(HostAgentRuntime.prototype, 'exec').mockImplementation(async function (this: HostAgentRuntime, command, args, options) {
        if (command === 'git' && options?.cwd === target && args.includes('--show-toplevel')) {
          enteredGit.resolve();
          await releaseGit.promise;
        }
        return exec.call(this, command, args, options);
      });
      cleanups.push(() => spy.mockRestore(), releaseGit.resolve);
    } else {
      const send = AgentSession.prototype.sendCustomMessage;
      const spy = vi.spyOn(AgentSession.prototype, 'sendCustomMessage').mockImplementation(async function (this: AgentSession, message, options) {
        if (message.customType === 'felan.session-moved.v1') {
          const { sessionId, agentRuntime } = f.registry.binding(f.session)!;
          await f.registry.sessionGit.bind(sessionId, f.store.sessionMetadata(sessionId).cwd, agentRuntime);
        }
        return send.call(this, message, options);
      });
      cleanups.push(() => spy.mockRestore());
    }

    const client = await f.connect({ native: true });
    const nativeEvents: unknown[] = [];
    client.subscribePresentation(event => nativeEvents.push(event.presentationEvent.data));
    expect(await client.attach(f.session)).toMatchObject({ outcome: 'accepted' });
    expect(await client.request('prompt', { text: 'Original prompt' }, { session: f.session })).toMatchObject({ outcome: 'accepted' });
    await expectIdle(f, client, 'answer 1');
    const nativeBefore = nativeEvents.length;
    const attachment = client.getAttachment(f.session)!.state;
    const statuses: Array<string | undefined> = [];
    client.subscribe(() => statuses.push(client.getAttachment(f.session)?.state.status));
    const events: Array<{ rev: number; change: KnownSessionChange }> = [];
    f.registry.subscribe(f.session, event => { if ('change' in event) events.push(event as typeof events[number]); });
    const old = f.store.session(f.session);
    const originalTranscript = await readFile(old.piPath, 'utf8');

    expect(await client.request('session.move', { cwd: target }, { session: f.session })).toMatchObject({ outcome: 'accepted', result: { state: 'moved' } });
    const moved = f.registry.binding(f.session)!;
    expect(moved).not.toBe(f.root);
    expect(moved.resources.cwd).toBe(target);
    expect(moved.agentRuntime.cwd).toBe(target);
    expect(moved.runtime.session.sessionManager.getCwd()).toBe(target);
    expect(moved.runtime.session.sessionManager.getSessionFile()).toBe(old.piPath);
    expect(f.store.session(f.session)).toMatchObject({ cwd: target, run: old.run, state: 'open', residency: 'warm' });
    expect(await client.request('sessions.list', { cwd: target })).toMatchObject({ outcome: 'accepted', result: { entries: [{ session: f.session, cwd: target }] } });
    expect(await client.request('sessions.list', { cwd: f.cwd })).toMatchObject({ outcome: 'accepted', result: { entries: [] } });

    const notice = `Notice from the session host: the user moved this session to ${target} on branch fix/read. Your tools now run there. The session was in ${f.cwd} on branch main, which has 1 uncommitted change.`;
    const details = { by: 'user', from: { cwd: f.cwd, branch: 'main' }, to: { cwd: target, branch: 'fix/read', worktree: true } };
    const written = await readFile(old.piPath, 'utf8');
    expect(written.startsWith(originalTranscript)).toBe(true);
    expect(written.trimEnd().split('\n').at(-1)).toMatch(/felan\.session-moved\.v1/u);
    expect(JSON.parse(written.trimEnd().split('\n').at(-1)!)).toMatchObject({ type: 'custom_message', customType: 'felan.session-moved.v1', content: notice, display: true, details });
    const projected = { role: 'custom', customType: 'felan.session-moved.v1', details, content: [{ type: 'text', text: notice }] };
    const state = client.getAttachment(f.session)?.state;
    expect(state?.snapshot).toMatchObject({ cwd: target, run: old.run, revision: f.store.sessionMetadata(f.session).revision });
    expect(state?.snapshot?.history.entries.at(-1)).toMatchObject(projected);
    expect(state?.snapshot).not.toHaveProperty('pendingCwd');
    expect(state?.status).toBe('live');
    expect(statuses.every(status => status === 'live')).toBe(true);
    expect(f.registry.attachmentCount(f.session)).toBe(1);
    expect(nativeEvents.length).toBeGreaterThan(nativeBefore);
    expect(nativeEvents.slice(nativeBefore).some(event => JSON.stringify(event).includes('felan.session-moved.v1'))).toBe(true);
    expect(contexts).toHaveLength(1);
    expect(events.map(event => event.rev)).toEqual(events.map((_, i) => attachment.snapshot!.revision + i + 1));
    expect(events.filter(event => event.change.type === 'run.updated').map(event => event.change)).toEqual([{ type: 'run.updated', run: old.run }]);
    const expectedGit = { repository: true, branch: 'fix/read', worktree: true };
    expect(events.filter(event => event.change.type === 'git.updated')).toEqual([]);
    expect(events.map(event => event.change).slice(-3)).toEqual([
      { type: 'message.completed', message: expect.objectContaining(projected) },
      { type: 'branch.updated', branch: state!.snapshot!.branch, history: expect.any(Object) },
      { type: 'cwd.updated', cwd: target, ...(gitTiming === 'ready' ? { git: expectedGit } : {}) },
    ]);
    if (gitTiming === 'late') {
      expect(state?.snapshot?.git).toBeUndefined();
      await enteredGit.promise;
      releaseGit.resolve();
      await f.registry.sessionGit.bind(f.session, moved.resources.cwd, moved.agentRuntime);
      expect(events.at(-1)).toEqual({ v: 1, session: f.session, rev: state!.snapshot!.revision + 1, change: { type: 'git.updated', git: expectedGit } });
    }
    await vi.waitFor(() => expect(client.getAttachment(f.session)?.state.snapshot?.git).toEqual(expectedGit), WAIT);

    expect(await client.request('prompt', { text: 'Read tracked.txt' }, { session: f.session })).toMatchObject({ outcome: 'accepted' });
    await expectIdle(f, client, 'answer 3');
    expect(JSON.stringify(contexts[1]!.messages)).toContain(serialized(notice));
    expect(JSON.stringify(contexts[2]!.messages)).toContain('content in the worktree');
    expect(JSON.stringify(contexts[2]!.messages)).not.toContain('content that must stay in the old checkout');
  });

  it('restores an evicted session, moves without starting a turn, and restores from the stored cwd again', async () => {
    const f = await fixture(); const target = join(f.directory, 'outside-git'); await mkdir(target);
    expect(await f.registry.evictIdle()).toContain(f.session);
    const opening = vi.spyOn(f.profile, 'openSession');
    const move = requestId();
    f.store.admit({ v: 1, id: move, op: 'session.move', session: f.session, params: { cwd: target } }, 'client');
    await expect(f.registry.moveAdmitted(move, f.session, target, 'agent')).resolves.toEqual({ state: 'moved' });
    expect(opening.mock.calls.map(([request]) => request.resources.cwd)).toEqual([f.cwd, target]);
    expect(f.store.session(f.session)).toMatchObject({ cwd: target, run: { state: 'idle' } });
    expect(await f.registry.evictIdle()).toContain(f.session);
    const client = await f.connect();
    const result = await client.attach(f.session);
    expect(result).toMatchObject({ outcome: 'accepted', result: { snapshot: { cwd: target, history: { entries: [{
      role: 'custom', customType: 'felan.session-moved.v1', details: { by: 'agent', from: { cwd: f.cwd }, to: { cwd: target, worktree: false } },
      content: [{ type: 'text', text: `Notice from the session host, not from the user: this session now runs in ${target}, as you asked. Your tools now run there. The session was in ${f.cwd}.` }],
    }] } } } });
    expect(f.registry.binding(f.session)?.runtime.session.sessionManager.getHeader()).toEqual(f.root.runtime.session.sessionManager.getHeader());
  });

  it('accepts a canonical same-folder move and cancel without reopening or changing the transcript', async () => {
    const prepareRoot = vi.fn<NonNullable<SessionServerOptions['prepareRoot']>>();
    const f = await fixture({ prepareRoot }); const client = await f.connect();
    const alias = join(f.directory, 'alias'); await symlink(f.cwd, alias, process.platform === 'win32' ? 'junction' : 'dir');
    const { piPath, revision, updatedAt, ...old } = f.store.session(f.session);
    const bytes = await readFile(piPath);
    const params = { session: f.session };
    expect(await client.request('session.move', { cwd: alias }, params)).toMatchObject({ outcome: 'accepted', result: { state: 'moved' } });
    expect(await client.request('session.move.cancel', {}, params)).toMatchObject({ outcome: 'accepted', result: {} });
    const { updatedAt: checkpointAt, ...current } = f.store.session(f.session);
    expect(current).toEqual({ ...old, piPath, revision: revision + 2 });
    expect(checkpointAt).toBeGreaterThanOrEqual(updatedAt);
    expect(f.registry.binding(f.session)).toBe(f.root);
    expect(await readFile(piPath)).toEqual(bytes);
    expect(prepareRoot).not.toHaveBeenCalled();
  });

  it('rejects a child, a missing folder, and a file without disturbing the current runtime', async () => {
    const f = await fixture(); const client = await f.connect();
    const child = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, parentSessionId: f.session, rootSessionId: f.session });
    const folder = join(f.directory, 'target'); const file = join(f.directory, 'file');
    await mkdir(folder); await writeFile(file, 'not a directory');
    expect(await client.request('session.move', { cwd: folder }, { session: child.sessionId })).toMatchObject({ outcome: 'rejected', error: { code: 'unavailable', message: 'Only root sessions can move.' } });
    expect(await client.request('session.move', { cwd: join(f.directory, 'missing') }, { session: f.session })).toMatchObject({ outcome: 'rejected', error: { code: 'not_found' } });
    expect(await client.request('session.move', { cwd: file }, { session: f.session })).toMatchObject({ outcome: 'rejected', error: { code: 'invalid_request' } });
    expect(f.registry.binding(f.session)).toBe(f.root);
    expect(f.registry.binding(child.sessionId)).toBe(child);
    expect(f.store.session(f.session).cwd).toBe(f.cwd);
  });

  it('moves at idle when an in-flight turn ends without tool calls', async () => {
    const entered = gate(); const release = gate();
    const stream = vi.fn(async () => { entered.resolve(); await release.promise; });
    const f = await fixture({ onStream: stream });
    cleanups.push(release.resolve);
    const client = await f.connect(); await client.attach(f.session);
    const target = join(f.directory, 'target'); await mkdir(target);
    expect(await client.request('prompt', { text: 'Held until released' }, { session: f.session })).toMatchObject({ outcome: 'accepted' });
    await entered.promise;
    const id = f.store.sessionMetadata(f.session).run.id;
    expect(await client.request('session.move', { cwd: target }, { session: f.session })).toMatchObject({ outcome: 'accepted', result: { state: 'pending' } });
    expect(client.getAttachment(f.session)?.state.snapshot).toMatchObject({ cwd: f.cwd, pendingCwd: target, run: { id, state: 'running' } });
    expect(f.registry.binding(f.session)).toBe(f.root);
    expect(f.store.session(f.session).cwd).toBe(f.cwd);
    const diagnostic = vi.fn(); f.registry.options.onDiagnostic = diagnostic;
    release.resolve();
    await expectIdle(f, client, 'felan.session-moved.v1').catch(cause => {
      const stored = f.store.sessionMetadata(f.session);
      const live = client.getAttachment(f.session)?.state.snapshot;
      const failure = diagnostic.mock.calls.find(([event]) => event.scope === 'registry' && event.session === f.session)?.[0].error;
      throw new Error(`Move notice missing. Stored cwd ${stored.cwd} at revision ${stored.revision}; client cwd ${live?.cwd} at revision ${live?.revision}.`,
        { cause: failure ?? cause });
    });
    const snapshot = client.getAttachment(f.session)!.state.snapshot!;
    expect(snapshot).toMatchObject({ cwd: target, run: { id, state: 'idle' } });
    expect(snapshot).not.toHaveProperty('pendingCwd');
    expect(JSON.stringify(snapshot.history.entries.at(-1))).not.toContain('Continue the task.');
    expect(stream).toHaveBeenCalledOnce();
  });

  it('restores the original folder and its profile when the replacement fails to activate', async () => {
    const f = await fixture(); const client = await f.connect(); await client.attach(f.session);
    const target = join(f.directory, 'cannot-open'); await mkdir(target);
    const originalOpen = f.profile.openSession.bind(f.profile);
    const old = { instructions: 'Keep my instructions.' };
    f.registry.projection(f.session).publish({ type: 'metadata.updated', title: '', state: 'open', residency: 'warm' }, { profile: old });
    const opening = vi.spyOn(f.profile, 'openSession').mockImplementation(async request => {
      const binding = await originalOpen(request);
      return request.resources.cwd === target ? { ...binding, activate: async () => { throw new Error('Fixture refuses destination activation.'); } } : binding;
    });
    const statuses: Array<string | undefined> = [];
    client.subscribe(() => statuses.push(client.getAttachment(f.session)?.state.status));
    const events: KnownSessionChange[] = [];
    f.registry.subscribe(f.session, event => { if ('change' in event) events.push(event.change as KnownSessionChange); });
    expect(await client.request('session.move', { cwd: target }, { session: f.session })).toMatchObject({ outcome: 'rejected', error: {
      code: 'unavailable', message: `Could not open the session in ${target}: Fixture refuses destination activation.`,
    } });
    expect(opening.mock.calls.map(([request]) => request.resources.cwd)).toEqual([target, f.cwd]);
    expect(f.store.session(f.session)).toMatchObject({ cwd: f.cwd, profile: old, state: 'open', residency: 'warm' });
    expect(f.registry.binding(f.session)?.agentRuntime.cwd).toBe(f.cwd);
    expect(events.filter(event => event.type === 'cwd.updated')).toEqual([{ type: 'cwd.updated', cwd: f.cwd }]);
    expect(events.some(event => event.type === 'message.completed')).toBe(false);
    expect(await client.request('prompt', { text: 'Usable after failed move' }, { session: f.session })).toMatchObject({ outcome: 'accepted' });
    await expectIdle(f, client, 'done');
    expect(statuses.every(status => status === 'live')).toBe(true);
  });

  it('replaces only the prepared extension paths and drops project extensions for an untrusted destination', async () => {
    const allowed = new Map<string, string[]>();
    const prepareRoot = vi.fn<NonNullable<SessionServerOptions['prepareRoot']>>(async ({ cwd }) => ({ cwd, extensionPaths: allowed.get(cwd) ?? [] }));
    const f = await fixture({ prepareRoot, broker: { interactionKinds: ['select'], dispatch: () => { throw new Error('Unexpected interaction'); } } });
    await initGit(f.cwd);
    const target = join(f.directory, 'linked'); await git(f.cwd, 'worktree', 'add', '-b', 'trusted', '--', target);
    const untrusted = join(f.directory, 'untrusted');
    for (const cwd of [f.cwd, target, untrusted]) {
      const dir = join(cwd, '.pi', 'extensions'); await mkdir(dir, { recursive: true });
      const module = join(dir, 'extension.ts'); await writeFile(module, 'export default () => {};');
      if (cwd !== untrusted) allowed.set(cwd, [module]);
    }
    const client = await f.connect({ select: true });
    const instructions = 'Keep these instructions.';
    const created = await client.request('sessions.create', { cwd: f.cwd, instructions });
    if (created.outcome !== 'accepted') throw new Error(JSON.stringify(created));
    const session = created.result.sessionId;
    expect(f.store.session(session).profile).toEqual({ extensionPaths: allowed.get(f.cwd), instructions });
    const opening = vi.spyOn(f.profile, 'openSession');
    expect(await client.request('session.move', { cwd: target }, { session })).toMatchObject({ outcome: 'accepted' });
    expect(f.store.session(session).profile).toEqual({ extensionPaths: allowed.get(target), instructions });
    expect(opening).toHaveBeenLastCalledWith(expect.objectContaining({ extensionPaths: allowed.get(target), instructions }));
    expect(await client.request('session.move', { cwd: untrusted }, { session })).toMatchObject({ outcome: 'accepted' });
    expect(f.store.session(session).profile).toEqual({ instructions });
    expect(opening.mock.lastCall?.[0]).not.toHaveProperty('extensionPaths');
    expect(prepareRoot.mock.calls.map(([request]) => request)).toEqual([{ cwd: f.cwd }, { cwd: target }, { cwd: untrusted }]);
    expect(prepareRoot.mock.calls.map(([, caller]) => caller.recipient)).toEqual(Array(3).fill(client.capabilities?.attachmentId));
  });

  it('keeps the original stored cwd and leaves the runtime evicted if neither folder reopens', async () => {
    const f = await fixture(); const client = await f.connect(); await client.attach(f.session);
    const target = join(f.directory, 'cannot-open'); await mkdir(target);
    const bytes = await readFile(f.store.session(f.session).piPath);
    vi.spyOn(f.profile, 'openSession').mockRejectedValueOnce(new Error('Cannot open destination.')).mockRejectedValueOnce(new Error('Cannot open source.'));
    const changes: string[] = [];
    f.registry.subscribe(f.session, event => { if ('change' in event) changes.push(event.change.type); });
    expect(await client.request('session.move', { cwd: target }, { session: f.session })).toMatchObject({ outcome: 'rejected', error: {
      code: 'unavailable', message: `Could not open the session in ${target}: Cannot open destination. The previous folder could not be reopened.`,
    } });
    expect(f.registry.binding(f.session)).toBeUndefined();
    expect(f.store.session(f.session)).toMatchObject({ cwd: f.cwd, state: 'open', residency: 'evicted' });
    expect(client.getAttachment(f.session)?.state.snapshot).toMatchObject({ cwd: f.cwd, residency: 'evicted' });
    expect(changes).toContain('cwd.updated');
    expect(changes).not.toContain('message.completed');
    expect(await readFile(f.store.session(f.session).piPath)).toEqual(bytes);
  });

  it('keeps cwd on existing process records and gives new processes the replacement runtime cwd', async () => {
    const f = await fixture(); const client = await f.connect(); await client.attach(f.session);
    const explicit = join(f.cwd, 'subdir'); const target = join(f.directory, 'target'); await mkdir(explicit); await mkdir(target);
    const first = await f.root.agentRuntime.processes!.startShell('printf first', { cwd: explicit });
    await vi.waitFor(async () => expect(await first.read(0, { maxBytes: 32 })).toMatchObject({ running: false }));
    const old = f.store.resources(f.session)[0]!;
    expect(old.cwd).toBe(explicit);
    expect(await client.request('session.move', { cwd: target }, { session: f.session })).toMatchObject({ outcome: 'accepted' });
    const newProcess = await f.registry.binding(f.session)!.agentRuntime.processes!.startShell('printf second');
    await vi.waitFor(async () => expect(await newProcess.read(0, { maxBytes: 32 })).toMatchObject({ running: false }));
    const rows = f.store.resources(f.session);
    expect(rows.find(row => row.id === old.id)?.cwd).toBe(explicit);
    const current = rows.find(row => row.id !== old.id)!;
    expect(current.cwd).toBe(target);
    const processes = expect.arrayContaining([expect.objectContaining({ id: old.id, cwd: explicit }), expect.objectContaining({ id: current.id, cwd: target })]);
    expect(await client.request('processes.list', { root: f.session }, { session: f.session })).toMatchObject({ outcome: 'accepted', result: { entries: processes } });
    expect(f.registry.projection(f.session).snapshot().processes).toEqual(processes);
  });

  it('advertises move and worktree commands and lists, creates, and removes worktrees through IPC', async () => {
    const f = await fixture(); await initGit(f.cwd); const client = await f.connect();
    expect(client.capabilities?.operations).toEqual(expect.arrayContaining(['session.move', 'session.move.cancel', 'host.worktrees.list', 'host.worktrees.create', 'host.worktrees.remove']));
    const alias = join(f.directory, 'alias'); await symlink(f.cwd, alias, process.platform === 'win32' ? 'junction' : 'dir');
    const dir = f.owner.target.agentDir;
    const path = join(dir, 'worktrees', basename(f.cwd), 'fix-branch');
    const branch = 'fix/branch';
    const params = { cwd: alias, branch, startFrom: 'main' };
    expect(await client.request('host.worktrees.list', { cwd: f.directory })).toMatchObject({ outcome: 'accepted', result: { entries: [] } });
    expect(await f.server.submitRemote({ v: 1, id: requestId(), op: 'host.worktrees.create', params }, { command: 'remote', user: 'user' })).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
    const managed = join(dir, 'worktrees'); const redirected = join(managed, basename(f.cwd));
    const other = join(dir, 'not-worktrees'); await mkdir(other); await mkdir(managed);
    await symlink(other, redirected, process.platform === 'win32' ? 'junction' : 'dir');
    expect(await client.request('host.worktrees.create', params)).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
    await expect(stat(join(other, 'fix-branch'))).rejects.toMatchObject({ code: 'ENOENT' });
    await unlink(redirected);
    expect(await client.request('host.worktrees.create', params)).toMatchObject({ outcome: 'accepted', result: { path, branch, created: true } });
    expect(await client.request('host.worktrees.create', params)).toMatchObject({ outcome: 'accepted', result: { path, branch, created: false } });
    expect(await client.request('host.worktrees.list', { cwd: path })).toMatchObject({ outcome: 'accepted', result: { root: f.cwd, entries: [
      { path: f.cwd, main: true, branch: 'main' }, { path, main: false, branch },
    ] } });
    expect(await client.request('host.worktrees.remove', { cwd: alias, path: alias })).toMatchObject({ outcome: 'rejected', error: { code: 'invalid_request' } });
    const remove = { cwd: alias, path };
    expect(await f.server.submitRemote({ v: 1, id: requestId(), op: 'host.worktrees.remove', params: remove }, { command: 'remote', user: 'user' })).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
    await writeFile(join(path, 'untracked.txt'), 'keep without force');
    expect(await client.request('host.worktrees.remove', remove)).toMatchObject({ outcome: 'accepted', result: { removed: false, dirty: true } });
    expect(await client.request('host.worktrees.remove', { ...remove, force: true })).toMatchObject({ outcome: 'accepted', result: { removed: true } });
    await expect(stat(path)).rejects.toMatchObject({ code: 'ENOENT' });
    expect(await git(f.cwd, 'branch', '--list', '--format=%(refname:short)', branch)).toBe(branch);
  });
});

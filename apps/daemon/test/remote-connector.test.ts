import { afterEach, describe, expect, it, vi } from 'vitest';
import { JsonLineDecoder, PROTOCOL_VERSION, PUBLICATION_LIMITS, ROW_SCHEMA_VERSION, encodeFrame, parsePublishedEvent, parsePublishedSession, type HostRegistration, type KnownSessionChange, type PublishedEvent, type PublishedSession, type RemoteCommandOutcome, type TextStreamEvent } from '@felan-ai/session-protocol';
import { execFile } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { HostAgentRuntime, type AgentRuntime } from '@felan-ai/agent-core';
import type { Process } from '@felan-ai/session-protocol';
import { SessionClient } from '../../felan/src/client/client.js';
import { RemoteConnector, type ConnectorPlatform, type ConnectorTokenSource, type RemoteConnectorOptions } from '../src/remote/connector.js';
import type { LoadedSkill, ProjectionOutput } from '../src/daemon/projection.js';
import { HostTokenExchangeError, type HostTokenInfo } from '../src/remote/token.js';
import { PlatformError, parsePlatformError, type ClaimedCommand } from '../src/remote/platform.js';
import type { RemoteClock, TimerHandle } from '../src/remote/backoff.js';
import { connectLocalIpc } from '../src/daemon/ipc.js';
import { protocolTarget } from '../src/daemon/target.js';
import { SessionServer } from '../src/daemon/server.js';
import { DaemonControlStore } from '../src/daemon/control-store.js';
import { SessionRegistry } from '../src/daemon/registry.js';
import { TestHostConfiguration } from './fixtures/host-services.js';
import { serverFixture, startedSession, requestId, now } from './fixtures/server.js';
import { createTestSessionRuntime } from './fixtures/session-runtime.js';
import { offlineModel } from './fixtures/registry.js';
import { RemoteStorageError } from '../src/remote/state.js';
import { RemoteOutbox, RemoteOutboxCapacityError } from '../src/remote/outbox.js';
import { OrderedAdmission } from '../src/daemon/admission.js';
import * as content from '../src/remote/content.js';
import * as batch from '../src/remote/batch.js';

const hostA = '019a0000-0000-7000-8000-000000000001';
const hostB = '019a0000-0000-7000-8000-000000000002';
const user = '019a0000-0000-7000-8000-000000000003';
const pat = 'fln_pat_connector_fixture_secret';
const apiUrl = 'https://api.example.test';
const exec = promisify(execFile);
const git = (cwd: string, ...args: string[]) => exec('git', args, { cwd, timeout: 10_000 });
const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { vi.restoreAllMocks(); for (const dispose of cleanups.splice(0).reverse()) await dispose(); });

class Clock implements RemoteClock {
  time = now;
  jobs = new Map<TimerHandle, { at: number; run(): void }>();
  now = () => this.time;
  setTimeout(run: () => void, ms: number): TimerHandle { const id = {}; this.jobs.set(id, { at: this.time + ms, run }); return id; }
  clearTimeout(id: TimerHandle): void { this.jobs.delete(id); }
  async tick(ms = 5): Promise<void> {
    this.time += ms;
    for (let turn = 0; turn < 40; turn++) {
      await new Promise<void>(resolve => setImmediate(resolve));
      for (const [id, job] of this.jobs) if (job.at <= this.time) { this.jobs.delete(id); job.run(); }
    }
  }
}
class Token implements ConnectorTokenSource {
  failure: Error | undefined;
  constructor(public host = hostA, public userId: string | undefined = user) {}
  token = vi.fn(async () => { if (this.failure) throw this.failure; return 'host-token-not-for-status'; });
  cachedToken = () => 'host-token-not-for-status';
  current = (): HostTokenInfo => ({ expiresAt: now + 100000, refreshAt: now + 90000,
    host: { id: this.host, teamId: user, ...(this.userId ? { userId: this.userId } : {}) }, supabase: { url: 'https://db.example.test', publishableKey: 'public' } });
  onChange = () => () => {};
  invalidate = vi.fn();
  stop = vi.fn();
}
class Platform implements ConnectorPlatform {
  registration: HostRegistration[] = [];
  publications: { session: PublishedSession; events: PublishedEvent[] }[] = [];
  rows: ClaimedCommand[] = [];
  notify = () => {};
  subscribed = () => {};
  constructor(readonly remoteSeq = new Map<string, number>()) {}
  realtime = {
    subscribeCommands: vi.fn((_host: string, listener: () => void, onSubscribed?: () => void) => {
      this.notify = listener; this.subscribed = onSubscribed ?? (() => {});
      return () => { this.notify = () => {}; this.subscribed = () => {}; };
    }),
    sendText: vi.fn((_event: TextStreamEvent) => {}),
    completeText: vi.fn((_session: string, _message: string) => {}),
    discardText: vi.fn((_session: string) => {}),
  };
  register = vi.fn(async (registration: HostRegistration) => { this.registration.push(registration); });
  heartbeat = vi.fn(async () => {});
  publish = vi.fn(async (session: PublishedSession, events: PublishedEvent[]) => {
    this.publications.push({ session: parsePublishedSession(session), events: events.map(parsePublishedEvent) });
    const seq = Math.max(this.remoteSeq.get(session.session) ?? 0, events.at(-1)?.seq ?? 0);
    this.remoteSeq.set(session.session, seq); return seq;
  });
  publishTasks = vi.fn<ConnectorPlatform['publishTasks']>(async () => {});
  claim = vi.fn(async () => this.rows);
  complete = vi.fn(async (_id: string, _outcome: RemoteCommandOutcome) => { this.rows = this.rows.filter(row => row.id !== _id); });
  close = vi.fn(async () => {});
}

function largeTasks() {
  return Array.from({ length: 200 }, (_, index) => ({ id: `T-${String(index).padStart(6, '0')}`, title: 'Task', status: 'pending' as const, blockedBy: [], notes: '記'.repeat(8000) }));
}

async function fixture(options: { configured?: boolean; credential?: string; token?: Token; platform?: Platform; connector?: Partial<RemoteConnectorOptions> | ((cwd: string) => Partial<RemoteConnectorOptions>); wired?: boolean;
  session?: Pick<NonNullable<Parameters<typeof serverFixture>[0]>, 'skill' | 'extension' | 'createComposition'> } = {}) {
  const f = await serverFixture(options.session); const clock = new Clock();
  await f.registry.sessionGit.bind(f.root.sessionId, f.root.resources.cwd, f.root.agentRuntime);
  startedSession(f.root);
  const configuration = new TestHostConfiguration({ definitions: [], assertCurrent: () => f.registry.assertAdmission() });
  let connector!: RemoteConnector;
  const server = new SessionServer({ registry: f.registry, configuration, models: f.root.runtime.session.modelRuntime, version: 'test', setupNeeds: () => connector?.setupNeeds() ?? [] });
  let secret: string | undefined = options.configured === false ? undefined : options.credential ?? pat;
  const secrets = { read: vi.fn(async () => secret), write: vi.fn(async (_n: string, _k: string, value: string) => { secret = value; }), remove: vi.fn(async () => { secret = undefined; }) };
  const token = options.token ?? new Token(); const platform = options.platform ?? new Platform();
  const connectorOptions: RemoteConnectorOptions = { database: f.store.database, registry: f.registry, server, secretStorage: secrets, owner: f.owner,
    clock, heartbeatMs: 100, requestTimeoutMs: 1000, shutdownTimeoutMs: 10,
    apiUrl, tokenSource: () => token, connect: async source => { await source.token(); return platform; },
    ...(typeof options.connector === 'function' ? options.connector(f.cwd) : options.connector) };
  connector = new RemoteConnector(connectorOptions); if (options.wired !== false) server.setRemote(connector);
  cleanups.push(async () => { await connector.stop(); server.close(); await f.dispose(); });
  connector.start(); await clock.tick();
  const id = f.root.sessionId;
  const change = (title = 'changed') => {
    f.root.runtime.session.setSessionName(title);
    return f.registry.projection(id).publish({ type: 'metadata.updated', title, state: 'open', residency: 'warm' }, { title });
  };
  const createStartedSession = async (parent?: string) => {
    const binding = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: offlineModel,
      ...(parent ? { parentSessionId: parent, rootSessionId: id } : {}) });
    if (!parent) await f.registry.sessionGit.bind(binding.sessionId, binding.resources.cwd, binding.agentRuntime);
    return startedSession(binding);
  };
  return { ...f, id, clock, server, token, platform, secrets, change, createStartedSession,
    async login(credential = pat) {
      const status = await connector.configure({ action: 'login', apiUrl, credential });
      await clock.tick(); return status;
    },
    get connector() { return connector; },
    async restart(overrides: Partial<RemoteConnectorOptions> = {}) { await connector.stop(); Object.assign(connectorOptions, overrides); connector = new RemoteConnector(connectorOptions); server.setRemote(connector); connector.start(); await clock.tick(); await clock.tick(); },
  };
}

describe('RemoteConnector publication', () => {
  it('publishes one incremental Git update after an unrelated update, and none when Git stays the same', async () => {
    const f = await fixture();
    const repository = join(f.directory, 'project');
    await mkdir(repository);
    await git(repository, 'init', '--quiet', '--initial-branch=main');
    await git(repository, 'remote', 'add', 'origin', 'https://fixture-user:fixture-password@example.test/private/repo.git');
    const binding = startedSession(await f.registry.create({ cwd: repository, target: { kind: 'new' }, model: offlineModel }));
    const id = binding.sessionId;
    await f.registry.sessionGit.bind(id, binding.resources.cwd, binding.agentRuntime);
    const expected = { repository: true, branch: 'main', worktree: false };
    const { snapshot } = await f.registry.attach(id, { principal: 'test', kind: 'tui' });
    expect(snapshot.git).toEqual(expected);
    const changes: KnownSessionChange[] = [];
    f.registry.subscribe(id, event => { if ('change' in event) changes.push(event.change as KnownSessionChange); });
    const projection = f.registry.projection(id);
    f.connector.setShared(id, true); await f.clock.tick(0);
    expect(f.platform.publications.filter(item => item.session.session === id).map(item => item.session.git)).toEqual([expected]);
    f.platform.publications.length = 0;

    const entered = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    const exec = HostAgentRuntime.prototype.exec;
    const probe = vi.spyOn(HostAgentRuntime.prototype, 'exec').mockImplementation(async function (this: HostAgentRuntime, command, args, options) {
      if (command === 'git' && options?.cwd === repository && args.includes('--show-toplevel')) {
        entered.resolve();
        await release.promise;
      }
      return exec.call(this, command, args, options);
    });
    const now = performance.now.bind(performance);
    const clock = vi.spyOn(performance, 'now').mockImplementation(() => now() + 5_000);
    const update = { type: 'run.updated', run: snapshot.run } as const;
    try {
      await git(repository, 'switch', '--quiet', '-c', 'topic/next');
      projection.publish(update);
      await f.clock.tick(0);
      await entered.promise;
      expect(f.platform.publications).toMatchObject([{ session: { session: id, directory: 'project' }, events: [{ change: update }] }]);
      expect(f.platform.publications[0]!.session).not.toHaveProperty('git');
      expect(changes).toEqual([update]);

      release.resolve();
      await f.registry.sessionGit.bind(id, binding.resources.cwd, binding.agentRuntime);
      await f.clock.tick(0);
      const gitBlock = { ...expected, branch: 'topic/next' };
      expect(f.platform.publications).toHaveLength(2);
      expect(f.platform.publications[1]).toMatchObject({ session: { session: id, git: gitBlock }, events: [] });
      expect(changes).toEqual([update, { type: 'git.updated', git: gitBlock }]);
      expect(JSON.stringify(f.platform.publications)).not.toContain(repository);
      expect(JSON.stringify(f.platform.publications)).not.toContain('fixture-password');

      await f.registry.sessionGit.refresh(id);
      await f.clock.tick(0);
      expect(f.platform.publications).toHaveLength(2);
      expect(changes).toHaveLength(2);
    } finally { release.resolve(); clock.mockRestore(); probe.mockRestore(); }
  }, 20_000);

  it('publishes the branch on watch startup and after an external switch without waiting for another session event', async () => {
    const f = await fixture();
    const repository = join(f.directory, 'project');
    await mkdir(repository);
    await git(repository, 'init', '--quiet', '--initial-branch=main');
    await git(repository, '-c', 'user.name=Watch Test', '-c', 'user.email=watch@example.test', '-c', 'commit.gpgsign=false', 'commit', '--quiet', '--allow-empty', '-m', 'base');
    const binding = startedSession(await f.registry.create({ cwd: repository, target: { kind: 'new' }, model: offlineModel }));
    const { sessionId: id, agentRuntime: runtime } = binding;
    await f.registry.sessionGit.bind(id, repository, runtime);
    const { snapshot } = await f.registry.attach(id, { principal: 'test', kind: 'tui' });
    expect(snapshot.git?.branch).toBe('main');
    f.connector.setShared(id, true); await f.clock.tick(0);
    const publications = () => f.platform.publications.filter(item => item.session.session === id);
    expect(publications()).toMatchObject([{ session: { git: { branch: 'main' } } }]);
    const events: ProjectionOutput[] = [];
    const opened = Promise.withResolvers<void>();
    const switched = Promise.withResolvers<number>();
    let switchStartedAt = 0;
    const off = f.registry.subscribe(id, event => {
      events.push(event);
      if (!('change' in event) || event.change.type !== 'git.updated' || !('git' in event.change)) return;
      if (event.change.git.branch === 'before-watch') opened.resolve();
      if (event.change.git.branch === 'other') switched.resolve(performance.now() - switchStartedAt);
    });
    const commands = vi.spyOn(runtime, 'exec');
    const reads = () => commands.mock.calls.filter(([command, args]) => command === 'git' && args.includes('--absolute-git-dir')).length;
    const watch = vi.spyOn(runtime, 'watch');
    const viewer = (await f.server.getWorkspace()).subscribe(id, vi.fn());
    try {
      await git(repository, 'switch', '--quiet', '-c', 'before-watch');
      expect(reads()).toBe(0);
      expect(f.registry.sessionGit.get(id, repository)?.branch).toBe('main');
      await viewer.call('watch.start', {}, 'view');
      await opened.promise;
      await f.registry.sessionGit.bind(id, repository, runtime);
      await f.clock.tick(0);

      switchStartedAt = performance.now();
      await git(repository, 'switch', '--quiet', '-c', 'other');
      const elapsed = await switched.promise;
      console.info(`External git switch to git.updated: ${elapsed.toFixed(1)} ms`);
      await f.registry.sessionGit.bind(id, repository, runtime);
      await f.clock.tick(0);
      const gitBlock = (branch: string) => ({ repository: true, worktree: false, branch });
      expect(events).toEqual(['before-watch', 'other'].map((branch, index) => ({ v: 1, session: id, rev: snapshot.revision + index + 1,
        change: { type: 'git.updated', git: gitBlock(branch) } })));
      expect(publications().slice(1)).toMatchObject(['before-watch', 'other'].map(branch => ({ session: { git: gitBlock(branch) }, events: [] })));

      await viewer.call('watch.stop', {}, 'view');
      await f.registry.sessionGit.bind(id, repository, runtime);
      const before = reads();
      await git(repository, 'switch', '--quiet', '-c', 'after-watch');
      watch.mock.calls[0]![1]();
      await f.registry.sessionGit.bind(id, repository, runtime);
      await f.clock.tick(0);
      expect(reads()).toBe(before);
      expect(events).toHaveLength(2);
      expect(publications()).toHaveLength(3);
    } finally { off(); await viewer.close(); }
  }, 30_000);

  it('publishes Git for a distinct session cwd across watcher changes and moves', async () => {
    const runtimeCwd = '/work';
    const branches = new Map<string, string>();
    const notices = new Map<string, () => void>();
    const releaseDestination = Promise.withResolvers<void>();
    let blockedDestination: string | undefined;
    const f = await fixture({ session: { createComposition: runtimeFactory => createTestSessionRuntime({ runtimeFactory: request => {
      const runtime = runtimeFactory(request);
      const { cwd: sessionCwd } = request;
      const exec: AgentRuntime['exec'] = async (command, args, options) => {
        expect(options?.cwd).toBe(runtimeCwd);
        const result = (stdout: string, code = 0, stderr = '') => ({ stdout, code, stderr, killed: false });
        if (command === 'node') {
          expect(args.slice(3, 5)).toEqual(['root', runtimeCwd]);
          if (blockedDestination === sessionCwd) await releaseDestination.promise;
          return result(JSON.stringify(runtimeCwd));
        }
        expect(command).toBe('env');
        const branch = branches.get(sessionCwd);
        if (args.includes('--absolute-git-dir')) {
          return branch ? result(`${runtimeCwd}\n${runtimeCwd}/.git\n${runtimeCwd}/.git\n`) : result('', 128, 'not a git repository');
        }
        if (args.includes('symbolic-ref')) return result(`refs/heads/${branch}\n`);
        if (args.includes('rev-list')) return result('', 128);
        throw new Error('Unexpected Git command');
      };
      return { ...runtime, kind: 'daytona', cwd: runtimeCwd, exec, async watch(directory, notice) {
        expect(directory).toBe(runtimeCwd);
        notices.set(sessionCwd, notice);
        return () => { notices.delete(sessionCwd); };
      } };
    } }) } });
    const source = join(f.directory, 'project');
    const destination = join(f.directory, 'destination');
    await mkdir(source); await mkdir(destination);
    branches.set(source, 'cloud-branch');
    branches.set(destination, 'destination-branch');
    const initialGit = Promise.withResolvers<string>();
    const stopInitial = f.registry.sessionGit.observe(id => {
      if (f.store.sessionMetadata(id).cwd === source) initialGit.resolve(id);
    });
    cleanups.push(async () => { stopInitial(); });
    const binding = startedSession(await f.registry.create({ cwd: source, target: { kind: 'new' }, model: offlineModel }));
    const { sessionId: id } = binding;
    expect(await initialGit.promise).toBe(id);
    const gitBlock = (branch: string) => ({ repository: true, worktree: false, branch });
    expect(binding.agentRuntime.cwd).toBe(runtimeCwd);
    expect(f.registry.gitForView(id, source)).toEqual(gitBlock('cloud-branch'));
    expect(f.registry.gitForView(id, runtimeCwd)).toBeUndefined();
    const { snapshot } = await f.registry.attach(id, { principal: 'test', kind: 'tui' });
    expect(snapshot.git).toEqual(gitBlock('cloud-branch'));
    f.connector.setShared(id, true); await f.clock.tick(0);
    const publications = () => f.platform.publications.filter(item => item.session.session === id);
    expect(publications()).toMatchObject([{ session: { git: gitBlock('cloud-branch') } }]);

    const switched = Promise.withResolvers<void>();
    const movedGit = Promise.withResolvers<void>();
    const changes: unknown[] = [];
    const off = f.registry.subscribe(id, event => {
      if ('change' in event && event.change.type === 'git.updated') {
        changes.push(event.change);
        if (f.registry.sessionGit.get(id, source)?.branch === 'other') switched.resolve();
        if (f.registry.sessionGit.get(id, destination)?.branch === 'destination-branch') movedGit.resolve();
      }
    });
    const viewer = (await f.server.getWorkspace()).subscribe(id, vi.fn());
    try {
      await viewer.call('watch.start', {}, 'view');
      await f.registry.sessionGit.bind(id, source, binding.agentRuntime);
      branches.set(source, 'other');
      const notify = notices.get(source)!;
      notify();
      await switched.promise;
      await f.clock.tick(0);
      expect(changes).toEqual([{ type: 'git.updated', git: gitBlock('other') }]);
      expect(publications().slice(1)).toMatchObject([{ session: { git: gitBlock('other') }, events: [] }]);

      const refresh = vi.spyOn(f.registry.sessionGit, 'refresh');
      const move = requestId();
      f.store.admit({ v: 1, id: move, op: 'session.move', session: id, params: { cwd: destination } }, 'client');
      blockedDestination = destination;
      let guarded = 0;
      await expect(f.registry.moveAdmitted(move, id, destination, 'user', undefined, () => {
        if (f.store.request(move)?.phase !== 'dispatch_intent') return;
        guarded++;
        const before = refresh.mock.calls.length;
        notify();
        expect(refresh).toHaveBeenCalledTimes(before);
        expect(f.registry.gitForView(id, source)).toEqual(gitBlock('other'));
        expect(f.registry.gitForView(id, destination)).toBeUndefined();
      })).resolves.toEqual({ state: 'moved' });
      expect(guarded).toBeGreaterThan(0);
      expect(f.registry.binding(id)?.agentRuntime.cwd).toBe(runtimeCwd);
      expect(f.registry.gitForView(id, destination)).toBeUndefined();
      releaseDestination.resolve();
      await movedGit.promise;
      await f.clock.tick(0);
      expect(f.registry.gitForView(id, destination)).toEqual(gitBlock('destination-branch'));
      expect(f.registry.gitForView(id, source)).toBeUndefined();
      expect(publications().at(-1)?.session.git).toEqual(gitBlock('destination-branch'));
    } finally { releaseDestination.resolve(); off(); await viewer.close(); }
  }, 30_000);

  it('clears Git once on each path when a session moves outside a repository', async () => {
    const f = await fixture();
    const repository = join(f.directory, 'project');
    await mkdir(repository);
    await git(repository, 'init', '--quiet', '--initial-branch=main');
    const binding = startedSession(await f.registry.create({ cwd: repository, target: { kind: 'new' }, model: offlineModel }));
    const id = binding.sessionId;
    await f.registry.sessionGit.bind(id, binding.resources.cwd, binding.agentRuntime);
    const { snapshot } = await f.registry.attach(id, { principal: 'test', kind: 'tui' });
    expect(snapshot.git?.branch).toBe('main');
    const changes: unknown[] = [];
    f.registry.subscribe(id, event => { if ('change' in event && 'git' in event.change) changes.push(event.change.git); });
    f.connector.setShared(id, true); await f.clock.tick(0);
    const publications = () => f.platform.publications.filter(item => item.session.session === id);
    expect(publications()).toMatchObject([{ session: { git: { branch: 'main' } } }]);

    await expect(f.registry.requestMove(id, f.cwd, 'user')).resolves.toBe('moved');
    await f.registry.sessionGit.bind(id, f.store.sessionMetadata(id).cwd, f.registry.binding(id)!.agentRuntime);
    await f.clock.tick(0);
    const clear = { repository: false };
    expect(changes).toEqual([clear]);
    expect(publications().filter(({ session }) => session.git?.repository === false)).toMatchObject([{
      session: { directory: 'work', git: clear },
      events: expect.arrayContaining([expect.objectContaining({ change: expect.objectContaining({
        type: 'message.completed', message: expect.objectContaining({ customType: 'felan.session-moved.v1' }),
      }) })]),
    }]);
    expect(f.registry.projection(id).snapshot().git).toEqual(clear);
    expect(JSON.stringify(publications())).not.toContain(f.directory);

    await f.registry.sessionGit.refresh(id);
    f.registry.projection(id).publish({ type: 'run.updated', run: snapshot.run });
    await f.clock.tick(0);
    expect(changes).toEqual([clear]);
    expect(publications().at(-1)?.session).not.toHaveProperty('git');
    expect(publications().filter(({ session }) => session.git?.repository === false)).toHaveLength(1);
  }, 20_000);

  it('opens and attaches before Git finishes, then delivers Git in the local snapshot and list without reattaching', async () => {
    const f = await fixture();
    const repository = join(f.directory, 'project');
    await mkdir(repository);
    await git(repository, 'init', '--quiet', '--initial-branch=main');
    await f.server.start();
    const client = new SessionClient({ target: { kind: 'isolated', directory: f.directory, namespaceId: f.owner.target.namespaceId, storeRoots: [f.directory] },
      clientVersion: 'fixture', kind: 'headless', expected: f.owner.identity });
    cleanups.push(async () => { client.close(); });
    await client.connect();

    const entered = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    const run = HostAgentRuntime.prototype.exec;
    vi.spyOn(HostAgentRuntime.prototype, 'exec').mockImplementation(async function (this: HostAgentRuntime, command, args, options) {
      if (command === 'git' && args.includes('symbolic-ref') && options?.cwd === repository) {
        entered.resolve();
        await release.promise;
      }
      return run.call(this, command, args, options);
    });
    let ready = false;
    const opened = f.registry.create({ cwd: repository, target: { kind: 'new' }, model: offlineModel });
    void opened.then(() => { ready = true; }, () => {});
    try {
      await vi.waitFor(() => expect(ready).toBe(true), { timeout: 5_000 });
      const { sessionId } = await opened;
      await entered.promise;
      f.registry.projection(sessionId).materialize();
      const attach = await client.attach(sessionId);
      expect(attach.outcome).toBe('accepted');
      if (attach.outcome !== 'accepted') throw new Error(attach.error.message);
      const { revision, git: initial } = attach.result.snapshot;
      const attachment = client.getAttachment(sessionId)?.binding;
      expect(initial).toBeUndefined();
      release.resolve();

      const expected = { repository: true, branch: 'main', worktree: false };
      await vi.waitFor(() => expect(client.getAttachment(sessionId)).toMatchObject({ binding: attachment,
        state: { status: 'live', snapshot: { revision: revision + 1, git: expected } } }), { timeout: 5_000 });
      expect(await client.request('sessions.list', { root: sessionId })).toMatchObject({ outcome: 'accepted',
        result: { entries: [{ session: sessionId, revision: revision + 1, git: expected }] } });
    } finally { release.resolve(); await opened; }
  }, 15_000);

  it('requests a Git refresh when an agent tool finishes', async () => {
    const f = await fixture();
    const refresh = vi.spyOn(f.registry.sessionGit, 'refresh');
    const tool = { id: 'tool', message: 'message', name: 'write', output: '', truncated: false };
    const projection = f.registry.projection(f.id);
    projection.publish({ type: 'tool.updated', tool: { ...tool, state: 'running' } });
    expect(refresh).not.toHaveBeenCalled();
    projection.publish({ type: 'tool.updated', tool: { ...tool, state: 'completed' } });
    expect(refresh).toHaveBeenCalledExactlyOnceWith(f.id);
  });

  it('keeps plain-folder Git reads quiet on open, tool completion and idle', async () => {
    const f = await fixture();
    const folder = join(f.directory, 'another-folder');
    await mkdir(folder);
    const entered = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    const run = HostAgentRuntime.prototype.exec;
    const watch = vi.spyOn(HostAgentRuntime.prototype, 'watch');
    const commands = vi.spyOn(HostAgentRuntime.prototype, 'exec').mockImplementation(async function (this: HostAgentRuntime, command, args, options) {
      if (command === 'git' && options?.cwd === folder) {
        entered.resolve();
        await release.promise;
      }
      return run.call(this, command, args, options);
    });
    const session = startedSession(await f.registry.create({ cwd: folder, target: { kind: 'new' }, model: offlineModel }));
    const id = session.sessionId;
    try {
      await entered.promise;
      expect(f.registry.processes.blocksEviction(id)).toBe(false);
      const { snapshot } = await f.registry.attach(id, { principal: 'test', kind: 'tui' });
      expect(snapshot.git).toBeUndefined();
      const change = vi.fn();
      f.registry.subscribe(id, change);
      const projection = f.registry.projection(id);
      const refresh = vi.spyOn(projection, 'refresh');
      f.connector.setShared(id, true); await f.clock.tick(0);
      expect(f.platform.publications).toHaveLength(1);
      expect(f.platform.publications[0]!.session).not.toHaveProperty('git');
      const revision = f.store.sessionMetadata(id).revision;
      const refreshes = refresh.mock.calls.length;
      release.resolve();
      await f.registry.sessionGit.bind(id, session.resources.cwd, session.agentRuntime);
      await f.clock.tick(0);
      expect(f.registry.sessionGit.get(id, folder)).toBeUndefined();
      expect(f.store.sessionMetadata(id).revision).toBe(revision);
      expect(refresh).toHaveBeenCalledTimes(refreshes);
      expect(change).not.toHaveBeenCalled();
      expect(f.platform.publications).toHaveLength(1);

      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] });
      const tool = { type: 'tool.updated', tool: { id: 'tool', message: 'message', name: 'write', state: 'completed', output: '', truncated: false } } as const;
      projection.publish(tool);
      await f.registry.sessionGit.bind(id, session.resources.cwd, session.agentRuntime);
      await f.clock.tick(0);
      await vi.advanceTimersByTimeAsync(60 * 60 * 1_000);
      await f.clock.tick(0);
      expect(change.mock.calls.map(([event]) => event.change)).toEqual([tool]);
      expect(f.platform.publications).toHaveLength(2);
      expect(f.platform.publications[1]).toMatchObject({ events: [{ change: tool }] });
      expect(f.platform.publications[1]!.session).not.toHaveProperty('git');
      expect(refresh).toHaveBeenCalledTimes(refreshes);
      expect(commands.mock.calls.filter(([command, , options]) => command === 'git' && options?.cwd === folder)).toHaveLength(2);
      expect(watch).not.toHaveBeenCalled();
      expect(await f.registry.activeWork()).toBe(0);
    } finally { release.resolve(); vi.useRealTimers(); }
  });

  it('does not send a Git event or publication when a plain folder watch starts or reports a change', async () => {
    const f = await fixture();
    const { id, cwd, registry } = f;
    const runtime = f.root.agentRuntime;
    const { snapshot } = await registry.attach(id, { principal: 'test', kind: 'tui' });
    expect(snapshot.git).toBeUndefined();
    f.connector.setShared(id, true); await f.clock.tick(0);
    expect(f.platform.publications).toHaveLength(1);
    const change = vi.fn();
    const off = registry.subscribe(id, change);
    const watch = vi.spyOn(runtime, 'watch').mockResolvedValue(() => {});
    const exec = vi.spyOn(runtime, 'exec');
    const reads = () => exec.mock.calls.filter(([command, args]) => command === 'git' && args.includes('--absolute-git-dir')).length;
    const watchChanged = vi.fn();
    const viewer = (await f.server.getWorkspace()).subscribe(id, watchChanged);
    try {
      await viewer.call('watch.start', {}, 'view');
      await registry.sessionGit.bind(id, cwd, runtime);
      await writeFile(join(cwd, 'changed.txt'), 'new');
      watch.mock.calls[0]![1]();
      await registry.sessionGit.bind(id, cwd, runtime);
      await f.clock.tick(0);
      expect(watchChanged).toHaveBeenCalledExactlyOnceWith({ type: 'event', event: 'watch.changed', data: {} });
      expect(reads()).toBe(2);
      expect(change).not.toHaveBeenCalled();
      expect(registry.sessionGit.get(id, cwd)).toBeUndefined();
      expect(f.platform.publications).toHaveLength(1);
    } finally { off(); await viewer.close(); }
  }, 20_000);

  it('acknowledges later publications and retains the session record', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick(0);
    const record = f.connector.store.session(f.id); const acked = f.connector.outbox.acked(f.id);
    f.platform.publish.mockClear();
    f.change('first'); await f.clock.tick(0); f.change('second'); await f.clock.tick(0);
    expect(f.platform.publish).toHaveBeenCalledTimes(2);
    expect(f.connector.store.session(f.id)).toEqual(record);
    expect(f.connector.outbox.acked(f.id)).toBe(acked + 2); expect(f.connector.outbox.pendingCount()).toBe(0);
  });

  it('publishes same-tick changes immediately after the outbox group commit without a fixed delay', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick(0); f.platform.publish.mockClear();
    const publish = f.platform.publish.getMockImplementation()!;
    f.platform.publish.mockImplementation(async (session, events) => {
      expect(f.store.database.outbox(session.session).map(row => row.seq)).toEqual(events.map(event => event.seq));
      return publish(session, events);
    });
    const time = f.clock.now(); f.change('first'); f.change('second');
    expect(f.platform.publish).not.toHaveBeenCalled(); await f.clock.tick(0);
    expect(f.clock.now()).toBe(time); expect(f.platform.publish).toHaveBeenCalledTimes(1);
    expect(f.platform.publish.mock.calls[0]![1].map(event => event.change)).toEqual([
      expect.objectContaining({ title: 'first' }), expect.objectContaining({ title: 'second' }),
    ]);
    expect(f.connector.outbox.pendingCount()).toBe(0);
  });

  it('publishes changes received in flight in the next pass without waiting for another timer', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick(0); f.platform.publish.mockClear();
    let release!: () => void; const publish = f.platform.publish.getMockImplementation()!;
    f.platform.publish.mockImplementationOnce(async (session, events) => {
      await new Promise<void>(resolve => { release = resolve; }); return publish(session, events);
    });
    const time = f.clock.now(); f.change('in flight'); await f.clock.tick(0);
    f.change('next one'); f.change('next two'); await f.clock.tick(0);
    expect(f.platform.publish).toHaveBeenCalledTimes(1);
    release(); await new Promise<void>(resolve => setImmediate(resolve));
    expect(f.clock.now()).toBe(time); expect(f.platform.publish).toHaveBeenCalledTimes(2);
    expect(f.platform.publish.mock.calls[1]![1].map(event => event.change)).toEqual([
      expect.objectContaining({ title: 'next one' }), expect.objectContaining({ title: 'next two' }),
    ]);
    expect(f.connector.outbox.pendingCount()).toBe(0);
  });

  it('publishes at most one backlog batch before another session in each round-robin pass', async () => {
    const f = await fixture(); const other = await f.createStartedSession();
    const [backlog, live] = [f.id, other.sessionId].sort() as [string, string];
    f.connector.setShared(backlog, true); f.connector.setShared(live, true); await f.clock.tick(0); f.platform.publish.mockClear();
    f.connector.outbox.append(backlog, Array.from({ length: 1100 }, (_, index) => ({ rev: index + 1, occurredAt: now,
      change: { type: 'metadata.updated' as const, title: `backlog ${index}`, state: 'open' as const, residency: 'warm' as const } })));
    for (const id of [backlog, live]) f.registry.projection(id).publish({ type: 'metadata.updated', title: 'live', state: 'open', residency: 'warm' });
    await f.clock.tick(0);
    expect(f.platform.publish.mock.calls.map(([session]) => session.session)).toEqual([backlog, live, backlog, backlog]);
    expect(f.platform.publish.mock.calls.map(([, events]) => events.length)).toEqual([500, 1, 500, 101]);
    expect(f.connector.outbox.pendingCount()).toBe(0);
  });

  it.each([false, true])('does not forward disconnected text when configured=%s', async configured => {
    const f = await fixture({ configured, connector: { connect: async () => { throw new PlatformError('retry', 'offline'); } } });
    const publish = (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish.bind(f.registry);
    for (let offset = 0; offset < 3; offset++) publish({ v: 1, session: f.id, stream: { id: 'offline', message: 'offline-message', kind: 'text', offset }, text: 'a' });
    expect(f.platform.realtime.sendText).not.toHaveBeenCalled();
  });

  it('does not treat a deleted session as shared through its cached root', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    expect(f.connector.isShared(f.id)).toBe(true);
    const deletion = { v: 1 as const, id: requestId(), op: 'session.delete' as const, session: f.id, params: {} };
    await new OrderedAdmission(f.store).submit(deletion, f.server.principal, admitted => ({
      response: f.registry.deleteAdmitted(admitted.request.id, f.id).then(() => ({ v: 1, re: deletion.id, outcome: 'accepted', result: {} })),
    }));
    expect(f.connector.isShared(f.id)).toBe(false); expect(() => f.connector.setShared(f.id, true)).toThrow();
    expect(f.connector.status().sessions).toBe(0);
  });

  it('does not connect or record while unpaired, but remembers /remote on for login', async () => {
    const f = await fixture({ configured: false }); f.connector.setShared(f.id, true); f.change(); await f.clock.tick();
    expect(f.token.token).not.toHaveBeenCalled(); expect(f.connector.outbox.pendingCount()).toBe(0);
    expect(f.connector.store.session(f.id)).toMatchObject({ shared: true, backfilled: false });
    expect(await f.login()).toMatchObject({ configured: true });
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected' });
    expect(f.platform.publications.length).toBeGreaterThan(0);
  });

  it('backfills all history pages oldest first, then publishes contiguous live changes and trims acknowledged entries', async () => {
    const f = await fixture();
    for (let index = 0; index < 270; index++) f.root.runtime.session.sessionManager.appendMessage({ role: 'user', content: [{ type: 'text', text: `message ${index}` }], timestamp: now + index });
    f.registry.projection(f.id).refresh();
    f.connector.setShared(f.id, true); f.change('after history'); await f.clock.tick();
    const events = f.platform.publications.flatMap(row => row.events);
    const messages = events.filter(event => event.change.type === 'message.completed').slice(1);
    expect(messages).toHaveLength(270); expect(messages.map(event => event.occurredAt)).toEqual(messages.map(event => event.change.type === 'message.completed' ? event.change.message.timestamp : 0));
    expect(messages.map(event => event.change.type === 'message.completed' ? event.change.message.content[0] : undefined)).toEqual(Array.from({ length: 270 }, (_, index) => ({ type: 'text', text: `message ${index}` })));
    expect(events.map(event => event.seq)).toEqual(events.map((_, index) => index + 1));
    expect(events[271]!.change.type).toBe('model.updated'); expect(events.filter(event => event.change.type === 'metadata.updated').at(-1)!.change).toMatchObject({ title: 'after history' });
    expect(f.connector.outbox.pendingCount()).toBe(0); expect(f.connector.outbox.acked(f.id)).toBe(events.length);
    expect(f.connector.store.session(f.id)).toMatchObject({ backfilled: true, hostId: hostA });
    expect(f.platform.publications[0]!.session.directory).toBe('work');
  }, 30_000);

  it('captures first share-all observation without duplicating its message', async () => {
    const f = await fixture(); await f.connector.configure({ action: 'share', share: 'all' }); await f.clock.tick();
    const child = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: offlineModel });
    await f.clock.tick();
    expect(f.platform.publications.some(row => row.session.session === child.sessionId)).toBe(false);
    child.runtime.session.sessionManager.appendMessage({ role: 'user', content: [{ type: 'text', text: 'first' }], timestamp: now });
    f.registry.projection(child.sessionId).refresh(); await f.clock.tick();
    expect(f.platform.publications.flatMap(row => row.events).filter(event => event.session === child.sessionId && event.change.type === 'message.completed')).toHaveLength(1);
  });

  it('keeps implicit share-all decisions distinct from explicit /remote on and off', async () => {
    const f = await fixture(); await f.connector.configure({ action: 'share', share: 'all' }); await f.clock.tick();
    expect(f.connector.isShared(f.id)).toBe(true);
    await f.connector.configure({ action: 'share', share: 'on-request' }); await f.clock.tick();
    expect(f.connector.isShared(f.id)).toBe(false);
    f.connector.setShared(f.id, true); await f.clock.tick();
    await f.connector.configure({ action: 'share', share: 'all' }); f.connector.setShared(f.id, false);
    expect(f.connector.isShared(f.id)).toBe(false);
    await f.clock.tick(); const state = f.connector.store.session(f.id); await f.restart(); expect(f.connector.store.session(f.id)).toEqual(state);
  });

  it('writes shared:false exactly once, records no off-period events, and resumes without backfilling the gap', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const before = f.connector.outbox.acked(f.id);
    f.connector.setShared(f.id, false); f.change('private gap'); await f.clock.tick(); await f.clock.tick(100);
    expect(f.platform.publications.filter(row => !row.session.shared)).toHaveLength(1);
    expect(f.platform.publications.find(row => !row.session.shared)!.events).toEqual([]);
    expect(f.connector.outbox.acked(f.id)).toBe(before);
    f.connector.setShared(f.id, true); f.change('shared again'); await f.clock.tick();
    const metadata = f.platform.publications.flatMap(row => row.events).filter(event => event.change.type === 'metadata.updated');
    expect(metadata.some(event => 'title' in event.change && event.change.title === 'private gap')).toBe(false);
    expect(metadata.at(-1)!.change).toMatchObject({ title: 'shared again' });
  });

  it('children follow their root and are unshared alongside it', async () => {
    const f = await fixture();
    const child = await f.createStartedSession(f.id);
    f.connector.setShared(child.sessionId, true); await f.clock.tick();
    expect(f.connector.isShared(f.id)).toBe(true); expect(f.connector.isShared(child.sessionId)).toBe(true);
    f.connector.setShared(f.id, false); await f.clock.tick();
    expect(f.connector.isShared(child.sessionId)).toBe(false);
    expect(f.platform.publications.filter(row => !row.session.shared).map(row => row.session.session).sort()).toEqual([f.id, child.sessionId].sort());
  });

  it('defers backfill for evicted sessions until they become resident', async () => {
    const f = await fixture(); await f.registry.evictIdle();
    f.connector.setShared(f.id, true); await f.clock.tick(); expect(f.connector.outbox.pendingCount()).toBe(0);
    const binding = await f.registry.restore(f.id);
    await f.registry.sessionGit.bind(binding.sessionId, binding.resources.cwd, binding.agentRuntime);
    await f.clock.tick();
    expect(f.platform.publications.flatMap(row => row.events).some(event => event.change.type === 'model.updated')).toBe(true);
  });

  it('broadcasts text only while shared and connected and never stores it', async () => {
    const f = await fixture();
    const event: TextStreamEvent = { v: 1, session: f.id, stream: { id: 'stream', message: 'message', kind: 'text', offset: 0 }, text: 'hello ' };
    const publish = (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish.bind(f.registry);
    publish(event); expect(f.platform.realtime.sendText).not.toHaveBeenCalled();
    f.connector.setShared(f.id, true); await f.clock.tick(); const seq = f.connector.outbox.acked(f.id);
    publish(event); expect(f.platform.realtime.sendText).toHaveBeenCalledWith(event);
    publish({ ...event, stream: { ...event.stream, offset: 6 }, text: pat }); expect(JSON.stringify(f.platform.realtime.sendText.mock.calls)).not.toContain(pat);
    expect(f.connector.outbox.pendingCount()).toBe(0); expect(f.connector.outbox.acked(f.id)).toBe(seq);
    expect(f.platform.realtime.discardText).not.toHaveBeenCalled();
    f.connector.setShared(f.id, false); publish(event); expect(f.platform.realtime.sendText).toHaveBeenCalledTimes(2);
    expect(f.platform.realtime.discardText).toHaveBeenCalledWith(f.id);
  });

  it('drops deltas and completion tails until the first publish succeeds, preserving stream offsets', async () => {
    const f = await fixture(); const publish = f.platform.publish.getMockImplementation()!;
    let release!: () => void;
    f.platform.publish.mockImplementationOnce(async (session, events) => {
      await new Promise<void>(resolve => { release = resolve; }); return publish(session, events);
    });
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.connector.store.session(f.id)).toMatchObject({ hostId: hostA, uploadAttempted: true });
    expect(f.connector.store.session(f.id)?.indexedHostId).toBeUndefined();
    const emit = (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish.bind(f.registry);
    emit({ v: 1, session: f.id, stream: { id: 'tail', message: 'tail-message', kind: 'text', offset: 0 }, text: 'sk-' });
    f.registry.projection(f.id).publish({ type: 'message.completed', message: {
      id: 'tail-message', entryId: 'tail-entry', role: 'assistant', timestamp: now, content: [{ type: 'text', text: 'sk-' }],
    } });
    const event: TextStreamEvent = { v: 1, session: f.id, stream: { id: 'early', message: 'early-message', kind: 'text', offset: 0 }, text: 'hello ' };
    emit(event); expect(f.platform.realtime.sendText).not.toHaveBeenCalled();
    release(); await f.clock.tick(0);
    expect(f.connector.store.session(f.id)?.indexedHostId).toBe(hostA);
    emit({ ...event, stream: { ...event.stream, offset: 6 }, text: 'world ' });
    expect(f.platform.realtime.sendText).toHaveBeenCalledExactlyOnceWith({ ...event, stream: { ...event.stream, offset: 6 }, text: 'world ' });
    emit({ ...event, stream: { ...event.stream, id: 'new', offset: 0 } });
    expect(f.platform.realtime.sendText).toHaveBeenLastCalledWith({ ...event, stream: { ...event.stream, id: 'new', offset: 0 } });
  });

  it('sends the withheld tail of a message before it ends the live text', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const publish = (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish.bind(f.registry);
    publish({ v: 1, session: f.id, stream: { id: 'stream', message: 'message', kind: 'assistant', offset: 0 }, text: 'ends in sk-' });
    f.registry.projection(f.id).publish({ type: 'message.completed', message: {
      id: 'message', entryId: 'entry', role: 'assistant', timestamp: now, content: [{ type: 'text', text: 'ends in sk-' }],
    } });
    const { sendText, completeText } = f.platform.realtime;
    expect(sendText.mock.calls.map(([event]) => event.text)).toEqual(['ends in ', 'sk-']);
    expect(completeText).toHaveBeenCalledExactlyOnceWith(f.id, 'message');
    expect(completeText.mock.invocationCallOrder[0]).toBeGreaterThan(sendText.mock.invocationCallOrder[1]!);
  });

  it('does not index a rejected first publish or infer indexing from its persisted host and cursor on restart', async () => {
    const f = await fixture(); f.platform.publish.mockRejectedValueOnce(new PlatformError('invalid', 'rejected'));
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.connector.store.session(f.id)).toMatchObject({ hostId: hostA, uploadAttempted: true });
    expect(f.connector.store.session(f.id)?.indexedHostId).toBeUndefined();
    f.connector.outbox.fastForward(f.id, 100);
    const emit = (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish.bind(f.registry);
    const event: TextStreamEvent = { v: 1, session: f.id, stream: { id: 'blocked', message: 'm', kind: 'text', offset: 0 }, text: 'hello ' };
    emit(event); expect(f.platform.realtime.sendText).not.toHaveBeenCalled();
    const publish = f.platform.publish.getMockImplementation()!; let release!: () => void;
    f.platform.publish.mockImplementationOnce(async (session, events) => {
      await new Promise<void>(resolve => { release = resolve; }); return publish(session, events);
    });
    await f.restart(); emit(event);
    expect(f.connector.outbox.acked(f.id)).toBe(100); expect(f.platform.realtime.sendText).not.toHaveBeenCalled();
    release(); await f.clock.tick(0);
    emit({ ...event, stream: { ...event.stream, id: 'after-retry' } });
    expect(f.platform.realtime.sendText).toHaveBeenCalledTimes(1);
  });

  it('indexes an idle shared session with zero events and restores that proof after restart without republishing', async () => {
    const f = await fixture();
    f.connector.store.setSession(f.id, { shared: true, explicit: true, origin: 'local', backfilled: true, unsharedPending: false, stateRecorded: true });
    await f.clock.tick(100);
    expect(f.platform.publish).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ session: f.id, shared: true }), []);
    expect(f.connector.outbox.acked(f.id)).toBe(0);
    expect(f.connector.store.session(f.id)?.indexedHostId).toBe(hostA);
    f.platform.publish.mockClear(); await f.restart();
    const event: TextStreamEvent = { v: 1, session: f.id, stream: { id: 'restored', message: 'm', kind: 'text', offset: 0 }, text: 'hello ' };
    (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish(event);
    expect(f.platform.publish).not.toHaveBeenCalled(); expect(f.platform.realtime.sendText).toHaveBeenCalledExactlyOnceWith(event);
  });

  it('publishes the current model and thinking level when recording recovered session state', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick(0);
    f.connector.store.setSession(f.id, { ...f.connector.store.session(f.id)!, stateRecorded: false });
    f.platform.publish.mockClear();
    await f.restart();
    const events = f.platform.publications.flatMap(row => row.events);
    expect(events.find(event => event.change.type === 'model.updated')?.change).toMatchObject({
      type: 'model.updated', model: { provider: 'offline', id: 'fixture' }, thinking: f.root.runtime.session.thinkingLevel,
    });
  });

  it('republishes the row without events only when published skills or processes change', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick(0);
    const emit = (f.registry as unknown as { publish(value: ProjectionOutput): void }).publish.bind(f.registry);
    const projection = f.registry.projection(f.id);
    let skills: LoadedSkill[] = [{ name: 'review', description: 'Review code', filePath: join(f.cwd, '.agents/skills/review/SKILL.md'), scope: 'project' }];
    vi.spyOn(projection, 'skills').mockImplementation(() => skills);
    const view: Process = { id: 'p1', session: f.id, root: f.id, kind: 'detached', state: 'running', command: 'pnpm dev', startedAt: 1, controllable: true, outputOffset: 0 };
    let processes = [view];
    vi.spyOn(f.registry.processes, 'list').mockImplementation(() => processes);
    const processChanged = () => emit({ v: 1, session: f.id, rev: 1, change: { type: 'process.updated', process: processes[0]! } });
    const catalogChanged = () => emit({ v: 1, session: f.id, rev: 1, change: { type: 'catalog.updated', catalog: projection.catalog() } });
    const last = () => f.platform.publish.mock.calls.at(-1)!;
    const seq = f.connector.outbox.nextSeq(f.id); f.platform.publish.mockClear();

    processChanged(); await f.clock.tick(0);
    expect(f.platform.publish).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      skills: [{ name: 'review', description: 'Review code', path: '.agents/skills/review/SKILL.md', scope: 'project' }],
      processes: [{ id: 'p1', command: 'pnpm dev', kind: 'detached', state: 'running', startedAt: 1 }],
    }), []);
    expect(f.connector.outbox.nextSeq(f.id)).toBe(seq);

    processes = [{ ...view, outputOffset: 50 }]; processChanged(); catalogChanged(); await f.clock.tick(0);
    expect(f.platform.publish).toHaveBeenCalledTimes(1);
    processes = [{ ...view, state: 'exited', exitCode: 3, controllable: false }]; processChanged(); await f.clock.tick(0);
    expect(f.platform.publish).toHaveBeenCalledTimes(2);
    expect(last()[0].processes).toEqual([{ id: 'p1', command: 'pnpm dev', kind: 'detached', state: 'exited', startedAt: 1, exitCode: 3 }]);
    skills = []; catalogChanged(); await f.clock.tick(0);
    expect(f.platform.publish).toHaveBeenCalledTimes(3); expect(last()[0].skills).toEqual([]); expect(last()[1]).toEqual([]);

    f.change('with events'); await f.clock.tick(0);
    expect(last()[1]).toHaveLength(1); expect(last()[0]).toMatchObject({ skills: [], processes: [expect.objectContaining({ state: 'exited' })] });

    const binding = vi.spyOn(f.registry, 'binding').mockReturnValue(undefined);
    processes = [{ ...view, state: 'missing', controllable: false }]; processChanged(); await f.clock.tick(0);
    expect(last()[0]).not.toHaveProperty('skills'); expect(last()[0].processes).toEqual([expect.objectContaining({ state: 'missing' })]);
    binding.mockRestore();

    f.connector.setShared(f.id, false); await f.clock.tick(0); f.platform.publish.mockClear();
    processes = [{ ...view, state: 'interrupted', controllable: false }]; processChanged(); skills = [...skills]; catalogChanged(); await f.clock.tick(0);
    expect(f.platform.publish).not.toHaveBeenCalled();
  });

  it('publishes subagent task snapshots on every shared root row without events', async () => {
    const f = await fixture();
    const child = await f.createStartedSession(f.id);
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    f.platform.publish.mockClear();
    const runtime = f.registry.binding(child.sessionId)!.agentRuntime;
    const task = { id: 'T-ABC123', title: 'Subagent task', status: 'in_progress' as const, blockedBy: ['T-DEF456'], description: 'secret details', ownerSessionId: child.sessionId };
    runtime.tasks!.changed!([task]); await f.clock.tick(0);
    const rows = f.platform.publish.mock.calls.map(([session, events]) => ({ session, events }));
    expect(rows).toHaveLength(2);
    expect(rows.map(({ session }) => session.tasks)).toEqual([
      [{ id: task.id, title: task.title, status: task.status, blockedBy: task.blockedBy, ownerSessionId: child.sessionId }],
      [{ id: task.id, title: task.title, status: task.status, blockedBy: task.blockedBy, ownerSessionId: child.sessionId }],
    ]);
    expect(rows.every(({ events }) => events.length === 0)).toBe(true);
    expect(JSON.stringify(rows)).not.toContain('secret details');
    expect(f.platform.publishTasks).toHaveBeenCalledExactlyOnceWith(f.id, [{ id: task.id, description: task.description }]);
    f.platform.publish.mockClear();
    runtime.tasks!.changed!([task]); await f.clock.tick(0);
    expect(f.platform.publish).not.toHaveBeenCalled();
    f.platform.publish.mockClear();
    f.change('ordinary event pending');
    runtime.tasks!.changed!([{ ...task, title: 'Task update beside an event' }]);
    await f.clock.tick(0);
    expect(f.platform.publish.mock.calls.filter(([, events]) => events.length === 0).map(([session]) => session.tasks?.[0]?.title))
      .toEqual(['Task update beside an event', 'Task update beside an event']);
    expect(f.platform.publish.mock.calls.some(([, events]) => events.length === 1 && events[0]?.change.type === 'metadata.updated')).toBe(true);
    f.connector.setShared(f.id, false); await f.clock.tick(0); f.platform.publish.mockClear();
    runtime.tasks!.changed!([{ ...task, title: 'Changed while unshared' }]); await f.clock.tick(0);
    expect(f.platform.publish).not.toHaveBeenCalled();
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(f.platform.publications.map(row => row.session))).not.toContain('secret details');
  });

  it('publishes every task detail after indexing the root, then sends only changed tasks', async () => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    const tasks = [
      { id: 'T-ABC123', title: 'First', status: 'pending' as const, blockedBy: [], description: 'First description', notes: 'Initial notes', updatedAt: new Date(now).toISOString() },
      { id: 'T-DEF456', title: 'Second', status: 'pending' as const, blockedBy: [], acceptanceCriteria: 'Second criteria' },
    ];
    runtime.tasks!.changed!(tasks);
    f.platform.publishTasks.mockImplementationOnce(async root => {
      expect(root).toBe(f.id); expect(f.connector.store.session(root)?.indexedHostId).toBe(hostA);
      expect(f.platform.publish).toHaveBeenCalled();
    });
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledExactlyOnceWith(f.id, [
      { id: tasks[0]!.id, description: 'First description', notes: 'Initial notes' },
      { id: tasks[1]!.id, acceptanceCriteria: 'Second criteria' },
    ]);
    runtime.tasks!.changed!([{ ...tasks[0]!, notes: 'Updated notes', updatedAt: new Date(now + 1).toISOString() }, tasks[1]!]); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(f.platform.publishTasks).toHaveBeenLastCalledWith(f.id, [{ id: tasks[0]!.id, description: 'First description', notes: 'Updated notes' }]);
  });

  it('never publishes task details for a child session row', async () => {
    const f = await fixture();
    const child = await f.createStartedSession(f.id);
    f.registry.binding(child.sessionId)!.agentRuntime.tasks!.changed!([{ id: 'T-ABC123', title: 'Child task', status: 'pending', blockedBy: [], description: 'Root details' }]);
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledExactlyOnceWith(f.id, [{ id: 'T-ABC123', description: 'Root details' }]);
    f.platform.publishTasks.mockClear(); f.platform.publish.mockClear();
    const projection = f.registry.projection(child.sessionId);
    vi.spyOn(projection, 'skills').mockReturnValue([{ name: 'review', description: 'Review code', filePath: join(f.cwd, '.agents/skills/review/SKILL.md'), scope: 'project' }]);
    projection.publish({ type: 'catalog.updated', catalog: projection.catalog() }); await f.clock.tick(0);
    expect(f.platform.publish).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ session: child.sessionId }), []);
    expect(f.platform.publishTasks).not.toHaveBeenCalled();
  });

  it('does not publish task details for an unshared root and uploads them again after re-share', async () => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    const task = { id: 'T-ABC123', title: 'Private task', status: 'pending' as const, blockedBy: [], description: 'Private details' };
    runtime.tasks!.changed!([task]); await f.clock.tick(0);
    expect(f.platform.publishTasks).not.toHaveBeenCalled();
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledExactlyOnceWith(f.id, [{ id: task.id, description: task.description }]);
    f.connector.setShared(f.id, false); await f.clock.tick(0);
    runtime.tasks!.changed!([{ ...task, title: 'Changed while private' }]); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(f.platform.publishTasks).toHaveBeenLastCalledWith(f.id, [{ id: task.id, description: task.description }]);
  });

  it('publishes a child notes-only change under the root without changing the row summary', async () => {
    const f = await fixture();
    const child = await f.createStartedSession(f.id);
    const runtime = f.registry.binding(child.sessionId)!.agentRuntime;
    const task = { id: 'T-ABC123', title: 'Task', status: 'pending' as const, blockedBy: [], notes: 'Initial notes', updatedAt: new Date(now).toISOString() };
    runtime.tasks!.changed!([task]); f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publish.mock.calls.find(([row]) => row.session === f.id)![0].tasks?.[0]?.updatedAt).toBe(now);
    f.platform.publish.mockClear(); f.platform.publishTasks.mockClear();
    const sequences = [f.id, child.sessionId].map(id => f.connector.outbox.nextSeq(id));
    runtime.tasks!.changed!([{ ...task, notes: 'Notes changed without a timestamp change' }]); await f.clock.tick(0);
    expect(f.platform.publish).not.toHaveBeenCalled();
    expect(f.platform.publishTasks).toHaveBeenCalledExactlyOnceWith(f.id, [{ id: task.id, notes: 'Notes changed without a timestamp change' }]);
    expect([f.id, child.sessionId].map(id => f.connector.outbox.nextSeq(id))).toEqual(sequences);
  });

  it('uploads all task details once again after a reconnect', async () => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    runtime.tasks!.changed!([
      { id: 'T-ABC123', title: 'First', status: 'pending', blockedBy: [], description: 'First description' },
      { id: 'T-DEF456', title: 'Second', status: 'pending', blockedBy: [], notes: 'Second notes' },
    ]);
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    const first = f.platform.publishTasks.mock.calls[0]; expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    f.platform.heartbeat.mockRejectedValueOnce(new PlatformError('retry', 'offline')); await f.clock.tick(100);
    expect(f.connector.status().state).toBe('offline');
    await f.clock.tick(1001); await f.clock.tick(0);
    expect(f.connector.status().state).toBe('connected');
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2); expect(f.platform.publishTasks.mock.calls[1]).toEqual(first);
    runtime.tasks!.changed!(f.registry.taskSnapshot(f.id)!); await f.clock.tick(100);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
  });

  it.each([false, true])('preserves task changes received during detail publication with rowChanged=%s', async rowChanged => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    const task = { id: 'T-ABC123', title: 'Task', status: 'pending' as const, blockedBy: [], notes: 'Initial notes', updatedAt: new Date(now).toISOString() };
    runtime.tasks!.changed!([task]); f.connector.setShared(f.id, true); await f.clock.tick(0);
    f.platform.publishTasks.mockClear();
    let release!: () => void;
    f.platform.publishTasks.mockImplementationOnce(() => new Promise<void>(resolve => { release = resolve; }));
    const changed = { ...task, notes: 'In flight', updatedAt: new Date(now + Number(rowChanged)).toISOString() };
    runtime.tasks!.changed!([changed]); await f.clock.tick(0);
    runtime.tasks!.changed!([{ ...changed, notes: 'Changed during upload' }]); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    release(); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(f.platform.publishTasks).toHaveBeenLastCalledWith(f.id, [{ id: task.id, notes: 'Changed during upload' }]);
  });

  it('sends each task once across byte-bounded detail batches', async () => {
    const f = await fixture(); const tasks = largeTasks();
    f.registry.binding(f.id)!.agentRuntime.tasks!.changed!(tasks);
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    const calls = f.platform.publishTasks.mock.calls;
    expect(calls.length).toBeGreaterThan(1);
    expect(calls.flatMap(([, batch]) => batch.map(task => task.id))).toEqual(tasks.map(task => task.id));
    for (const [session, batch] of calls) expect(Buffer.byteLength(JSON.stringify({ p_session: session, p_tasks: batch }))).toBeLessThanOrEqual(PUBLICATION_LIMITS.batchBytes);
  });

  it('stops sending further task detail batches when the root becomes unshared', async () => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    runtime.tasks!.changed!(largeTasks());
    let release!: () => void;
    f.platform.publishTasks.mockImplementationOnce(() => new Promise<void>(resolve => { release = resolve; }));
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    expect(Buffer.byteLength(JSON.stringify({ p_session: f.id, p_tasks: f.platform.publishTasks.mock.calls[0]![1] }))).toBeLessThanOrEqual(PUBLICATION_LIMITS.batchBytes);
    f.connector.setShared(f.id, false); release(); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    expect(f.platform.publications.at(-1)?.session.shared).toBe(false);
  });

  it.each(['pending', 'failed'])('clears task detail issues when the unshare publication is %s', async outcome => {
    const f = await fixture();
    f.registry.binding(f.id)!.agentRuntime.tasks!.changed!([{ id: 'T-ABC123', title: 'Task', status: 'pending', blockedBy: [], notes: 'Details' }]);
    f.platform.publishTasks.mockRejectedValueOnce(new PlatformError('retry', 'Unavailable'));
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.connector.status().message).toContain('Task details could not be published; retrying.');
    const publish = f.platform.publish.getMockImplementation()!;
    let release = () => {};
    if (outcome === 'pending') f.platform.publish.mockImplementationOnce(async (session, events) => {
      await new Promise<void>(resolve => { release = resolve; }); return publish(session, events);
    });
    else f.platform.publish.mockRejectedValueOnce(new PlatformError('invalid', 'Unshare rejected'));
    f.connector.setShared(f.id, false);
    const immediate = f.connector.status().message;
    await f.clock.tick(0);
    const afterPublish = f.connector.status().message;
    release(); await f.clock.tick(0);
    expect(immediate).toBeUndefined(); expect(afterPublish ?? '').not.toContain('Task details');
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
  });

  it('clears task detail backoff on a same-tick unshare and re-share', async () => {
    const f = await fixture();
    f.registry.binding(f.id)!.agentRuntime.tasks!.changed!([{ id: 'T-ABC123', title: 'Task', status: 'pending', blockedBy: [], notes: 'Details' }]);
    const build = vi.spyOn(content, 'publishedTaskDetails');
    f.platform.publishTasks.mockRejectedValueOnce(new PlatformError('retry', 'Unavailable'));
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.connector.status().message).toContain('Task details could not be published; retrying.');
    const time = f.clock.now();
    f.connector.setShared(f.id, false); f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.clock.now()).toBe(time); expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(build).toHaveBeenCalledTimes(2); expect(f.connector.status().message).toBeUndefined();
  });

  it.each(['success', 'invalid', 'retry'] as const)('ignores an in-flight task detail %s after a same-tick unshare and re-share', async outcome => {
    const f = await fixture();
    f.registry.binding(f.id)!.agentRuntime.tasks!.changed!([{ id: 'T-ABC123', title: 'Task', status: 'pending', blockedBy: [], notes: 'Details' }]);
    let settle!: () => void;
    f.platform.publishTasks.mockImplementationOnce(() => new Promise<void>((resolve, reject) => {
      settle = () => { if (outcome === 'success') resolve(); else reject(new PlatformError(outcome, 'Old detail failure')); };
    }));
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    f.connector.setShared(f.id, false); f.connector.setShared(f.id, true);
    settle(); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(f.platform.publishTasks.mock.calls[1]).toEqual(f.platform.publishTasks.mock.calls[0]);
    expect(f.connector.status().message).toBeUndefined();
  });

  it('backs off task detail HTTP 403 failures across events and task changes, grows delays and resets after success', async () => {
    vi.spyOn(Math, 'random').mockReturnValue(1);
    const platform = new Platform();
    const connect = vi.fn(async (source: ConnectorTokenSource) => { await source.token(); return platform; });
    const f = await fixture({ platform, connector: { connect, heartbeatMs: 30_000 } });
    const runtime = f.registry.binding(f.id)!.agentRuntime;
    const task = { id: 'T-ABC123', title: 'Task', status: 'pending' as const, blockedBy: [], notes: 'Details' };
    runtime.tasks!.changed!([task]);
    const failure = parsePlatformError({ message: 'WAF blocked content' }, 403);
    platform.publishTasks.mockRejectedValueOnce(failure).mockRejectedValueOnce(failure);
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(platform.publishTasks).toHaveBeenCalledTimes(1);
    expect(f.connector.status().message).toContain(`${f.id}: Task details could not be published; retrying.`);
    await f.clock.tick(0); expect(platform.publishTasks).toHaveBeenCalledTimes(1);
    runtime.tasks!.changed!([{ ...task, notes: 'Changed during backoff' }]); await f.clock.tick(0);
    for (let index = 0; index < 3; index++) {
      f.change(`Rows still publish ${index}`); await f.clock.tick(0);
      expect(platform.publishTasks).toHaveBeenCalledTimes(1);
      expect(platform.publications.at(-1)?.events.at(-1)?.change).toMatchObject({ title: `Rows still publish ${index}` });
    }
    await f.clock.tick(999); f.change('Before first retry'); await f.clock.tick(0);
    expect(platform.publishTasks).toHaveBeenCalledTimes(1);
    await f.clock.tick(1); f.change('First retry due'); await f.clock.tick(0);
    expect(platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(platform.publishTasks).toHaveBeenLastCalledWith(f.id, [{ id: task.id, notes: 'Changed during backoff' }]);
    await f.clock.tick(1_999); f.change('Before second retry'); await f.clock.tick(0);
    expect(platform.publishTasks).toHaveBeenCalledTimes(2);
    await f.clock.tick(1); f.change('Second retry due'); await f.clock.tick(0);
    expect(platform.publishTasks).toHaveBeenCalledTimes(3); expect(f.connector.status().message).toBeUndefined();
    platform.publishTasks.mockRejectedValueOnce(failure);
    runtime.tasks!.changed!([{ ...task, notes: 'Changed after success' }]); await f.clock.tick(0);
    expect(platform.publishTasks).toHaveBeenCalledTimes(4);
    expect(f.connector.status().message).toContain('Task details could not be published; retrying.');
    await f.clock.tick(999); f.change('Before reset retry'); await f.clock.tick(0);
    expect(platform.publishTasks).toHaveBeenCalledTimes(4);
    await f.clock.tick(1); f.change('Reset retry due'); await f.clock.tick(0);
    expect(platform.publishTasks).toHaveBeenCalledTimes(5);
    expect(connect).toHaveBeenCalledTimes(1); expect(platform.close).not.toHaveBeenCalled(); expect(f.token.invalidate).not.toHaveBeenCalled();
    expect(f.connector.status().state).toBe('connected'); expect(f.connector.status().message).toBeUndefined();
    expect(f.connector.outbox.pendingCount()).toBe(0); expect(f.connector.store.session(f.id)?.terminal).toBeUndefined();
  });

  it('retries only pending task detail batches after a retry-class error without disconnecting or blocking rows', async () => {
    const f = await fixture(); const tasks = largeTasks();
    f.registry.binding(f.id)!.agentRuntime.tasks!.changed!(tasks);
    f.platform.publishTasks.mockResolvedValueOnce(undefined).mockRejectedValueOnce(new PlatformError('retry', 'Unavailable'));
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(f.connector.status().state).toBe('connected'); expect(f.connector.status().message).toContain('Task details could not be published; retrying.');
    expect(f.platform.close).not.toHaveBeenCalled(); expect(f.connector.store.session(f.id)?.terminal).toBeUndefined();
    const [sent, pending] = f.platform.publishTasks.mock.calls;
    await f.clock.tick(0); expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    f.change('Rows still publish'); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    await f.clock.tick(1_001);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(3);
    expect(f.platform.publishTasks.mock.calls[2]).toEqual(pending);
    expect([...sent![1], ...f.platform.publishTasks.mock.calls[2]![1]].map(task => task.id)).toEqual(tasks.map(task => task.id));
    for (const [session, batch] of f.platform.publishTasks.mock.calls) expect(Buffer.byteLength(JSON.stringify({ p_session: session, p_tasks: batch }))).toBeLessThanOrEqual(PUBLICATION_LIMITS.batchBytes);
    expect(f.platform.publications.at(-1)?.events.at(-1)?.change).toMatchObject({ title: 'Rows still publish' });
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 }); expect(f.connector.status().message).toBeUndefined();
    await f.clock.tick(100); expect(f.platform.publishTasks).toHaveBeenCalledTimes(3);
  });

  it.each([
    new HostTokenExchangeError('host_revoked', 'Revoked'), new Error('Unexpected detail failure'), new PlatformError('unsupported_schema', 'Unsupported'),
  ])('keeps a task detail error local and retries on a heartbeat after backoff: %s', async error => {
    const f = await fixture();
    f.registry.binding(f.id)!.agentRuntime.tasks!.changed!([{ id: 'T-ABC123', title: 'Task', status: 'pending', blockedBy: [], notes: 'Details' }]);
    f.platform.publishTasks.mockRejectedValueOnce(error);
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 });
    expect(f.connector.status().message).toContain('Task details could not be published; retrying.');
    expect(f.platform.close).not.toHaveBeenCalled(); expect(f.token.invalidate).not.toHaveBeenCalled();
    await f.clock.tick(100); expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    await f.clock.tick(1_000);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(f.platform.publishTasks.mock.calls[1]).toEqual(f.platform.publishTasks.mock.calls[0]);
    expect(f.connector.status().message).toBeUndefined();
    f.change('Rows still publish'); await f.clock.tick(0);
    expect(f.platform.publications.at(-1)?.events.at(-1)?.change).toMatchObject({ title: 'Rows still publish' });
  });

  it('keeps a bounded task detail timeout connected and retries on the next heartbeat', async () => {
    const f = await fixture({ connector: { requestTimeoutMs: 50, heartbeatMs: 30_000 } });
    f.registry.binding(f.id)!.agentRuntime.tasks!.changed!([{ id: 'T-ABC123', title: 'Task', status: 'pending', blockedBy: [], notes: 'Details' }]);
    f.platform.publishTasks.mockImplementationOnce(() => new Promise<void>(() => {}));
    f.connector.setShared(f.id, true); await f.clock.tick(0); await f.clock.tick(50);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 });
    expect(f.connector.status().message).toContain('Task details could not be published; retrying.');
    expect(f.platform.close).not.toHaveBeenCalled();
    f.change('Row during timeout backoff'); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    await f.clock.tick(30_000);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(f.platform.publishTasks.mock.calls[1]).toEqual(f.platform.publishTasks.mock.calls[0]);
    expect(f.connector.status().message).toBeUndefined();
  });

  it('rejects a task detail construction failure without blocking rows and retries after the snapshot changes', async () => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    const tasks = [
      { id: 'T-ABC123', title: 'First', status: 'pending' as const, blockedBy: [], notes: 'First notes' },
      { id: 'T-DEF456', title: 'Second', status: 'pending' as const, blockedBy: [], description: 'Second description' },
    ];
    runtime.tasks!.changed!(tasks);
    const build = vi.spyOn(content, 'publishedTaskDetails').mockImplementationOnce(() => { throw new Error('Invalid detail payload'); });
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(build).toHaveBeenCalledTimes(1); expect(f.platform.publishTasks).not.toHaveBeenCalled();
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 });
    expect(f.connector.status().message).toContain(`${f.id}: Task details were rejected by the platform; retrying after the tasks change.`);
    f.change('Rows still publish'); await f.clock.tick(100);
    expect(f.platform.publish).toHaveBeenCalledTimes(2); expect(build).toHaveBeenCalledTimes(1);
    expect(f.platform.publishTasks).not.toHaveBeenCalled(); expect(f.platform.close).not.toHaveBeenCalled();
    runtime.tasks!.changed!([{ ...tasks[0]!, notes: 'Changed notes' }, tasks[1]!]); await f.clock.tick(0);
    expect(build).toHaveBeenCalledTimes(2);
    expect(f.platform.publishTasks).toHaveBeenCalledExactlyOnceWith(f.id, [
      { id: tasks[0]!.id, notes: 'Changed notes' }, { id: tasks[1]!.id, description: 'Second description' },
    ]);
    expect(f.connector.status().message).toBeUndefined(); expect(f.connector.store.session(f.id)?.terminal).toBeUndefined();
  });

  it('rejects a task detail batching failure without retrying until the snapshot changes', async () => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    const task = { id: 'T-ABC123', title: 'Task', status: 'pending' as const, blockedBy: [], notes: 'Details' };
    runtime.tasks!.changed!([task]);
    const batches = vi.spyOn(batch, 'taskDetailBatches').mockImplementationOnce(() => { throw new Error('Invalid detail batch'); });
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(batches).toHaveBeenCalledTimes(1); expect(f.platform.publishTasks).not.toHaveBeenCalled();
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 });
    expect(f.connector.status().message).toContain('Task details were rejected by the platform; retrying after the tasks change.');
    f.change('Row during batch rejection'); await f.clock.tick(1_001);
    expect(f.platform.publish).toHaveBeenCalledTimes(2); expect(batches).toHaveBeenCalledTimes(1);
    expect(f.platform.publishTasks).not.toHaveBeenCalled();
    runtime.tasks!.changed!([{ ...task, title: 'Changed snapshot' }]); await f.clock.tick(0);
    expect(batches).toHaveBeenCalledTimes(2);
    expect(f.platform.publishTasks).toHaveBeenCalledExactlyOnceWith(f.id, [{ id: task.id, notes: task.notes }]);
    expect(f.connector.status().message).toBeUndefined(); expect(f.platform.close).not.toHaveBeenCalled();
  });

  it('reuses built task details across root row publications until the snapshot changes', async () => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    const task = { id: 'T-ABC123', title: 'Task', status: 'pending' as const, blockedBy: [], notes: 'Details' };
    const build = vi.spyOn(content, 'publishedTaskDetails');
    runtime.tasks!.changed!([task]); f.connector.setShared(f.id, true); await f.clock.tick(0);
    const snapshot = f.registry.taskSnapshot(f.id);
    expect(build).toHaveBeenCalledTimes(1);
    f.platform.publish.mockClear();
    for (let index = 0; index < 3; index++) { f.change(`Row ${index}`); await f.clock.tick(0); }
    expect(f.registry.taskSnapshot(f.id)).toBe(snapshot);
    expect(f.platform.publish).toHaveBeenCalledTimes(3); expect(build).toHaveBeenCalledTimes(1);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    runtime.tasks!.changed!([{ ...task, notes: 'Changed notes' }]); await f.clock.tick(0);
    expect(build).toHaveBeenCalledTimes(2); expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    f.connector.setShared(f.id, false); await f.clock.tick(0);
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(build).toHaveBeenCalledTimes(3); expect(f.platform.publishTasks).toHaveBeenCalledTimes(3);
  });

  it('skips invalid task details without blocking rows and retries all tasks only after details change', async () => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    const tasks = [
      { id: 'T-ABC123', title: 'First', status: 'pending' as const, blockedBy: [], notes: 'First notes', updatedAt: new Date(now).toISOString() },
      { id: 'T-DEF456', title: 'Second', status: 'pending' as const, blockedBy: [], description: 'Second description' },
    ];
    runtime.tasks!.changed!(tasks); f.connector.setShared(f.id, true); await f.clock.tick(0);
    f.platform.publishTasks.mockClear(); f.platform.publish.mockClear();
    f.platform.publishTasks.mockRejectedValueOnce(new PlatformError('invalid', 'RPC unavailable'));
    const changed = [{ ...tasks[0]!, notes: 'Rejected notes', updatedAt: new Date(now + 1).toISOString() }, tasks[1]!];
    runtime.tasks!.changed!(changed); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledExactlyOnceWith(f.id, [{ id: tasks[0]!.id, notes: 'Rejected notes' }]);
    expect(f.platform.publish).toHaveBeenCalledTimes(1); expect(f.connector.store.session(f.id)?.terminal).toBeUndefined();
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 });
    expect(f.connector.status().message).toContain(`${f.id}: Task details were rejected by the platform; retrying after the tasks change.`);
    runtime.tasks!.changed!(changed); f.change('Row still publishes'); await f.clock.tick(100);
    expect(f.platform.publish).toHaveBeenCalledTimes(2); expect(f.platform.publishTasks).toHaveBeenCalledTimes(1);
    runtime.tasks!.changed!([{ ...changed[0]!, notes: 'Accepted notes' }, changed[1]!]); await f.clock.tick(0);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(2);
    expect(f.platform.publishTasks).toHaveBeenLastCalledWith(f.id, [
      { id: tasks[0]!.id, notes: 'Accepted notes' }, { id: tasks[1]!.id, description: 'Second description' },
    ]);
    expect(f.connector.status().message).toBeUndefined();
  });

  it.each(['session_deleted', 'forbidden'] as const)('terminates task detail publication on %s just like row publication', async kind => {
    const f = await fixture(); const runtime = f.registry.binding(f.id)!.agentRuntime;
    const task = { id: 'T-ABC123', title: 'Task', status: 'pending' as const, blockedBy: [], description: 'Details' };
    runtime.tasks!.changed!([task]); f.platform.publishTasks.mockRejectedValueOnce(new PlatformError(kind, kind));
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.connector.store.session(f.id)?.terminal).toBe(kind === 'session_deleted' ? 'deleted' : 'forbidden');
    expect(f.connector.outbox.pendingCount()).toBe(0); expect(f.connector.status().message).toContain(f.id);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1); expect(f.platform.publish).toHaveBeenCalledTimes(1);
    f.change('After termination'); runtime.tasks!.changed!([{ ...task, notes: 'New notes' }]); await f.clock.tick(100);
    expect(f.platform.publishTasks).toHaveBeenCalledTimes(1); expect(f.platform.publish).toHaveBeenCalledTimes(1);
  });

  it('indexes legacy shared sessions with an acknowledged cursor but no successful-index marker once', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick(0);
    const record = f.connector.store.session(f.id)!; delete record.indexedHostId; f.connector.store.setSession(f.id, record);
    f.platform.publish.mockClear(); await f.restart();
    expect(f.platform.publish).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ session: f.id, shared: true }), []);
    expect(f.connector.store.session(f.id)?.indexedHostId).toBe(hostA);
  });

  it('keeps indexing session-scoped and clears it when logging in to another host', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick(0);
    f.token.host = hostB; await f.login('fln_pat_replacement'); await f.clock.tick(0);
    const emit = (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish.bind(f.registry);
    const event: TextStreamEvent = { v: 1, session: f.id, stream: { id: 'old-host', message: 'm', kind: 'text', offset: 0 }, text: 'hello ' };
    emit(event); expect(f.platform.realtime.sendText).not.toHaveBeenCalled();
    const other = await f.createStartedSession();
    const publish = f.platform.publish.getMockImplementation()!; let release!: () => void;
    f.platform.publish.mockImplementationOnce(async (session, events) => {
      await new Promise<void>(resolve => { release = resolve; }); return publish(session, events);
    });
    f.connector.setShared(other.sessionId, true); await f.clock.tick(0);
    emit({ ...event, session: other.sessionId }); expect(f.platform.realtime.sendText).not.toHaveBeenCalled();
    release(); await f.clock.tick(0);
    emit({ ...event, session: other.sessionId, stream: { ...event.stream, id: 'new-host' } }); emit(event);
    expect(f.connector.store.session(other.sessionId)?.indexedHostId).toBe(hostB);
    expect(f.platform.realtime.sendText).toHaveBeenCalledTimes(1);
    expect(f.platform.realtime.sendText).toHaveBeenLastCalledWith(expect.objectContaining({ session: other.sessionId }));
  });

  it('ignores a successful old-host publish response that arrives after login to another host', async () => {
    const f = await fixture(); const publish = f.platform.publish.getMockImplementation()!; let release!: () => void;
    f.platform.publish.mockImplementationOnce(async (session, events) => {
      await new Promise<void>(resolve => { release = resolve; }); return publish(session, events);
    });
    const acknowledge = vi.spyOn(f.connector.outbox, 'acknowledge');
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    f.token.host = hostB; await f.login('fln_pat_replacement'); await f.clock.tick(0);
    expect(f.connector.status().host?.id).toBe(hostB);
    const record = f.connector.store.session(f.id);
    expect(record).toMatchObject({ hostId: hostA, uploadAttempted: true });
    expect(record?.terminal).toBeUndefined();
    expect(record?.indexedHostId).toBeUndefined();
    release(); await f.clock.tick(0);
    expect(f.connector.store.session(f.id)).toEqual(record); expect(acknowledge).not.toHaveBeenCalled();
    (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish({
      v: 1, session: f.id, stream: { id: 'stale-host', message: 'm', kind: 'text', offset: 0 }, text: 'hello ',
    });
    expect(f.platform.realtime.sendText).not.toHaveBeenCalled(); expect(f.platform.publish).toHaveBeenCalledTimes(1);
  });

  it('retries the identical batch after a disconnect and resumes from the durable ack after connector restart', async () => {
    const f = await fixture(); f.platform.publish.mockRejectedValueOnce(new PlatformError('retry', 'offline'));
    f.connector.setShared(f.id, true); await f.clock.tick();
    const failed = f.platform.publish.mock.calls[0]![1]; expect(f.connector.status().state).toBe('offline'); expect(f.connector.outbox.pendingCount()).toBe(failed.length);
    await f.clock.tick(1001); await f.clock.tick(); expect(f.platform.publish.mock.calls[1]![1]).toEqual(failed); expect(f.connector.outbox.pendingCount()).toBe(0);
    const acked = f.connector.outbox.acked(f.id); await f.restart();
    f.change(); await f.clock.tick(); expect(f.platform.publications.at(-1)!.events[0]!.seq).toBe(acked + 1);
  });

  it('retains an unacknowledged batch across restart', async () => {
    const f = await fixture(); f.platform.publish.mockRejectedValueOnce(new PlatformError('retry', 'offline'));
    f.connector.setShared(f.id, true); await f.clock.tick(); const failed = f.platform.publish.mock.calls[0]![1];
    await f.restart(); expect(f.platform.publish.mock.calls[1]![1]).toEqual(failed); expect(f.connector.outbox.pendingCount()).toBe(0);
  });

  it('recovers a sequence_gap inside the local range without renumbering', async () => {
    const f = await fixture(); f.platform.publish.mockRejectedValueOnce(new PlatformError('sequence_gap', 'gap', 2));
    f.connector.setShared(f.id, true); await f.clock.tick();
    expect(f.platform.publish.mock.calls[1]![1][0]!.seq).toBe(3); expect(f.connector.outbox.pendingCount()).toBe(0);
  });

  it.each(['sequence_gap', 'acknowledgement'] as const)('fast-forwards a rolled-back outbox from the platform %s and resumes publishing', async response => {
    const f = await fixture(); let platformLastSeq = 0;
    const publish = f.platform.publish.getMockImplementation()!;
    f.platform.publish.mockImplementationOnce(async (_session, events) => {
      platformLastSeq = events.at(-1)!.seq + 10;
      if (response === 'sequence_gap') throw new PlatformError('sequence_gap', 'gap', platformLastSeq);
      return platformLastSeq;
    });
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    const [initial, resumed] = f.platform.publish.mock.calls;
    expect(resumed![1].map(event => event.seq)).toEqual(initial![1].map((_, index) => platformLastSeq + index + 1));
    expect(resumed![1].map(event => event.change)).toEqual(initial![1].map(event => event.change));
    expect(f.connector.outbox.acked(f.id)).toBe(platformLastSeq + resumed![1].length);
    expect(f.connector.outbox.nextSeq(f.id)).toBe(platformLastSeq + resumed![1].length + 1);
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 }); expect(f.connector.status().message).toBeUndefined();
    f.platform.publish.mockImplementation(publish); f.change('after rollback'); await f.clock.tick(0);
    expect(f.platform.publish.mock.calls.at(-1)![1][0]!.seq).toBe(platformLastSeq + resumed![1].length + 1);
  });

  it('fast-forwards when the platform last_seq equals the local next sequence', async () => {
    const f = await fixture(); let nextSeq = 0;
    f.platform.publish.mockImplementationOnce(async (_session, events) => {
      nextSeq = events.at(-1)!.seq + 1; throw new PlatformError('sequence_gap', 'gap', nextSeq);
    });
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publish.mock.calls[1]![1][0]!.seq).toBe(nextSeq + 1);
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 }); expect(f.connector.status().message).toBeUndefined();
  });

  it('includes changes appended during a rolled-back publication in the fast-forwarded batch', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick(0); f.platform.publish.mockClear();
    let release!: () => void;
    f.platform.publish.mockImplementationOnce(async () => { await new Promise<void>(resolve => { release = resolve; }); return 999; });
    f.change('before rollback'); await f.clock.tick(0); f.change('during rollback');
    release(); await new Promise<void>(resolve => setImmediate(resolve));
    expect(f.platform.publish.mock.calls[1]![1].map(event => event.seq)).toEqual([1000, 1001]);
    expect(f.platform.publish.mock.calls[1]![1].map(event => event.change)).toEqual([
      expect.objectContaining({ title: 'before rollback' }), expect.objectContaining({ title: 'during rollback' }),
    ]);
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 }); expect(f.connector.status().message).toBeUndefined();
  });

  it.each([
    ['same', 'gap'], ['advancing', 'gap'], ['same', 'acknowledgement'], ['advancing', 'acknowledgement'],
  ] as const)('blocks repeated %s inconsistent platform %s sequences instead of looping', async (kind, response) => {
    const f = await fixture(); let last = 999;
    f.platform.publish.mockImplementation(async () => {
      if (kind === 'advancing') last += 100;
      if (response === 'acknowledgement') return last;
      throw new PlatformError('sequence_gap', 'gap', last);
    });
    f.connector.setShared(f.id, true); await f.clock.tick(0);
    expect(f.platform.publish).toHaveBeenCalledTimes(2);
    expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining('cannot be recovered') });
    f.change(); await f.clock.tick(100); expect(f.platform.publish).toHaveBeenCalledTimes(2);
  });

  it.each([-1, undefined])('stops only the affected session for unrecoverable sequence_gap %s', async last => {
    const f = await fixture(); f.platform.publish.mockRejectedValueOnce(new PlatformError('sequence_gap', 'gap', last));
    f.connector.setShared(f.id, true); await f.clock.tick();
    expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining('cannot be recovered') });
    const calls = f.platform.publish.mock.calls.length; f.change(); await f.clock.tick(100); expect(f.platform.publish).toHaveBeenCalledTimes(calls);
    expect(f.connector.outbox.pendingCount()).toBeGreaterThan(0);
  });

  it.each(['session_deleted', 'forbidden'] as const)('drops and permanently fences a session on %s', async kind => {
    const f = await fixture(); f.platform.publish.mockRejectedValueOnce(new PlatformError(kind, kind));
    f.connector.setShared(f.id, true); await f.clock.tick();
    expect(f.connector.store.session(f.id)?.terminal).toBe(kind === 'session_deleted' ? 'deleted' : 'forbidden');
    expect(f.connector.outbox.pendingCount()).toBe(0); expect(f.connector.status().message).toContain(f.id);
    expect(() => f.change()).not.toThrow(); await f.clock.tick(); expect(f.platform.publish).toHaveBeenCalledTimes(1);
  });

  it('leaves the sessions of another host and their outboxes alone and resumes them on the original host', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const second = await f.createStartedSession();
    f.connector.setShared(second.sessionId, true); await f.clock.tick();
    const acked = f.connector.outbox.acked(f.id);
    f.change('pending on host A'); f.connector.outbox.flush();
    const database = f.store.database;
    const queued = () => [f.id, second.sessionId].map(id => ({ cursor: database.record('outbox_cursor', id), pending: database.outbox(id) }));
    const before = queued(); const records = [f.id, second.sessionId].map(id => f.connector.store.session(id));
    expect(f.connector.status().pending).toBe(1);
    f.platform.publish.mockClear();

    f.token.host = hostB; await f.login('fln_pat_replacement');
    expect(f.connector.status()).toMatchObject({ host: { id: hostB }, sessions: 0, pending: 0,
      message: '2 sessions were shared from another team or server and are not shared here.' });
    expect(f.connector.isShared(f.id)).toBe(false);
    expect(() => f.connector.setShared(f.id, false)).toThrow('This session was shared from another team or server and cannot be shared here.');
    f.registry.projection(f.id).publish({ type: 'message.completed', message: {
      id: 'foreign-message', entryId: 'foreign-entry', role: 'assistant', timestamp: now, content: [{ type: 'text', text: 'not uploaded' }],
    } });
    f.change('current title on host B');
    await f.clock.tick(100);
    expect(f.platform.publish).not.toHaveBeenCalled();
    expect(queued()).toEqual(before);
    expect(f.connector.store.session(f.id)).toEqual({ ...records[0], stateRecorded: false });
    expect(f.connector.store.session(second.sessionId)).toEqual(records[1]);

    const other = await f.createStartedSession();
    f.connector.setShared(other.sessionId, true); await f.clock.tick();
    expect(f.platform.publish).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ session: other.sessionId, shared: true }), expect.any(Array));
    expect(f.connector.store.session(other.sessionId)?.indexedHostId).toBe(hostB);
    expect(f.connector.status()).toMatchObject({ sessions: 1, pending: 0 });

    f.platform.publish.mockClear();
    await f.restart();
    expect(f.platform.publish).not.toHaveBeenCalled();
    expect(queued()).toEqual(before);

    f.token.host = hostA; await f.restart();
    expect(f.connector.status()).toMatchObject({ host: { id: hostA }, sessions: 2, pending: 0,
      message: '1 session was shared from another team or server and is not shared here.' });
    expect(f.platform.publish.mock.calls.some(([session]) => session.session === other.sessionId)).toBe(false);
    const events = f.platform.publish.mock.calls.filter(([session]) => session.session === f.id).flatMap(([, batch]) => batch);
    expect(events.map(event => event.seq)).toEqual([1, 2, 3, 4].map(offset => acked + offset));
    expect(events.map(event => event.change)).toEqual([
      expect.objectContaining({ type: 'metadata.updated', title: 'pending on host A' }),
      expect.objectContaining({ type: 'model.updated' }),
      expect.objectContaining({ type: 'run.updated' }),
      expect.objectContaining({ type: 'metadata.updated', title: 'current title on host B' }),
    ]);
    expect(f.platform.publish.mock.calls.some(([session]) => session.session === second.sessionId)).toBe(false);
    f.change('back on host A'); await f.clock.tick();
    expect(f.platform.publications.at(-1)?.events[0]).toMatchObject({ seq: acked + 5, change: { title: 'back on host A' } });
  });

  it('keeps recording and sharing controls for its own sessions before the first connection after a restart', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const acked = f.connector.outbox.acked(f.id); const connect = f.connector['options'].connect;
    await f.restart({ connect: async () => { throw new PlatformError('retry', 'offline'); } });
    expect(f.connector.status().host).toBeUndefined();
    expect(f.connector.isShared(f.id)).toBe(true);
    f.change('changed while offline'); f.connector.outbox.flush();
    expect(f.connector.status()).toMatchObject({ sessions: 1, pending: 1 });
    expect(f.connector.status().message ?? '').not.toContain('another team or server');
    expect(() => f.connector.setShared(f.id, true)).not.toThrow();
    f.platform.publish.mockClear();
    await f.restart({ connect });
    const events = f.platform.publish.mock.calls.filter(([session]) => session.session === f.id).flatMap(([, batch]) => batch);
    expect(events[0]).toMatchObject({ seq: acked + 1, change: { type: 'metadata.updated', title: 'changed while offline' } });
  });

  it('treats no session as belonging to another host until a daemon from before host tracking connects', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    f.store.database.transaction(() => f.store.database.deleteRecord('publication_host', 'current'));
    f.token.host = hostB; await f.restart({ connect: async () => { throw new PlatformError('retry', 'offline'); } });
    expect(f.connector.isShared(f.id)).toBe(true);
    expect(f.connector.store.session(f.id)).toMatchObject({ hostId: hostA });
    expect(f.connector.store.session(f.id)?.terminal).toBeUndefined();
  });

  it('isolates recorder failures from registry listeners and local session work', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const observer = vi.fn(); f.registry.observe(observer); f.registry.observe(() => { throw new Error(pat); });
    const append = vi.spyOn(f.connector.outbox, 'append').mockImplementation(() => { throw new RemoteStorageError(pat); });
    expect(() => f.change()).not.toThrow(); expect(observer).toHaveBeenCalled();
    expect(() => f.change('after recording failure')).not.toThrow(); expect(append).toHaveBeenCalledTimes(1);
    expect(f.connector.status().message).toContain('Recording failed'); expect(JSON.stringify(f.connector.status())).not.toContain(pat);
    append.mockRestore(); await f.restart(); f.change('after restart'); await f.clock.tick();
    const titles = f.platform.publications.flatMap(row => row.events).filter(event => event.change.type === 'metadata.updated').map(event => event.change.title);
    // The blocked change is never replayed; the restart re-records the session's current state once.
    expect(titles).toEqual(['', 'after recording failure', 'after restart']);
  });

  it('re-records a run that startup recovery settled before the connector observed it', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    expect(f.connector.store.session(f.id)?.stateRecorded).toBe(true);
    // Recovery commits straight to the store, so no projection event reaches an observer.
    f.store.updateSession(f.id, { run: { state: 'interrupted', id: 'recovered-run' } });
    Object.assign(f.registry, { recovery: { changedSessions: new Set([f.id]), resumableContinuations: [], reconcileDetached: [], missingResources: [] } });
    f.platform.publications.length = 0; await f.restart();
    expect(f.platform.publications.flatMap(row => row.events).map(event => event.change)).toEqual([
      expect.objectContaining({ type: 'model.updated', model: { provider: 'offline', id: 'fixture' }, thinking: 'off' }),
      expect.objectContaining({ type: 'run.updated', run: expect.objectContaining({ state: 'interrupted', id: 'recovered-run' }) }),
      expect.objectContaining({ type: 'metadata.updated', state: 'open' }),
    ]);
    expect(f.platform.publications.at(-1)?.session.runState).toBe('interrupted');
    expect(f.connector.store.session(f.id)?.stateRecorded).toBe(true);
  });

  it.each(['offline', 'login later', 'restart before recording'])(
    'records only the questions changed by startup recovery, with %s', async mode => {
      const f = await fixture();
      const unshared = (await f.createStartedSession()).sessionId;
      f.connector.setShared(f.id, true); f.connector.setShared(unshared, true); await f.clock.tick();
      f.connector.setShared(unshared, false); await f.clock.tick();
      await f.registry.shutdown();
      const put = (id: string, session: string, options: { deferrable?: boolean; expiresAt?: number } = {}) => {
        const commit = f.store.putInteraction({ id, scope: { kind: 'session', session, root: session }, state: 'waiting', createdAt: now,
          request: { kind: 'select', title: 'Continue?', choices: [{ id: 'continue', title: 'Continue' }], multiple: false }, ...options });
        f.registry.publishInteraction(commit.value, commit.revisions);
      };
      const expiry = now + 60_000;
      put('cancel', f.id); put('defer', f.id, { deferrable: true }); put('expire', f.id, { expiresAt: expiry });
      put('old-cancellation', f.id); put('already-deferred', f.id, { deferrable: true }); put('private', unshared);
      for (const settle of [() => f.store.cancelInteraction('old-cancellation', 'abort'), () => f.store.deferInteraction('already-deferred')]) {
        const commit = settle();
        f.registry.publishInteraction(commit.value, commit.revisions);
      }
      await f.clock.tick();
      const acked = f.connector.outbox.acked(f.id); const unsharedSeq = f.connector.outbox.nextSeq(unshared);
      const requests = f.platform.publications.filter(row => row.session.session === f.id).flatMap(row => row.events)
        .flatMap(event => event.change.type === 'interaction.requested' ? [event.change.interaction.id] : []);
      expect(requests).toEqual(['cancel', 'defer', 'expire', 'old-cancellation', 'already-deferred', 'already-deferred']);
      if (mode === 'login later') await f.connector.configure({ action: 'logout' });
      await f.connector.stop(); f.store.close();
      const connect = async () => { throw new PlatformError('retry', 'offline'); };
      const reopen = () => {
        const store = new DaemonControlStore(f.owner, { now: () => expiry });
        const registry = new SessionRegistry({ ...f.registry.options, store });
        cleanups.push(async () => { await f.connector.stop(); await registry.shutdown(); store.close(); });
        return { store, options: { database: store.database, registry, connect } };
      };
      let recovered = reopen();
      if (mode === 'restart before recording') {
        expect(recovered.store.interactions().find(item => item.id === 'cancel')?.state).toBe('cancelled');
        recovered.store.close(); recovered = reopen();
      }
      const append = vi.spyOn(RemoteOutbox.prototype, 'append');
      await f.restart(recovered.options);
      expect(f.connector['options'].registry.binding(f.id)).toBeUndefined();
      if (mode === 'login later') {
        expect(f.connector.outbox.pending(f.id)).toEqual([]);
        await f.login();
      }
      expect(f.connector.status().state).toBe('offline');
      expect(append).toHaveBeenCalledTimes(1);
      const events = f.connector.outbox.pending(f.id);
      expect(events.map(event => event.seq)).toEqual([1, 2, 3, 4, 5, 6].map(offset => acked + offset));
      expect(events.map(event => event.change)).toEqual([
        expect.objectContaining({ type: 'model.updated' }), expect.objectContaining({ type: 'run.updated' }), expect.objectContaining({ type: 'metadata.updated' }),
        { type: 'interaction.resolved', interaction: expect.objectContaining({ id: 'cancel', state: 'cancelled', result: { cancelled: true, reason: 'restart' } }) },
        { type: 'interaction.requested', interaction: expect.objectContaining({ id: 'defer', state: 'deferred', expiresAt: expiry + 30 * 60 * 1000 }) },
        { type: 'interaction.resolved', interaction: expect.objectContaining({ id: 'expire', state: 'expired', result: { cancelled: true, reason: 'timeout' } }) },
      ]);
      expect(f.connector.outbox.nextSeq(unshared)).toBe(unsharedSeq);
      await f.connector.stop(); recovered.store.close();
      await f.restart(reopen().options);
      expect(append).toHaveBeenCalledTimes(1);
      expect(f.connector.outbox.pending(f.id)).toEqual(events);
      expect(f.connector.outbox.nextSeq(unshared)).toBe(unsharedSeq);
    }, 20_000,
  );

  it('re-records run and metadata changed while logged out at the next login', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    await f.connector.configure({ action: 'logout' }); f.change('while logged out');
    expect(f.connector.store.session(f.id)?.stateRecorded).toBe(false);
    f.platform.publications.length = 0;
    await f.login(); await f.clock.tick();
    const titles = f.platform.publications.flatMap(row => row.events).filter(event => event.change.type === 'metadata.updated').map(event => event.change.title);
    expect(titles).toEqual(['while logged out']);
  });

  it('re-records sessions backfilled before state tracking once', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const { stateRecorded: _stateRecorded, ...record } = f.connector.store.session(f.id)!; f.connector.store.setSession(f.id, record);
    f.platform.publications.length = 0; await f.restart();
    expect(f.platform.publications.flatMap(row => row.events).map(event => event.change.type)).toEqual(['model.updated', 'run.updated', 'metadata.updated']);
    f.platform.publications.length = 0; await f.restart();
    expect(f.platform.publications.flatMap(row => row.events)).toEqual([]);
  });

  it('publishes the session activity time', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    f.change('renamed'); await f.clock.tick();
    const { activityAt } = f.store.sessionMetadata(f.id);
    expect(activityAt).toEqual(expect.any(Number)); expect(f.platform.publications.at(-1)?.session.lastActivity).toBe(activityAt);
  });
});

describe('RemoteConnector connection and commands', () => {
  it('reconciles remote sharing when host configuration is added, changed or removed on restart', async () => {
    const f = await fixture();
    await f.connector.configure({ action: 'share', share: 'all' }); await f.clock.tick();
    await f.connector.configure({ action: 'share', share: 'on-request' }); await f.clock.tick();
    expect(f.platform.publications.at(-1)?.session.shared).toBe(false);
    for (const share of ['all', 'on-request', 'all', undefined] as const) {
      f.platform.publish.mockClear();
      await f.restart({ remote: share ? { share, projects: [] } : undefined });
      expect(f.platform.publish).toHaveBeenCalledWith(expect.objectContaining({ session: f.id, shared: share === 'all' }), []);
      f.platform.publish.mockClear();
      await f.restart();
      expect(f.platform.publish).not.toHaveBeenCalled();
    }
  });

  it('uses authoritative host projects and sharing without overwriting stored settings', async () => {
    const remote = { share: 'all' as const, projects: [{ id: 'workspace', name: 'Team workspace', path: process.cwd() }] };
    const f = await fixture({ connector: { remote } });
    expect(f.connector.status()).toMatchObject({ share: 'all', projects: remote.projects });
    expect(f.connector.isShared(f.id)).toBe(true);
    expect(f.platform.registration.at(-1)?.projects).toEqual(remote.projects.map(project => ({ ...project, path: '.' })));
    for (const action of [
      { action: 'share', share: 'on-request' },
      { action: 'open_project', path: f.cwd },
      { action: 'close_project', id: 'workspace' },
    ] as const) await expect(f.connector.configure(action)).rejects.toMatchObject({ code: 'forbidden' });
    expect(f.connector.store.settings()).toMatchObject({ share: 'on-request', projects: [] });
    await f.restart();
    expect(f.connector.status()).toMatchObject({ share: 'all', projects: remote.projects });
    expect(f.connector.isShared(f.id)).toBe(true);
  });

  it('starts automatically with a team credential and accepts team commands with any or no requester', async () => {
    const token = new Token(); token.userId = undefined;
    const credential = 'bzy_team_fixture_secret';
    const tokenSource = vi.fn(() => token);
    const platform = new Platform();
    const sessions = [requestId(), requestId()];
    const commands = new Map(sessions.map(session => [requestId(), { session, complete: Promise.withResolvers<RemoteCommandOutcome>() }]));
    const complete = platform.complete.getMockImplementation()!;
    platform.complete.mockImplementation(async (id, outcome) => {
      await complete(id, outcome);
      commands.get(id)?.complete.resolve(outcome);
    });
    const f = await fixture({ credential, token, platform, connector: cwd => ({ tokenSource,
      remote: { share: 'all', projects: [{ id: 'workspace', name: 'Team workspace', path: cwd }] },
    }) });
    expect(f.connector.status().state).toBe('connected');
    expect(f.secrets.read).toHaveBeenCalledWith('remote', 'pat');
    expect(tokenSource).toHaveBeenCalledWith(expect.objectContaining({ pat: credential }));
    f.platform.rows = [...commands].map(([id, { session }], index) => ({ id, ...(index ? { requester: hostB } : {}),
      command: { op: 'sessions.create', params: { project: 'workspace', sessionId: session } }, automation: { source: 'nightly' }, expiresAt: now + 1000, state: 'claimed' }));
    f.platform.notify(); await f.clock.tick();
    for (const [id, { session, complete }] of commands) {
      await expect(complete.promise).resolves.toMatchObject({ re: id, outcome: 'accepted', result: { sessionId: session } });
      expect(f.store.session(session).id).toBe(session);
      expect(f.connector.isShared(session)).toBe(true);
    }
    expect(JSON.stringify(f.connector.status())).not.toContain(credential);
  });

  it('claims on host-channel resubscribe without waiting for a notification or heartbeat', async () => {
    const f = await fixture(); const time = f.clock.now(); f.platform.claim.mockClear();
    f.platform.subscribed(); await f.clock.tick(0); expect(f.platform.claim).toHaveBeenCalledTimes(1);
    f.platform.subscribed(); await f.clock.tick(0); expect(f.platform.claim).toHaveBeenCalledTimes(2);
    expect(f.clock.now()).toBe(time); expect(f.platform.heartbeat).not.toHaveBeenCalled();
  });

  it('registers capabilities and canonical projects, without publishing absolute paths, then re-registers edits and heartbeats', async () => {
    const f = await fixture(); expect(f.platform.registration[0]).toMatchObject({ rowSchemaVersion: 1, capabilities: {
      operations: ['sessions.create', 'prompt', 'steer', 'follow_up', 'cancel', 'interaction.answer', 'set_model', 'set_thinking', 'command.invoke', 'compact'], interactionKinds: ['select', 'confirm', 'input', 'editor', 'tool_approval', 'dependency', 'form'], features: ['sessions.create.instructions', 'sessions.create.session-id'],
    } });
    const status = await f.connector.configure({ action: 'open_project', path: f.cwd }); await f.clock.tick();
    expect(status.projects[0]).toMatchObject({ path: f.cwd, name: 'work' });
    expect(f.platform.registration.at(-1)!.projects).toEqual(status.projects.map(project => ({ ...project, path: '.' })));
    await f.connector.configure({ action: 'close_project', id: status.projects[0]!.id }); await f.clock.tick();
    expect(f.platform.registration.at(-1)!.projects).toEqual([]); await f.clock.tick(100); expect(f.platform.heartbeat).toHaveBeenCalled();
  });

  it.each(['invalid_pat', 'not_a_member', 'host_revoked', 'unsupported_schema'] as const)('stops on %s, retains outbox, notifies attached sessions, and resumes only on login', async reason => {
    const token = new Token(); const f = await fixture({ token }); f.connector.setShared(f.id, true); await f.clock.tick();
    await f.registry.attach(f.id, { principal: 'test', kind: 'tui' });
    token.failure = new HostTokenExchangeError(reason, pat, reason === 'unsupported_schema' ? { protocol: [1], rowSchemaVersion: [2] } : undefined);
    f.platform.publish.mockRejectedValueOnce(new PlatformError('revoked', pat)); f.change(); await f.clock.tick();
    expect(f.connector.status()).toMatchObject({ state: 'stopped', reason, pending: 1 }); expect(f.connector.setupNeeds()).toEqual([{ code: 'remote', message: expect.any(String) }]);
    expect(f.registry.projection(f.id).presentations()).toContainEqual(expect.objectContaining({ id: 'remote-stopped', kind: 'notification', level: 'warning' }));
    if (reason === 'unsupported_schema') expect(f.connector.status().supported).toEqual({ protocol: [1], rowSchemaVersion: [2] });
    expect(JSON.stringify(f.connector.status())).not.toContain(pat); await f.clock.tick(10000); expect(f.connector.status().state).toBe('stopped');
    token.failure = undefined; await f.login();
    expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 });
  });

  it('reports a 426 on initial exchange without preventing local work', async () => {
    const token = new Token(); token.failure = new HostTokenExchangeError('unsupported_schema', 'unsupported', { protocol: [2], rowSchemaVersion: [2, 3] });
    const f = await fixture({ token }); expect(f.connector.status()).toMatchObject({ state: 'stopped', supported: { protocol: [2], rowSchemaVersion: [2, 3] } });
    expect(() => f.change()).not.toThrow(); expect(f.platform.register).not.toHaveBeenCalled();
  });

  it('claims on connect, notifications and heartbeat; sorts commands and only forgets after successful completion', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const id = requestId(); f.platform.rows = [{ id, requester: user, command: { op: 'cancel', session: f.id, params: {} }, expiresAt: now + 1000, state: 'claimed' }];
    const submit = vi.spyOn(f.server, 'submitRemote');
    f.platform.complete.mockRejectedValueOnce(new PlatformError('retry', 'offline')); f.platform.notify(); await f.clock.tick();
    expect(f.connector.status().state).toBe('offline'); expect(submit).toHaveBeenCalledTimes(1);
    expect(f.store.database.record('command', id)).toBeDefined();
    await f.clock.tick(1001); expect(submit).toHaveBeenCalledTimes(1); expect(f.platform.complete).toHaveBeenCalledTimes(2); expect(f.store.database.record('command', id)).toBeUndefined();
    const claimed = f.platform.claim.mock.calls.length; await f.clock.tick(100); expect(f.platform.claim.mock.calls.length).toBeGreaterThan(claimed);
  });

  it('invokes remote skills but never runs or suggests extension commands', async () => {
    const handler = vi.fn();
    const f = await fixture({ session: { skill: true, extension: pi => {
      for (const name of ['skill:shared-test-skills', 'skill:shared-test-skillss']) pi.registerCommand(name, { description: 'Synthetic command', handler });
    } } });
    f.connector.setShared(f.id, true); await f.clock.tick();
    const invoke = async (name: string, delivery?: 'follow_up') => {
      const id = requestId();
      f.platform.rows = [{ id, requester: user, expiresAt: now + 1000, state: 'claimed', command: {
        op: 'command.invoke', session: f.id, params: { name, arguments: delivery ?? 'direct skill argument', ...(delivery ? { delivery } : {}) },
      } }];
      f.platform.notify(); await f.clock.tick();
      await vi.waitFor(() => expect(f.platform.complete).toHaveBeenCalledWith(id, expect.anything()));
      return f.platform.complete.mock.calls.find(([candidate]) => candidate === id)?.[1];
    };
    for (const delivery of [undefined, 'follow_up'] as const) {
      expect(await invoke('skill:shared-test-skill', delivery)).toMatchObject({ outcome: 'accepted', result: { status: 'started', runId: expect.any(String) } });
      await vi.waitFor(() => expect(f.store.session(f.id).run.state).toBe('idle'));
    }
    expect(await invoke('skill:shared-test-skills')).toMatchObject({ outcome: 'rejected', error: { code: 'unavailable',
      message: 'Unknown or unavailable command: /skill:shared-test-skills. Did you mean /skill:shared-test-skill?',
    } });
    expect(handler).not.toHaveBeenCalled();
    const users = f.registry.projection(f.id).snapshot().history.entries.filter(entry => entry.role === 'user');
    expect(users.slice(-2)).toMatchObject(['direct skill argument', 'follow_up'].map(args => ({
      content: [{ type: 'text', text: expect.stringContaining(`Loaded skill instructions from private fixture.\n</skill>\n\n${args}`) }],
    })));
  });

  it('creates web sessions as always shared before dispatching the initial prompt', async () => {
    const f = await fixture(); const status = await f.connector.configure({ action: 'open_project', path: f.cwd });
    const id = requestId(); f.platform.rows = [{ id, requester: user, command: { op: 'sessions.create', params: { project: status.projects[0]!.id, prompt: { text: 'from web' } } }, expiresAt: now + 1000, state: 'claimed' }];
    const completed = Promise.withResolvers<RemoteCommandOutcome>();
    const complete = f.platform.complete.getMockImplementation()!;
    f.platform.complete.mockImplementation(async (command, outcome) => {
      await complete(command, outcome);
      if (command === id) completed.resolve(outcome);
    });
    const submit = f.server.submitRemote.bind(f.server);
    const atPrompt = vi.fn();
    vi.spyOn(f.server, 'submitRemote').mockImplementation((request, remote) => {
      if (request.op === 'prompt') atPrompt(request.session, f.connector.store.session(request.session!));
      return submit(request, remote);
    });
    f.platform.notify(); await f.clock.tick();
    const outcome = await completed.promise;
    expect(outcome).toMatchObject({ outcome: 'accepted', result: { sessionId: expect.any(String) } });
    const [session] = atPrompt.mock.calls[0]!;
    expect(atPrompt).toHaveBeenCalledExactlyOnceWith(session, expect.objectContaining({ origin: 'web', shared: true }));
    expect(f.connector.store.session(session)).toMatchObject({ origin: 'web', shared: true });
    expect(() => f.connector.setShared(session, false)).toThrow(/Web-created/u);
    expect(outcome).toMatchObject({ outcome: 'accepted', result: { sessionId: session } });
  });

  it('stops new command claims on drain, resumes on abandoned drain, closes platform and token on stop', async () => {
    const f = await fixture(); const count = f.platform.claim.mock.calls.length;
    f.connector.beginDrain(); f.platform.notify(); await f.clock.tick(100); expect(f.platform.claim).toHaveBeenCalledTimes(count);
    f.connector.endDrain(); await f.clock.tick(); expect(f.platform.claim.mock.calls.length).toBeGreaterThan(count);
    await f.connector.stop(); expect(f.token.stop).toHaveBeenCalled(); expect(f.platform.close).toHaveBeenCalled(); expect(f.clock.jobs.size).toBe(0);
  });

  it('logout removes only credentials, keeps records and pending outbox, and disconnects', async () => {
    const f = await fixture(); f.platform.publish.mockRejectedValueOnce(new PlatformError('retry', 'offline')); f.connector.setShared(f.id, true); await f.clock.tick();
    const count = f.connector.outbox.pendingCount(); expect(await f.connector.configure({ action: 'logout' })).toMatchObject({ configured: false, state: 'off', pending: count });
    expect(f.secrets.remove).toHaveBeenCalledWith('remote', 'pat'); expect(f.connector.store.session(f.id)?.backfilled).toBe(true); expect(f.token.stop).toHaveBeenCalled();
    expect(f.platform.close).toHaveBeenCalled();
  });

  it('does not expose the machine credential or host token in settings, errors or status', async () => {
    const f = await fixture({ configured: false }); f.secrets.write.mockRejectedValueOnce(new Error(pat));
    const params = { action: 'login', apiUrl: 'https://app.example.test/base', credential: pat } as const;
    await expect(f.connector.configure(params)).rejects.toMatchObject({
      code: 'unavailable', message: 'Remote credentials could not be saved. Run /remote login to retry.',
    });
    expect(f.connector.status()).toMatchObject({ apiUrl: 'https://app.example.test', state: 'off', configured: false });
    await f.connector.configure(params); await f.clock.tick();
    const settings = f.store.database.record('settings', 'settings')!;
    const status = JSON.stringify(f.connector.status());
    for (const secret of [pat, 'host-token-not-for-status']) {
      expect(settings).not.toContain(secret); expect(status).not.toContain(secret);
    }
  });
});

async function wire(f: Awaited<ReturnType<typeof fixture>>) {
  const socket = await connectLocalIpc(f.owner.target);
  cleanups.push(async () => { socket.destroy(); });
  const decoder = new JsonLineDecoder();
  const pending = new Map<string, (value: Record<string, any>) => void>();
  socket.on('data', (data: Buffer) => { for (const frame of decoder.push(data)) {
    const value = frame as Record<string, any>; pending.get(value.re)?.(value);
  } });
  async function request(op: string, params = {}, session?: string) {
    const id = requestId();
    return new Promise<Record<string, any>>((resolve, reject) => {
      const timer = setTimeout(() => { pending.delete(id); reject(new Error(`No response to ${op}`)); }, 2000);
      pending.set(id, value => { clearTimeout(timer); pending.delete(id); resolve(value); });
      socket.write(encodeFrame({ v: 1, id, op, params, ...(session ? { session } : {}) }));
    });
  }
  const hello = await request('hello', { protocol: 1, clientVersion: 'test', kind: 'tui', target: protocolTarget(f.owner.target), interactionKinds: [] });
  return { request, hello };
}

it('advertises remote operations only when wired, handles host ops without admission, and admits session.remote durably', async () => {
  const f = await fixture({ configured: false, wired: false }); await f.server.start();
  const before = await wire(f); expect(before.hello.result.operations).not.toEqual(expect.arrayContaining(['remote.status', 'remote.configure', 'session.remote']));
  f.server.setRemote(f.connector); const client = await wire(f);
  expect(client.hello.result.operations).toEqual(expect.arrayContaining(['remote.status', 'remote.configure', 'session.remote']));
  expect(await client.request('remote.status')).toMatchObject({ outcome: 'accepted', result: { configured: false, state: 'off' } });
  const malformedCredential = 'invalid-wire-credential';
  const invalid = await client.request('remote.configure', { action: 'login', apiUrl, credential: malformedCredential });
  expect(invalid).toMatchObject({ outcome: 'rejected', error: { code: 'invalid_request' } });
  expect(JSON.stringify(invalid)).not.toContain(malformedCredential);
  expect(f.secrets.write).not.toHaveBeenCalled();
  expect(f.store.request(invalid.re)).toBeUndefined();
  const response = await client.request('remote.configure', { action: 'login', apiUrl, credential: pat });
  expect(response).toMatchObject({ outcome: 'accepted', result: { configured: true, registration: { installId: f.connector.store.settings().installId } } });
  expect(JSON.stringify(response)).not.toContain(pat);
  expect(f.secrets.write).toHaveBeenCalledExactlyOnceWith('remote', 'pat', pat);
  expect(f.store.request(response.re)).toBeUndefined();
  expect(f.store.snapshot().requests).toHaveLength(0);
  await client.request('attach', { expected: f.owner.identity }, f.id);
  const result = await client.request('session.remote', { shared: true }, f.id);
  expect(result.outcome).toBe('accepted'); expect(f.store.snapshot().requests).toContainEqual(expect.objectContaining({ op: 'session.remote', phase: 'terminal' }));
  expect(JSON.stringify(f.store.snapshot())).not.toContain(pat);
});

it('composes actionable remote setup needs into host.status after a stop', async () => {
  const token = new Token(); token.failure = new HostTokenExchangeError('invalid_pat', pat);
  const f = await fixture({ token }); await f.server.start(); const client = await wire(f);
  expect(await client.request('host.status')).toMatchObject({ outcome: 'accepted', result: { setupNeeds: [{ code: 'remote', message: expect.stringContaining('/remote login') }] } });
});

it('executes claimed commands in UUID order', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  const first = '01a12345-0000-7000-8000-000000000001'; const second = '01a12345-0000-7000-8000-000000000002';
  f.platform.rows = [second, first].map(id => ({ id, requester: user, command: { op: 'cancel', session: f.id, params: {} }, expiresAt: now + 1000, state: 'claimed' }));
  f.platform.notify(); await f.clock.tick();
  expect(f.platform.complete.mock.calls.map(([id]) => id)).toEqual([first, second]);
});

it('preserves local operation and bounds shutdown while a platform request is hung', async () => {
  const f = await fixture(); f.platform.publish.mockImplementationOnce(() => new Promise(() => {}));
  f.connector.setShared(f.id, true); await f.clock.tick(); expect(() => f.change()).not.toThrow();
  const stopped = f.connector.stop(); await f.clock.tick(11); await stopped;
  expect(f.platform.close).toHaveBeenCalled(); expect(f.token.stop).toHaveBeenCalled();
  await f.clock.tick(1000); expect(f.connector.outbox.pendingCount()).toBeGreaterThan(0);
});

it('does not let an old hanging connect install itself after login or shutdown', async () => {
  let complete!: (platform: ConnectorPlatform) => void;
  const platform = new Platform();
  const f = await fixture({ connector: { connect: () => new Promise(resolve => { complete = resolve; }) } });
  const stopped = f.connector.stop(); await f.clock.tick(11); await stopped;
  complete(platform); await f.clock.tick();
  expect(platform.close).toHaveBeenCalledTimes(1); expect(platform.register).not.toHaveBeenCalled();
});

it('publishes an empty shared:true transition on re-enable without requiring a live change', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  f.connector.setShared(f.id, false); await f.clock.tick(); expect(f.platform.publications.at(-1)!.session.shared).toBe(false);
  f.connector.setShared(f.id, true); await f.clock.tick();
  expect(f.platform.publications.at(-1)).toMatchObject({ session: { shared: true }, events: [] });
  expect(f.connector.store.session(f.id)?.sharedPending).toBe(false);
});

it('reconnects instead of stopping when an expired RPC token can be refreshed successfully', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  f.platform.publish.mockRejectedValueOnce(new PlatformError('revoked', 'expired JWT')); f.change(); await f.clock.tick();
  expect(f.token.invalidate).toHaveBeenCalled(); expect(f.connector.status().state).toBe('offline');
  await f.clock.tick(1001); await f.clock.tick(); expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 });
});

it('recovers a committed initial backfill after the separate session marker was lost', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await new Promise<void>(resolve => setImmediate(resolve));
  const pending = f.connector.outbox.pending(f.id); expect(pending.length).toBeGreaterThan(0);
  const record = f.connector.store.session(f.id)!; f.connector.store.setSession(f.id, { ...record, backfilled: false });
  await f.restart(); expect(f.platform.publications.flatMap(row => row.events)).toHaveLength(pending.length);
  expect(f.connector.store.session(f.id)?.backfilled).toBe(true);
});

it('re-records current state after a lost backfill marker when the record cannot prove it', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await new Promise<void>(resolve => setImmediate(resolve));
  const pending = f.connector.outbox.pending(f.id);
  const { stateRecorded: _stateRecorded, ...record } = f.connector.store.session(f.id)!; f.connector.store.setSession(f.id, { ...record, backfilled: false });
  await f.restart();
  expect(f.platform.publications.flatMap(row => row.events).map(event => event.change.type)).toEqual([...pending.map(entry => entry.change.type), 'model.updated', 'run.updated', 'metadata.updated']);
  expect(f.connector.store.session(f.id)).toMatchObject({ backfilled: true, stateRecorded: true });
});

it('defers snapshot reads until the projection observer has returned and drops snapshot-covered live changes', async () => {
  const f = await fixture(); const snapshot = vi.spyOn(f.registry.projection(f.id), 'snapshot');
  f.connector.setShared(f.id, true); f.change('inside observer');
  expect(snapshot).not.toHaveBeenCalled(); expect(f.connector.outbox.pendingCount()).toBe(0);
  await f.clock.tick();
  expect(snapshot).toHaveBeenCalledTimes(1);
  expect(f.platform.publications.flatMap(row => row.events).filter(event => event.change.type === 'metadata.updated' && event.change.title === 'inside observer')).toHaveLength(1);
});

it('retries a non-storage backfill failure only on later publishable changes, with throttling', async () => {
  const f = await fixture(); const projection = f.registry.projection(f.id);
  const original = projection.snapshot.bind(projection);
  const snapshot = vi.spyOn(projection, 'snapshot').mockImplementation(() => { throw new Error('Session has no selected model'); });
  f.connector.setShared(f.id, true); await f.clock.tick();
  expect(snapshot).toHaveBeenCalledTimes(1); expect(f.connector.store.session(f.id)?.backfilled).toBe(false);
  for (let i = 0; i < 10; i++) f.change(`not yet ${i}`);
  await f.clock.tick(); expect(snapshot).toHaveBeenCalledTimes(1); expect(f.connector.outbox.pendingCount()).toBe(0);
  await f.clock.tick(1001);
  projection.setPresentation({ id: 'no-backfill', kind: 'notification', level: 'info', text: 'presentation only' });
  projection.publish({ type: 'catalog.updated', catalog: projection.catalog() });
  const publish = (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish.bind(f.registry);
  publish({ v: 1, session: f.id, stream: { id: 'text', message: 'm', kind: 'text', offset: 0 }, text: 'text only' });
  await f.clock.tick(); expect(snapshot).toHaveBeenCalledTimes(1);
  snapshot.mockImplementation(original); f.change('retry succeeded'); await f.clock.tick(); await f.clock.tick();
  expect(snapshot).toHaveBeenCalledTimes(2); expect(f.connector.store.session(f.id)?.backfilled).toBe(true);
  expect(f.connector.status().message).toBeUndefined();
  expect(f.platform.publications.flatMap(row => row.events).filter(event => event.change.type === 'metadata.updated').map(event => event.change.title)).toEqual(['retry succeeded']);
});

it('skips and counts an unrepresentable change without consuming its sequence or stopping recording', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  const before = f.connector.outbox.acked(f.id);
  const publish = (f.registry as unknown as { publish(value: import('../src/daemon/projection.js').ProjectionOutput): void }).publish.bind(f.registry);
  publish({ v: 1, session: f.id, rev: 10000, change: { type: 'message.completed', message: {
    id: 'large', entryId: 'large', role: 'assistant', timestamp: now, content: [{ type: 'text', text: 'large structure' }], details: Array.from({ length: 600000 }, () => 0),
  } } });
  expect(f.connector.outbox.nextSeq(f.id)).toBe(before + 1);
  expect(f.connector.status().message).toContain('1 changes could not be published');
  f.change('still recording'); await f.clock.tick();
  expect(f.platform.publications.at(-1)!.events.map(event => event.seq)).toEqual([before + 1]);
  expect(f.connector.store.session(f.id)?.skippedChanges).toBe(1);
  await f.restart(); expect(f.connector.status().message).toContain('1 changes could not be published');
});

it('uploads nothing when unshared before first connect, then backfills fresh from seq 1', async () => {
  let connect!: (value: ConnectorPlatform) => void;
  const f = await fixture({ connector: { connect: () => new Promise(resolve => { connect = resolve; }) } });
  f.connector.setShared(f.id, true); f.change('before off'); await f.clock.tick();
  expect(f.connector.outbox.pendingCount()).toBeGreaterThan(0);
  f.connector.setShared(f.id, false);
  expect(f.connector.store.session(f.id)).toMatchObject({ backfilled: false, unsharedPending: false });
  expect(f.connector.outbox.pendingCount()).toBe(0);
  connect(f.platform); await f.clock.tick(); await f.clock.tick(); expect(f.platform.publish).not.toHaveBeenCalled();
  f.change('fresh on'); f.connector.setShared(f.id, true); await f.clock.tick();
  expect(f.platform.publications[0]!.events[0]!.seq).toBe(1);
  expect(f.platform.publications.flatMap(row => row.events).filter(event => event.change.type === 'metadata.updated').map(event => event.change.title)).toEqual(['fresh on']);
});

it.each([false, true])('drops pending outboxes and remote records on local delete (published=%s)', async published => {
  const f = await fixture({ connector: published ? {} : { connect: async () => { throw new PlatformError('retry', 'offline'); } } });
  f.connector.setShared(f.id, true); await f.clock.tick();
  if (published) f.platform.publish.mockRejectedValueOnce(new PlatformError('retry', 'offline'));
  f.change('pending before delete'); await f.clock.tick(); expect(f.connector.outbox.pendingCount()).toBeGreaterThan(0);
  const deletion = { v: 1 as const, id: requestId(), op: 'session.delete' as const, session: f.id, params: {} };
  await new OrderedAdmission(f.store).submit(deletion, f.server.principal, admitted => ({
    response: f.registry.deleteAdmitted(admitted.request.id, f.id).then(() => ({ v: 1, re: deletion.id, outcome: 'accepted', result: {} })),
  }));
  if (published) {
    expect(f.connector.store.session(f.id)?.unsharedPending).toBe(true);
    await f.clock.tick(1001); await f.clock.tick();
    expect(f.platform.publications.at(-1)).toMatchObject({ session: { shared: false }, events: [] });
  }
  expect(f.connector.outbox.pendingCount()).toBe(0); expect(f.connector.store.session(f.id)).toBeUndefined();
  expect(f.connector.outbox.sessions()).not.toContain(f.id); expect(f.connector.store.sessions()).not.toContain(f.id);
});

it('stops recording on the pending cap but still drains the durable backlog and warns about the hole', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  f.change('already pending');
  const append = vi.spyOn(f.connector.outbox, 'append').mockImplementation(() => { throw new RemoteOutboxCapacityError(); });
  f.change('over cap'); f.change('during cap block');
  expect(append).toHaveBeenCalledTimes(1); expect(f.connector.status().message).toContain('64 MiB');
  expect(f.connector.status().message).toContain('will not be uploaded');
  append.mockRestore(); await f.clock.tick(); expect(f.connector.outbox.pendingCount()).toBe(0);
  expect(f.platform.publications.at(-1)!.events).toHaveLength(1);
  expect(f.platform.publications.at(-1)!.events[0]!.change).toMatchObject({ title: 'already pending' });
});

it.each(['accepted', 'forbidden'] as const)('does not recreate a deleted remote record after an in-flight upload is %s', async outcome => {
  const f = await fixture(); let finish!: () => void;
  f.platform.publish.mockImplementationOnce((_session, events) => new Promise<number>((resolve, reject) => {
    finish = () => outcome === 'accepted' ? resolve(events.at(-1)!.seq) : reject(new PlatformError('forbidden', 'forbidden'));
  }));
  f.connector.setShared(f.id, true); await f.clock.tick(); expect(f.platform.publish).toHaveBeenCalledTimes(1);
  const deletion = { v: 1 as const, id: requestId(), op: 'session.delete' as const, session: f.id, params: {} };
  await new OrderedAdmission(f.store).submit(deletion, f.server.principal, admitted => ({
    response: f.registry.deleteAdmitted(admitted.request.id, f.id).then(() => ({ v: 1, re: deletion.id, outcome: 'accepted', result: {} })),
  }));
  finish(); await f.clock.tick(); await f.clock.tick();
  expect(f.connector.store.session(f.id)).toBeUndefined(); expect(f.connector.outbox.pendingCount()).toBe(0);
});

it('surfaces an asynchronous group-commit storage failure and stops later recording', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  const append = vi.spyOn(f.store.database, 'insertOutbox').mockImplementation(() => { throw new RemoteStorageError(pat); });
  f.change('failed group commit'); await new Promise<void>(resolve => setImmediate(resolve));
  expect(f.connector.status().message).toContain('Recording failed');
  expect(f.connector.status().message).toContain('will not be uploaded');
  expect(JSON.stringify(f.connector.status())).not.toContain(pat);
  const calls = append.mock.calls.length; f.change('after failed group commit');
  await new Promise<void>(resolve => setImmediate(resolve)); expect(append).toHaveBeenCalledTimes(calls);
});

it('bounds live changes held for an unavailable first snapshot', async () => {
  const f = await fixture(); vi.spyOn(f.registry.projection(f.id), 'snapshot').mockImplementation(() => { throw new Error('snapshot unavailable'); });
  f.connector.setShared(f.id, true); await f.clock.tick();
  const publish = (f.registry as unknown as { publish(value: import('../src/daemon/projection.js').ProjectionOutput): void }).publish.bind(f.registry);
  for (let index = 0; index < 8; index++) publish({ v: 1, session: f.id, rev: index + 1, change: { type: 'message.completed', message: {
    id: `m${index}`, entryId: `e${index}`, role: 'assistant', timestamp: now, content: [{ type: 'text', text: 'a'.repeat(700000) }],
  } } });
  const buffers = (f.connector as unknown as { buffered: Map<string, { bytes: number }> }).buffered;
  expect(buffers.get(f.id)!.bytes).toBeLessThanOrEqual(4 * 1024 * 1024);
  expect(f.connector.outbox.pendingCount()).toBe(0); expect(f.connector.store.session(f.id)?.backfilled).toBe(false);
});

it('redacts credentials split across streaming chunks while retaining offsets', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  const publish = (f.registry as unknown as { publish(value: TextStreamEvent): void }).publish.bind(f.registry);
  let offset = 0;
  for (const text of ['hello fln_', 'pat_secret', ' and Bear', 'er host-token', ' now']) {
    publish({ v: 1, session: f.id, stream: { id: 'safe', message: 'safe-message', kind: 'text', offset }, text });
    offset += text.length;
  }
  const sent = f.platform.realtime.sendText.mock.calls.map(([event]) => event);
  const text = sent.map(event => event.text).join('');
  expect(text).not.toContain('fln_pat_secret'); expect(text).not.toContain('host-token'); expect(text).toContain('hello');
  expect(sent[0]!.stream.offset).toBe(0);
  for (let index = 1; index < sent.length; index++) expect(sent[index]!.stream.offset).toBe(sent[index - 1]!.stream.offset + sent[index - 1]!.text.length);
});

it('serializes project registration and catches project changes during initial connect', async () => {
  const platform = new Platform(); let release!: () => void;
  platform.register.mockImplementationOnce(async registration => { platform.registration.push(registration); await new Promise<void>(resolve => { release = resolve; }); });
  const f = await fixture({ platform }); expect(f.connector.status().state).toBe('connecting');
  await f.connector.configure({ action: 'open_project', path: f.cwd }); release(); await f.clock.tick();
  expect(f.connector.status().state).toBe('connected'); expect(platform.registration.at(-1)!.projects).toHaveLength(1);
});

it('returns a safe actionable status when reopening an unreadable outbox', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick(); f.connector.status();
  f.store.database.transaction(() => f.store.database.putRecord('outbox_cursor', f.id, pat));
  await f.restart();
  expect(() => f.change()).not.toThrow();
  expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining('counts may be stale') });
  expect(JSON.stringify(f.connector.status())).not.toContain(pat);
});

it.each(['invalid', 'sequence_gap'] as const)('isolates a poison %s publication until daemon restart, without starving another session', async kind => {
  const f = await fixture();
  const other = await f.createStartedSession();
  const publish = f.platform.publish.getMockImplementation()!;
  f.platform.publish.mockImplementation(async (session, events) => {
    if (session.session === f.id) throw new PlatformError(kind, pat);
    return publish(session, events);
  });
  f.connector.setShared(f.id, true); f.connector.setShared(other.sessionId, true); await f.clock.tick();
  expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining(f.id) });
  expect(JSON.stringify(f.connector.status())).not.toContain(pat);
  expect(f.platform.publications.some(row => row.session.session === other.sessionId)).toBe(true);
  expect(f.connector.outbox.pending(f.id).length).toBeGreaterThan(0);
  expect(f.connector.outbox.pending(other.sessionId)).toEqual([]);
  const attempts = () => f.platform.publish.mock.calls.filter(([session]) => session.session === f.id).length;
  expect(attempts()).toBe(1);
  f.change(); await f.clock.tick(100); expect(attempts()).toBe(1);
  f.platform.publish.mockImplementation(publish);
  f.platform.heartbeat.mockRejectedValueOnce(new PlatformError('retry', 'offline'));
  await f.clock.tick(100); await f.clock.tick(1001); await f.clock.tick();
  expect(f.connector.status().state).toBe('connected'); expect(attempts()).toBe(1);
  await f.restart();
  expect(attempts()).toBe(2); expect(f.connector.outbox.pending(f.id)).toEqual([]);
});

it.each(['invalid', 'sequence_gap'] as const)('records changes during %s publication quarantine and publishes the contiguous backlog after restart', async kind => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  const acked = f.connector.outbox.acked(f.id);
  f.platform.publish.mockRejectedValueOnce(new PlatformError(kind, 'quarantined', kind === 'sequence_gap' ? -1 : undefined));
  f.change('triggers quarantine'); await f.clock.tick();
  expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining(f.id) });
  const attempts = f.platform.publish.mock.calls.length;
  f.change('first change during quarantine'); f.change('second change during quarantine'); await f.clock.tick(100);
  expect(f.platform.publish).toHaveBeenCalledTimes(attempts);
  const pending = f.connector.outbox.pending(f.id);
  expect(pending.map(entry => entry.seq)).toEqual([acked + 1, acked + 2, acked + 3]);
  expect(pending.map(entry => entry.change)).toEqual([
    expect.objectContaining({ title: 'triggers quarantine' }),
    expect.objectContaining({ title: 'first change during quarantine' }),
    expect.objectContaining({ title: 'second change during quarantine' }),
  ]);
  await f.restart();
  expect(f.platform.publications.at(-1)!.events.map(event => event.seq)).toEqual(pending.map(entry => entry.seq));
  expect(f.platform.publications.at(-1)!.events.map(event => event.change)).toEqual(pending.map(entry => entry.change));
  expect(f.connector.outbox.pending(f.id)).toEqual([]); expect(f.connector.outbox.acked(f.id)).toBe(acked + 3);
  expect(f.connector.status()).toMatchObject({ state: 'connected', pending: 0 }); expect(f.connector.status().message).toBeUndefined();
});

it('forgets conflicting completed command outcomes and continues later commands', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  const first = '01a12345-0000-7000-8000-000000000001'; const second = '01a12345-0000-7000-8000-000000000002';
  f.platform.rows = [first, second].map(id => ({ id, requester: user, command: { op: 'cancel', session: f.id, params: {} }, expiresAt: now + 1000, state: 'claimed' }));
  f.platform.complete.mockRejectedValueOnce(new PlatformError('conflict', pat));
  f.platform.notify(); await f.clock.tick();
  expect(f.platform.complete.mock.calls.map(([id]) => id)).toEqual([first, second]);
  expect(f.connector.status().state).toBe('connected');
  expect(f.store.database.record('command', first)).toBeUndefined(); expect(f.store.database.record('command', second)).toBeUndefined();
});

it.each(['success', 'invalid', 'retry', 'revoked'] as const)('retries an invalid outcome once with a minimal rejection and proceeds after fallback %s', async fallback => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  const first = '01a12345-0000-7000-8000-000000000001'; const second = '01a12345-0000-7000-8000-000000000002';
  f.platform.rows = [first, second].map(id => ({ id, requester: user, command: { op: 'cancel', session: f.id, params: {} }, expiresAt: now + 1000, state: 'claimed' }));
  f.platform.complete.mockRejectedValueOnce(new PlatformError('invalid', pat));
  if (fallback !== 'success') f.platform.complete.mockRejectedValueOnce(new PlatformError(fallback, pat));
  f.platform.notify(); await f.clock.tick();
  expect(f.platform.complete.mock.calls.map(([id]) => id)).toEqual([first, first, second]);
  expect(f.platform.complete.mock.calls[1]![1]).toEqual({ v: 1, re: first, outcome: 'rejected', error: {
    code: 'unavailable', message: 'Remote command outcome could not be published.', retryable: false,
  } });
  expect(f.connector.status().state).toBe('connected');
  if (fallback === 'success') expect(f.store.database.record('command', first)).toBeUndefined();
  else expect(f.store.database.record('command', first)).toBeDefined();
  expect(f.store.database.record('command', second)).toBeUndefined();
});

it('retains supported row schema versions from an RPC and clears stopped presentations on reconnect and heartbeat', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  await f.registry.attach(f.id, { principal: 'test', kind: 'tui' });
  f.token.failure = new HostTokenExchangeError('retry', 'offline');
  f.platform.publish.mockRejectedValueOnce(new PlatformError('unsupported_schema', pat, undefined, [2, 3]));
  f.change(); await f.clock.tick();
  expect(f.connector.status()).toMatchObject({ state: 'stopped', supported: { protocol: [], rowSchemaVersion: [2, 3] } });
  expect(f.token.invalidate).not.toHaveBeenCalled();
  expect(f.registry.projection(f.id).presentations().some(item => item.id === 'remote-stopped')).toBe(true);
  f.token.failure = undefined;
  await f.login();
  expect(f.registry.projection(f.id).presentations().some(item => item.id === 'remote-stopped')).toBe(false);
  f.registry.projection(f.id).setPresentation({ id: 'remote-stopped', kind: 'notification', level: 'warning', text: 'Stale warning' });
  await f.clock.tick(100);
  expect(f.registry.projection(f.id).presentations().some(item => item.id === 'remote-stopped')).toBe(false);
});

describe('re-review regressions', () => {
  it('quarantines a non-PT check violation without reconnecting or starving sessions and commands (P1)', async () => {
    const connect = vi.fn(async (source: ConnectorTokenSource) => { await source.token(); return platform; });
    const platform = new Platform(); const f = await fixture({ platform, connector: { connect } });
    const other = await f.createStartedSession();
    const publish = platform.publish.getMockImplementation()!;
    platform.publish.mockImplementation(async (session, events) => {
      if (session.session === f.id) throw parsePlatformError({ code: '23514', message: pat }, 400);
      return publish(session, events);
    });
    f.connector.setShared(f.id, true); f.connector.setShared(other.sessionId, true); await f.clock.tick();
    const count = platform.publish.mock.calls.filter(([session]) => session.session === f.id).length;
    const command = requestId();
    platform.rows = [{ id: command, requester: user, command: { op: 'cancel', session: other.sessionId, params: {} }, expiresAt: now + 1000, state: 'claimed' }];
    platform.notify(); await f.clock.tick();
    for (let i = 0; i < 10; i++) await f.clock.tick(70_000);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(platform.publish.mock.calls.filter(([session]) => session.session === f.id)).toHaveLength(count);
    expect(f.connector.store.session(f.id)?.terminal).toBeUndefined();
    expect(f.connector.outbox.pending(f.id).length).toBeGreaterThan(0);
    expect(platform.publications.some(row => row.session.session === other.sessionId)).toBe(true);
    expect(platform.complete).toHaveBeenCalledWith(command, expect.objectContaining({ outcome: 'accepted' }));
    expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining(f.id) });
    expect(JSON.stringify(f.connector.status())).not.toContain(pat);
  });

  it('bounds repeated non-PT 403 publication rejection to one successful token re-exchange', async () => {
    const platform = new Platform();
    const connect = vi.fn(async (source: ConnectorTokenSource) => { await source.token(); return platform; });
    const f = await fixture({ platform, connector: { connect } });
    platform.publish.mockRejectedValue(parsePlatformError({ message: 'WAF blocked content' }, 403));
    f.connector.setShared(f.id, true); await f.clock.tick();
    expect(f.token.invalidate).toHaveBeenCalledTimes(1);
    for (let i = 0; i < 5; i++) await f.clock.tick(70_000);
    expect(connect).toHaveBeenCalledTimes(2); expect(platform.publish).toHaveBeenCalledTimes(2);
    expect(f.token.invalidate).toHaveBeenCalledTimes(1);
    expect(f.connector.store.session(f.id)?.terminal).toBeUndefined();
    expect(f.connector.outbox.pending(f.id).length).toBeGreaterThan(0);
    expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining('after token exchange') });
  });

  it('persists upload intent before sending and unshares after a lost first response, retaining sequence across restart (P2)', async () => {
    const f = await fixture(); const publish = f.platform.publish.getMockImplementation()!;
    f.platform.publish.mockImplementationOnce(async (session, events) => {
      expect(f.connector.store.session(f.id)).toMatchObject({ uploadAttempted: true });
      const record = JSON.parse(f.store.database.record('session', f.id)!);
      expect(record.record.uploadAttempted).toBe(true);
      await publish(session, events);
      throw new PlatformError('retry', 'response lost after commit');
    });
    f.connector.setShared(f.id, true); await f.clock.tick();
    const first = f.platform.publications[0]!.events; const lastSeq = first.at(-1)!.seq;
    f.connector.setShared(f.id, false);
    expect(f.connector.store.session(f.id)).toMatchObject({ backfilled: true, uploadAttempted: true, unsharedPending: true });
    expect(f.connector.outbox.pending(f.id)).toHaveLength(first.length);
    await f.restart();
    expect(f.platform.publications.at(-1)).toMatchObject({ session: { shared: false }, events: [] });
    f.change('private interval'); f.connector.setShared(f.id, true); f.change('public after restart'); await f.clock.tick();
    const resumed = f.platform.publications.at(-1)!.events;
    expect(resumed.map(event => event.seq)).toEqual([...first.map(event => event.seq), lastSeq + 1]);
    expect(resumed.at(-1)!.change).toMatchObject({ title: 'public after restart' });
    expect(resumed.some(event => event.change.type === 'metadata.updated' && event.change.title === 'private interval')).toBe(false);
    expect(f.connector.outbox.nextSeq(f.id)).toBe(lastSeq + 2);
  });

  it('keeps claims and another session publishing after a per-session async storage failure (P3)', async () => {
    const platform = new Platform();
    const connect = vi.fn(async (source: ConnectorTokenSource) => { await source.token(); return platform; });
    const f = await fixture({ platform, connector: { connect } });
    const other = await f.createStartedSession();
    f.connector.setShared(f.id, true); f.connector.setShared(other.sessionId, true); await f.clock.tick();
    const insert = f.store.database.insertOutbox.bind(f.store.database);
    vi.spyOn(f.store.database, 'insertOutbox').mockImplementation((session, seq, bytes, data) => {
      if (session === f.id) throw new RemoteStorageError('disk full');
      return insert(session, seq, bytes, data);
    });
    f.change('failed commit'); await new Promise<void>(resolve => setImmediate(resolve));
    f.registry.projection(other.sessionId).publish({ type: 'metadata.updated', title: 'healthy session', state: 'open', residency: 'warm' });
    const id = requestId();
    platform.rows = [{ id, requester: user, command: { op: 'cancel', session: other.sessionId, params: {} }, expiresAt: now + 1000, state: 'claimed' }];
    platform.notify(); await f.clock.tick();
    for (let i = 0; i < 6; i++) await f.clock.tick(70_000);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(platform.complete).toHaveBeenCalledWith(id, expect.objectContaining({ outcome: 'accepted' }));
    expect(platform.publications.some(row => row.events.some(event => event.change.type === 'metadata.updated' && event.change.title === 'healthy session'))).toBe(true);
    expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining('Recording failed') });
  });

  it('does not reconnect when outbox enumeration fails', async () => {
    const f = await fixture(); vi.spyOn(f.connector.outbox, 'sessions').mockImplementation(() => { throw new RemoteStorageError('disk full'); });
    await f.clock.tick(100); await f.clock.tick(100);
    expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining('Recording failed') });
    expect(f.platform.close).not.toHaveBeenCalled(); expect(f.platform.claim.mock.calls.length).toBeGreaterThan(1);
  });

  it('uses one claim-batch time for slow commands and expires genuinely stale prior claims', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const ids = ['01a12345-0000-7000-8000-000000000001', '01a12345-0000-7000-8000-000000000002', '01a12345-0000-7000-8000-000000000003'];
    const claimedAt = f.clock.time;
    f.platform.rows = ids.map((id, i) => ({ id, requester: user, command: { op: 'cancel', session: f.id, params: {} },
      expiresAt: i === 2 ? claimedAt - 10_000 : claimedAt + 1_000, claimedAt: i === 2 ? claimedAt - 70_000 : claimedAt, state: 'claimed' }));
    const submit = f.server.submitRemote.bind(f.server);
    const dispatch = vi.spyOn(f.server, 'submitRemote').mockImplementation(async (...args) => { f.clock.time += 120_000; return submit(...args); });
    f.platform.notify(); await f.clock.tick();
    expect(dispatch).toHaveBeenCalledTimes(2);
    expect(f.platform.complete.mock.calls.map(([, result]) => result.outcome)).toEqual(['accepted', 'accepted', 'rejected']);
    expect(f.platform.complete.mock.calls[2]![1]).toMatchObject({ error: { code: 'expired' } });
  });

  it('counts a snapshot-covered oversized change only once', async () => {
    const f = await fixture(); const projection = f.registry.projection(f.id); const snapshot = projection.snapshot();
    const message = { id: 'oversized', entryId: 'oversized', role: 'assistant' as const, timestamp: now,
      content: [{ type: 'text' as const, text: 'large' }], details: Array.from({ length: 600_000 }, () => 0) };
    vi.spyOn(projection, 'snapshot').mockReturnValue({ ...snapshot, revision: snapshot.revision + 1, history: { ...snapshot.history, entries: [message] } });
    f.connector.setShared(f.id, true);
    (f.registry as unknown as { publish(value: import('../src/daemon/projection.js').ProjectionOutput): void }).publish({
      v: 1, session: f.id, rev: snapshot.revision + 1, change: { type: 'message.completed', message },
    });
    await f.clock.tick();
    expect(f.connector.store.session(f.id)?.skippedChanges).toBe(1);
  });

  it('runs another claim pass for a notification received while completion is deferred, without polling in a tight loop', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const row = (id: string): ClaimedCommand => ({ id, requester: user, command: { op: 'cancel', session: f.id, params: {} }, expiresAt: now + 1000, state: 'claimed' });
    const first = requestId(); const second = requestId(); const initial = f.platform.claim.mock.calls.length;
    f.platform.claim.mockResolvedValueOnce([row(first)]).mockResolvedValueOnce([row(second)]).mockResolvedValue([]);
    f.platform.complete.mockRejectedValueOnce(new PlatformError('invalid', 'outcome rejected')).mockImplementationOnce(async () => {
      f.platform.notify(); throw new PlatformError('invalid', 'fallback rejected');
    });
    f.platform.notify(); await f.clock.tick();
    expect(f.platform.claim).toHaveBeenCalledTimes(initial + 2);
    expect(f.platform.complete.mock.calls.map(([id]) => id)).toEqual([first, first, second]);
    await f.clock.tick(); expect(f.platform.claim).toHaveBeenCalledTimes(initial + 2);
  });

  it('removes a locally deleted terminal record with a dropped zero cursor and no host', async () => {
    const f = await fixture();
    f.connector.store.setSession(f.id, { shared: false, origin: 'local', backfilled: false, unsharedPending: false, terminal: 'forbidden' });
    f.connector.outbox.drop(f.id);
    const deletion = { v: 1 as const, id: requestId(), op: 'session.delete' as const, session: f.id, params: {} };
    await new OrderedAdmission(f.store).submit(deletion, f.server.principal, admitted => ({
      response: f.registry.deleteAdmitted(admitted.request.id, f.id).then(() => ({ v: 1, re: deletion.id, outcome: 'accepted', result: {} })),
    }));
    expect(f.connector.store.session(f.id)).toBeUndefined(); expect(f.connector.status().message).toBeUndefined();
  });

  it('warns and blocks only the affected recorder when the total pending cap is reached', async () => {
    const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
    const append = vi.spyOn(f.connector.outbox, 'append').mockImplementation(() => { throw new RemoteOutboxCapacityError(f.id, 'total'); });
    f.change('over total cap'); f.change('still blocked');
    expect(append).toHaveBeenCalledTimes(1);
    expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining('256 MiB total') });
  });
});

it('unshares a locally deleted session after an unacknowledged first upload before removing its record', async () => {
  const f = await fixture(); const publish = f.platform.publish.getMockImplementation()!;
  f.platform.publish.mockImplementationOnce(async (session, events) => {
    await publish(session, events); throw new PlatformError('retry', 'lost acknowledgement');
  });
  f.connector.setShared(f.id, true); await f.clock.tick();
  const record = f.connector.store.session(f.id)!; delete record.hostId;
  f.connector.store.setSession(f.id, record);
  const deletion = { v: 1 as const, id: requestId(), op: 'session.delete' as const, session: f.id, params: {} };
  await new OrderedAdmission(f.store).submit(deletion, f.server.principal, admitted => ({
    response: f.registry.deleteAdmitted(admitted.request.id, f.id).then(() => ({ v: 1, re: deletion.id, outcome: 'accepted', result: {} })),
  }));
  expect(f.connector.store.session(f.id)).toMatchObject({ uploadAttempted: true, unsharedPending: true });
  await f.clock.tick(1001); await f.clock.tick();
  expect(f.platform.publications.map(row => row.session.shared)).toEqual([true, false]);
  expect(f.connector.store.session(f.id)).toBeUndefined();
  expect(() => f.connector.outbox.nextSeq(f.id)).toThrow(/permanently/u);
});

it('isolates a corrupt durable session while publishing another session after restart', async () => {
  const f = await fixture(); const other = await f.createStartedSession();
  f.connector.setShared(f.id, true); f.connector.setShared(other.sessionId, true); await f.clock.tick();
  f.change('corrupt pending');
  f.registry.projection(other.sessionId).publish({ type: 'metadata.updated', title: 'intact backlog', state: 'open', residency: 'warm' });
  f.connector.outbox.flush(); await f.connector.stop();
  f.store.database.transaction(() => f.store.database.putRecord('outbox_cursor', f.id, 'invalid'));
  await f.restart();
  expect(f.connector.status()).toMatchObject({ state: 'connected', message: expect.stringContaining('counts may be stale') });
  expect(f.platform.publications.some(row => row.events.some(event => event.change.type === 'metadata.updated' && event.change.title === 'intact backlog'))).toBe(true);
});

it('counts an oversized buffered change not covered by the initial snapshot once', async () => {
  const f = await fixture(); const revision = f.registry.projection(f.id).snapshot().revision;
  f.connector.setShared(f.id, true);
  (f.registry as unknown as { publish(value: import('../src/daemon/projection.js').ProjectionOutput): void }).publish({
    v: 1, session: f.id, rev: revision + 10, change: { type: 'message.completed', message: {
      id: 'large-buffered', entryId: 'large-buffered', role: 'assistant', timestamp: now,
      content: [{ type: 'text', text: 'large' }], details: Array.from({ length: 600_000 }, () => 0),
    } },
  });
  await f.clock.tick();
  expect(f.connector.store.session(f.id)?.skippedChanges).toBe(1);
  expect(f.platform.publications.flatMap(row => row.events).filter(event => event.change.type === "message.completed" && event.change.message.id === "large-buffered")).toEqual([]);
});


it('flushes the buffered outbox tail before stopping', async () => {
  const f = await fixture(); f.connector.setShared(f.id, true); await f.clock.tick();
  const entries = f.connector.outbox.append(f.id, [{ rev: 1000, occurredAt: now, change: {
    type: 'metadata.updated', title: 'shutdown tail', state: 'open', residency: 'warm',
  } }]);
  await f.connector.stop();
  expect(new RemoteOutbox(f.store.database).pending(f.id)).toEqual(entries);
});

describe('RemoteConnector credential login', () => {
  it('advertises the host token registration before login and uses the same values to connect', async () => {
    const token = new Token(); const tokenSource = vi.fn<NonNullable<RemoteConnectorOptions['tokenSource']>>(() => token);
    const f = await fixture({ configured: false, connector: { name: `${'a'.repeat(127)}éz`, daemonVersion: 'test-version', tokenSource } });
    const registration = { installId: f.connector.store.settings().installId, name: 'a'.repeat(127), daemonVersion: 'test-version',
      protocol: PROTOCOL_VERSION, rowSchemaVersion: ROW_SCHEMA_VERSION };
    expect(f.connector.status()).toMatchObject({ configured: false, registration });
    expect(await f.login()).toMatchObject({ configured: true, registration });
    expect(f.secrets.write).toHaveBeenCalledExactlyOnceWith('remote', 'pat', pat);
    expect(tokenSource).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ pat, apiUrl, installId: registration.installId,
      name: registration.name, daemonVersion: registration.daemonVersion }));
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', host: { id: hostA }, registration });
  });

  it('keeps the existing connection until the replacement credential is saved', async () => {
    const previousToken = new Token(); const nextToken = new Token(); const previousPlatform = new Platform(); const nextPlatform = new Platform();
    const tokenSource = vi.fn<NonNullable<RemoteConnectorOptions['tokenSource']>>(() => nextToken).mockReturnValueOnce(previousToken);
    const connect = vi.fn(async (source: ConnectorTokenSource) => { await source.token(); return source === previousToken ? previousPlatform : nextPlatform; });
    const f = await fixture({ connector: { tokenSource, connect } });
    const credential = 'fln_pat_replacement'; const nextUrl = 'https://new.example.test';
    const write = f.secrets.write.getMockImplementation()!; let release!: () => void;
    f.secrets.write.mockImplementationOnce(async (...args) => { await new Promise<void>(resolve => { release = resolve; }); await write(...args); });
    const login = f.connector.configure({ action: 'login', apiUrl: nextUrl, credential }); await f.clock.tick();
    expect(f.connector.store.settings().apiUrl).toBe(nextUrl);
    expect(previousToken.stop).not.toHaveBeenCalled(); expect(previousPlatform.close).not.toHaveBeenCalled();
    expect(connect).toHaveBeenCalledExactlyOnceWith(previousToken);
    release(); await login; await f.clock.tick();
    expect(previousToken.stop).toHaveBeenCalledOnce(); expect(previousPlatform.close).toHaveBeenCalledOnce();
    expect(tokenSource).toHaveBeenLastCalledWith(expect.objectContaining({ pat: credential, apiUrl: nextUrl }));
    expect(connect).toHaveBeenLastCalledWith(nextToken); expect(nextPlatform.register).toHaveBeenCalledOnce();
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', apiUrl: nextUrl });
  });

  it('serializes competing login requests and connects with the last saved credential', async () => {
    const token = new Token(); const tokenSource = vi.fn(() => token);
    const f = await fixture({ configured: false, connector: { tokenSource } });
    const write = f.secrets.write.getMockImplementation()!; let release!: () => void;
    f.secrets.write.mockImplementationOnce(async (...args) => { await new Promise<void>(resolve => { release = resolve; }); await write(...args); });
    const first = f.connector.configure({ action: 'login', apiUrl, credential: pat });
    const second = f.connector.configure({ action: 'login', apiUrl, credential: 'fln_pat_second' });
    await f.clock.tick(); expect(f.secrets.write).toHaveBeenCalledExactlyOnceWith('remote', 'pat', pat);
    release(); await Promise.all([first, second]); await f.clock.tick();
    expect(f.secrets.write).toHaveBeenLastCalledWith('remote', 'pat', 'fln_pat_second');
    expect(tokenSource).toHaveBeenLastCalledWith(expect.objectContaining({ pat: 'fln_pat_second' }));
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected' });
  });

  it('waits for a pending login before removing the credential on logout', async () => {
    const f = await fixture({ configured: false });
    const write = f.secrets.write.getMockImplementation()!; let release!: () => void;
    f.secrets.write.mockImplementationOnce(async (...args) => { await new Promise<void>(resolve => { release = resolve; }); await write(...args); });
    const login = f.connector.configure({ action: 'login', apiUrl, credential: pat });
    const logout = f.connector.configure({ action: 'logout' }); await f.clock.tick();
    expect(f.secrets.write).toHaveBeenCalledOnce(); expect(f.secrets.remove).not.toHaveBeenCalled();
    release(); await login;
    expect(await logout).toMatchObject({ configured: false, state: 'off' });
    expect(f.secrets.remove).toHaveBeenCalledExactlyOnceWith('remote', 'pat'); expect(await f.secrets.read()).toBeUndefined();
  });

  it('resumes sharing after host_revoked with a replacement credential', async () => {
    const token = new Token(); const f = await fixture({ token });
    token.failure = new HostTokenExchangeError('host_revoked', pat);
    f.platform.publish.mockRejectedValueOnce(new PlatformError('revoked', pat));
    f.connector.setShared(f.id, true); await f.clock.tick(); f.change(); await f.clock.tick();
    expect(f.connector.status()).toMatchObject({ state: 'stopped', reason: 'host_revoked' });
    expect(f.connector.setupNeeds()).toEqual([{ code: 'remote', message: expect.stringContaining('/remote login') }]);
    token.failure = undefined;
    await f.login('fln_pat_replacement');
    expect(f.secrets.write).toHaveBeenLastCalledWith('remote', 'pat', 'fln_pat_replacement');
    expect(f.connector.status()).toMatchObject({ configured: true, state: 'connected', pending: 0 });
  });
});

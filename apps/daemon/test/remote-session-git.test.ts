import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, realpath, rm, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { HostAgentRuntime } from '@felan-ai/agent-core';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { SessionGit } from '../src/remote/session-git.js';
import { readPublishedGit } from '../src/workspace/git-metadata.js';
import { createRegistryWorkspace } from '../src/workspace/registry.js';
import { fixtures, offlineModel, realFixture } from './fixtures/registry.js';
import { serverFixture } from './fixtures/server.js';
import { createTestSessionRuntime } from './fixtures/session-runtime.js';

const tempPaths: string[] = [];
const exec = promisify(execFile);
const git = (cwd: string, ...args: string[]) => exec('git', args, { cwd, timeout: 10_000 });
const host = (cwd: string) => new HostAgentRuntime(cwd, { agentStorageRoot: cwd, sessionStorageRoot: cwd, pathAccess: 'host' });
afterEach(async () => {
  for (const dispose of fixtures.splice(0)) await dispose();
  await Promise.all(tempPaths.splice(0).map(path => rm(path, { recursive: true, force: true })));
});

async function repository() {
  const temp = await mkdtemp(join(tmpdir(), 'felan-session-git-'));
  tempPaths.push(temp);
  const parent = await realpath(temp);
  const root = join(parent, 'repo');
  await mkdir(root);
  await git(root, 'init', '--quiet', '--initial-branch=main');
  await git(root, 'config', 'user.name', 'Session Git Test');
  await git(root, 'config', 'user.email', 'session-git@example.test');
  await git(root, 'config', 'commit.gpgsign', 'false');
  return { parent, root };
}

describe('session Git metadata', { timeout: 20_000 }, () => {
  it('opens session Git metadata without an index refresh or configured helpers', async () => {
    const { root } = await repository();
    await writeFile(join(root, '.gitattributes'), 'tracked.txt filter=fixture\n');
    await writeFile(join(root, 'tracked.txt'), 'base\n');
    await git(root, 'add', '.');
    await git(root, 'commit', '--quiet', '-m', 'base');
    await writeFile(join(root, 'tracked.txt'), 'edit\n');
    await utimes(join(root, 'tracked.txt'), 946_684_800, 946_684_800);
    await git(root, 'config', 'core.fsmonitor', 'git --version');
    await git(root, 'config', 'filter.fixture.clean', 'git hash-object --stdin');

    const { registry } = await realFixture();
    const traces: string[] = [];
    const run = HostAgentRuntime.prototype.exec;
    const commands = vi.spyOn(HostAgentRuntime.prototype, 'exec').mockImplementation(async function (this: HostAgentRuntime, command, args, options) {
      if (command !== 'git' || options?.cwd !== root) return run.call(this, command, args, options);
      expect(options.env).toEqual({ GIT_NO_LAZY_FETCH: '1', GIT_OPTIONAL_LOCKS: '0', GIT_ALLOW_PROTOCOL: '' });
      const result = await run.call(this, command, args, { ...options, env: { ...options.env, GIT_TRACE: '1' } });
      traces.push(result.stderr);
      return result;
    });
    try {
      const session = await registry.create({ cwd: root, target: { kind: 'new' }, model: offlineModel });
      await registry.sessionGit.bind(session.sessionId, session.resources.cwd, session.agentRuntime);
      expect(registry.sessionGit.get(session.sessionId, root)).toEqual({ repository: true, worktree: false, branch: 'main' });
      expect(traces).toHaveLength(3);
      expect(traces.join('\n')).not.toMatch(/run_command:.*(?:git --version|git hash-object)/);
      for (const [command, args, options] of commands.mock.calls) {
        if (command === 'git' && options?.cwd === root) {
          expect(args).toContain('core.fsmonitor=false');
          expect(args.find(arg => /^(?:rev-parse|rev-list|symbolic-ref)$/.test(arg))).toBeDefined();
        }
      }
    } finally { commands.mockRestore(); }
  });

  it('does not open a Git process scope if the binding is removed before the read starts', async () => {
    const root = await mkdtemp(join(tmpdir(), 'felan-session-git-'));
    tempPaths.push(root);
    const enter = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    const runtime = host(root);
    const exec = vi.spyOn(runtime, 'exec');
    const canonical = vi.spyOn(runtime.files, 'canonicalPath');
    const sessionGit = new SessionGit();
    const pending = sessionGit.bind('test', root, Object.assign(runtime, {
      async passive<T>(run: () => Promise<T>): Promise<T> {
        enter.resolve();
        await release.promise;
        return run();
      },
    }));
    await enter.promise;
    const removed = sessionGit.remove('test');
    release.resolve();
    await Promise.all([pending, removed]);
    expect(canonical).not.toHaveBeenCalled();
    expect(exec).not.toHaveBeenCalled();
  });

  it.each(['close', 'shutdown'] as const)('aborts and awaits a session Git read on %s', async mode => {
    const { registry, dispose } = await serverFixture({ composition: createTestSessionRuntime() });
    fixtures.push(dispose);
    const { root } = await repository();
    const entered = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    const order: string[] = [];
    const run = HostAgentRuntime.prototype.exec;
    const commands = vi.spyOn(HostAgentRuntime.prototype, 'exec').mockImplementation(async function (this: HostAgentRuntime, command, args, options) {
      if (command !== 'git' || options?.cwd !== root) return run.call(this, command, args, options);
      options.signal?.addEventListener('abort', () => { order.push('abort'); }, { once: true });
      entered.resolve();
      await release.promise;
      order.push('exec settled');
      return { stdout: '', stderr: '', code: 143, killed: true };
    });
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] });
    try {
      const session = await registry.create({ cwd: root, target: { kind: 'new' }, model: offlineModel });
      expect(session.agentRuntime.passive).toBeUndefined();
      await entered.promise;
      const closing = (mode === 'close' ? registry.close(session.sessionId) : registry.shutdown()).then(() => { order.push('disposed'); });
      try {
        expect(order).toEqual(['abort']);
        await new Promise<void>(resolve => setImmediate(resolve));
        expect(order).toEqual(['abort']);
      } finally {
        release.resolve();
        await closing;
      }
      expect(order).toEqual(['abort', 'exec settled', 'disposed']);
      await vi.advanceTimersByTimeAsync(15_000);
      expect(commands.mock.calls.filter(([command, , options]) => command === 'git' && options?.cwd === root)).toHaveLength(1);
    } finally { release.resolve(); vi.useRealTimers(); commands.mockRestore(); }
  });

  it('discovers a repository created after a runtime-backed folder watch starts', async () => {
    const f = await serverFixture({ createComposition: runtimeFactory => createTestSessionRuntime({ runtimeFactory: request => {
      const host = runtimeFactory(request);
      const { watch: _watch, files: _files, ...runtime } = host;
      return { ...runtime, kind: 'daytona', exec(command, args, options) {
        if (command === 'node') return host.exec(process.execPath, args, options);
        if (command === 'env') {
          const git = args.indexOf('git');
          expect(git).toBeGreaterThan(0);
          const env = Object.fromEntries(args.slice(0, git).map(arg => arg.split('=', 2)));
          return host.exec('git', args.slice(git + 1), { ...options, env });
        }
        return host.exec(command, args, options);
      } };
    } }) });
    fixtures.push(f.dispose);
    const { registry, cwd } = f;
    const { sessionId: id, agentRuntime: runtime } = f.root;
    await registry.sessionGit.bind(id, registry.options.store.sessionMetadata(id).cwd, runtime);
    const { snapshot } = await registry.attach(id, { principal: 'test', kind: 'tui' });
    expect(snapshot.git).toBeUndefined();
    expect(runtime.kind).toBe('daytona');
    expect(runtime.watch).toBeUndefined();
    const workspaces = createRegistryWorkspace(registry, undefined, new AbortController().signal);
    const changed = vi.fn();
    const viewer = workspaces.workspace.subscribe(id, changed);
    const gitUpdated = Promise.withResolvers<void>();
    const changes: unknown[] = [];
    const off = registry.subscribe(id, event => {
      if ('change' in event && event.change.type === 'git.updated') {
        changes.push(event.change);
        gitUpdated.resolve();
      }
    });
    const commands = vi.spyOn(runtime, 'exec');
    const reads = () => commands.mock.calls.filter(([command, args]) => command === 'env' && args.includes('--absolute-git-dir')).length;
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    try {
      await viewer.call('watch.start', {}, 'view');
      await registry.sessionGit.bind(id, registry.options.store.sessionMetadata(id).cwd, runtime);
      expect(reads()).toBe(1);
      expect(changes).toEqual([]);
      expect(registry.sessionGit.get(id, cwd)).toBeUndefined();
      await git(cwd, 'init', '--quiet', '--initial-branch=main');
      await git(cwd, '-c', 'user.name=Watch Test', '-c', 'user.email=watch@example.test', '-c', 'commit.gpgsign=false', 'commit', '--quiet', '--allow-empty', '-m', 'base');
      await vi.advanceTimersByTimeAsync(2_000);
      await gitUpdated.promise;
      await registry.sessionGit.bind(id, registry.options.store.sessionMetadata(id).cwd, runtime);
      expect(changed).toHaveBeenCalledExactlyOnceWith({ type: 'event', event: 'watch.changed', data: {} });
      expect(reads()).toBe(2);
      expect(changes).toEqual([{ type: 'git.updated', git: { repository: true, worktree: false, branch: 'main' } }]);
    } finally { off(); await workspaces.close(); vi.useRealTimers(); }
  });

  it('coalesces 300 watch changes into the in-flight Git read and one follow-up', async () => {
    const f = await serverFixture();
    fixtures.push(f.dispose);
    const { registry } = f;
    const { root } = await repository();
    const { sessionId: id, agentRuntime: runtime } = await registry.create({ cwd: root, target: { kind: 'new' }, model: offlineModel });
    await registry.sessionGit.bind(id, registry.options.store.sessionMetadata(id).cwd, runtime);
    const watch = vi.spyOn(runtime, 'watch').mockResolvedValue(() => {});
    const workspaces = createRegistryWorkspace(registry, undefined, new AbortController().signal);
    const viewer = workspaces.workspace.subscribe(id, vi.fn());
    const entered = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    const run = runtime.exec.bind(runtime);
    let reads = 0;
    try {
      await viewer.call('watch.start', {}, 'view');
      await registry.sessionGit.bind(id, registry.options.store.sessionMetadata(id).cwd, runtime);
      vi.spyOn(runtime, 'exec').mockImplementation(async (command, args, options) => {
        if (command === 'git' && args.includes('--absolute-git-dir') && ++reads === 1) {
          entered.resolve();
          await release.promise;
        }
        return run(command, args, options);
      });
      const notify = watch.mock.calls[0]![1];
      await writeFile(join(root, 'burst.txt'), 'first');
      notify();
      await entered.promise;
      for (let index = 1; index < 300; index++) {
        await writeFile(join(root, 'burst.txt'), String(index));
        notify();
      }
      expect(reads).toBe(1);
      release.resolve();
      await registry.sessionGit.bind(id, registry.options.store.sessionMetadata(id).cwd, runtime);
      expect(reads).toBe(2);
    } finally { release.resolve(); await workspaces.close(); }
  });

  it.each(['close', 'move'] as const)('rejects new watcher reads and releases the folder on %s', async mode => {
    const f = await serverFixture();
    fixtures.push(f.dispose);
    const { registry } = f;
    const { root } = await repository();
    const { sessionId: id, agentRuntime: runtime } = await registry.create({ cwd: root, target: { kind: 'new' }, model: offlineModel });
    await registry.sessionGit.bind(id, registry.options.store.sessionMetadata(id).cwd, runtime);
    const watch = vi.spyOn(runtime, 'watch');
    const workspaces = createRegistryWorkspace(registry, undefined, new AbortController().signal);
    const viewer = workspaces.workspace.subscribe(id, vi.fn());
    const entered = Promise.withResolvers<void>();
    const aborted = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    const run = runtime.exec.bind(runtime);
    const order: string[] = [];
    let reads = 0;
    try {
      await viewer.call('watch.start', {}, 'view');
      await registry.sessionGit.bind(id, registry.options.store.sessionMetadata(id).cwd, runtime);
      const notify = watch.mock.calls[0]![1];
      vi.spyOn(runtime, 'exec').mockImplementation(async (command, args, options) => {
        if (command !== 'git' || !args.includes('--absolute-git-dir')) return run(command, args, options);
        reads++;
        options?.signal?.addEventListener('abort', () => { order.push('abort'); notify(); aborted.resolve(); }, { once: true });
        entered.resolve();
        await release.promise;
        order.push('read settled');
        return { stdout: '', stderr: '', code: 143, killed: true };
      });
      notify();
      await entered.promise;
      notify();
      const finished = (mode === 'close' ? registry.close(id) : registry.requestMove(id, f.cwd, 'user')).then(() => { order.push('released'); });
      try {
        await Promise.race([aborted.promise, finished]);
        expect(order).toEqual(['abort']);
        await new Promise<void>(resolve => setImmediate(resolve));
        expect(order).toEqual(['abort']);
      } finally { release.resolve(); await finished; }
      notify();
      expect(order).toEqual(['abort', 'read settled', 'released']);
      expect(reads).toBe(1);
      await rm(root, { recursive: true });
    } finally { release.resolve(); await workspaces.close(); }
  });

  it('does not start automatic Git metadata for child sessions', async () => {
    const { registry, root } = await realFixture();
    const bind = vi.spyOn(registry.sessionGit, 'bind');
    const child = await registry.create({ cwd: root.agentRuntime.cwd, target: { kind: 'new' }, model: offlineModel,
      parentSessionId: root.sessionId, rootSessionId: root.sessionId });
    expect(bind).not.toHaveBeenCalled();
    expect(registry.sessionGit.get(child.sessionId, child.agentRuntime.cwd)).toBeUndefined();
  });

  it('reports the branch, linked worktree and divergence from a nested folder without counting changes', async () => {
    const { parent, root } = await repository();
    await writeFile(join(root, 'tracked.txt'), 'base\n');
    await git(root, 'add', '.');
    await git(root, 'commit', '--quiet', '-m', 'base');
    await git(root, 'branch', 'topic');
    await git(root, 'commit', '--quiet', '--allow-empty', '-m', 'upstream change');
    await git(root, 'remote', 'add', 'origin', 'https://fixture-user:fixture-password@example.test/project.git');
    await git(root, 'update-ref', 'refs/remotes/origin/main', 'HEAD');
    const worktree = join(parent, 'linked');
    await git(root, 'worktree', 'add', '--quiet', worktree, 'topic');
    await git(worktree, 'branch', '--set-upstream-to=origin/main');
    await git(worktree, 'commit', '--quiet', '--allow-empty', '-m', 'local change');
    await writeFile(join(worktree, 'tracked.txt'), 'staged\n');
    await git(worktree, 'add', 'tracked.txt');
    await writeFile(join(worktree, 'tracked.txt'), 'unstaged\n');
    const nested = join(worktree, 'nested');
    await mkdir(nested);
    await writeFile(join(nested, 'untracked.txt'), 'untracked\n');

    expect(await readPublishedGit({ root: nested, runtime: host(nested) }))
      .toEqual({ repository: true, branch: 'topic', worktree: true, ahead: 1, behind: 1 });
    expect(await readPublishedGit({ root, runtime: host(root) })).toEqual({ repository: true, branch: 'main', worktree: false });
    expect(await readPublishedGit({ root: parent, runtime: host(parent) })).toEqual({ repository: false });

    await git(worktree, 'switch', '--quiet', '-c', 'topic-token=fixture-value');
    expect(await readPublishedGit({ root: nested, runtime: host(nested) })).not.toHaveProperty('branch');
  });

  it('runs no Git processes or watches while untouched and refreshes on demand', async () => {
    const { parent, root } = await repository();
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] });
    const metadata = new SessionGit();
    const runtime = host(root);
    const sessionCwd = join(parent, 'session');
    const watch = vi.spyOn(runtime, 'watch');
    const commands = vi.spyOn(runtime, 'exec');
    const branchReads = () => commands.mock.calls.filter(([, args]) => args.includes('symbolic-ref')).length;
    const changed = vi.fn();
    metadata.observe(session => changed(session, metadata.get(session, sessionCwd) ?? metadata.get(session, parent)));
    try {
      await metadata.bind('session', sessionCwd, runtime);
      expect(branchReads()).toBe(1);
      expect(metadata.get('session', sessionCwd)?.branch).toBe('main');
      const initialCalls = commands.mock.calls.length;
      await vi.advanceTimersByTimeAsync(4_999);
      expect(metadata.getAndRefresh('session', sessionCwd)?.branch).toBe('main');
      expect(metadata.bind('session', sessionCwd, runtime)).toBeUndefined();
      await vi.advanceTimersByTimeAsync(60 * 60 * 1_000);
      expect(metadata.bind('session', sessionCwd, runtime)).toBeUndefined();
      expect(commands).toHaveBeenCalledTimes(initialCalls);
      expect(watch).not.toHaveBeenCalled();

      await git(root, 'symbolic-ref', 'HEAD', 'refs/heads/topic');
      expect(metadata.getAndRefresh('session', root)).toBeUndefined();
      expect(commands).toHaveBeenCalledTimes(initialCalls);
      expect(metadata.getAndRefresh('session', sessionCwd)?.branch).toBe('main');
      expect(metadata.getAndRefresh('session', sessionCwd)?.branch).toBe('main');
      await metadata.bind('session', sessionCwd, runtime);
      expect(branchReads()).toBe(2);
      expect(metadata.getAndRefresh('session', sessionCwd)?.branch).toBe('topic');
      expect(metadata.bind('session', sessionCwd, runtime)).toBeUndefined();

      await git(root, 'symbolic-ref', 'HEAD', 'refs/heads/tool');
      await metadata.refresh('session');
      expect(branchReads()).toBe(3);
      expect(metadata.get('session', sessionCwd)?.branch).toBe('tool');

      const moved = host(parent);
      await metadata.bind('session', parent, moved);
      expect(metadata.get('session', sessionCwd)).toBeUndefined();
      expect(metadata.get('session', parent)).toEqual({ repository: false });
      expect(changed.mock.calls).toEqual([
        ['session', { repository: true, worktree: false, branch: 'main' }],
        ['session', { repository: true, worktree: false, branch: 'topic' }],
        ['session', { repository: true, worktree: false, branch: 'tool' }],
        ['session', { repository: false }],
      ]);
      const movedExec = vi.spyOn(moved, 'exec');
      await metadata.unbind('session');
      await vi.advanceTimersByTimeAsync(60 * 60 * 1_000);
      expect(movedExec).not.toHaveBeenCalled();
      expect(branchReads()).toBe(3);
    } finally { await metadata.close(); vi.useRealTimers(); }
  });
});

import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, realpath, rm, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { HostAgentRuntime } from '@felan-ai/agent-core';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { RemoteClock, TimerHandle } from '../src/remote/backoff.js';
import { SessionGit } from '../src/remote/session-git.js';
import { readPublishedGit } from '../src/workspace/git.js';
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

class Clock implements RemoteClock {
  private time = 0;
  private readonly jobs = new Map<TimerHandle, { at: number; run: () => void }>();
  now = () => this.time;
  setTimeout(run: () => void, delay: number): TimerHandle {
    const id = {};
    this.jobs.set(id, { at: this.time + delay, run });
    return id;
  }
  clearTimeout(id: TimerHandle): void { this.jobs.delete(id); }
  advance(ms: number): void {
    this.time += ms;
    for (const [id, job] of this.jobs) if (job.at <= this.time) { this.jobs.delete(id); job.run(); }
  }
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
      await registry.sessionGit.bind(session.sessionId, session.agentRuntime);
      expect(registry.sessionGit.get(session.sessionId, root)).toEqual({ repository: true, worktree: false, branch: 'main' });
      expect(traces.length).toBeGreaterThan(0);
      expect(traces.join('\n')).not.toMatch(/run_command:.*(?:git --version|git hash-object)/);
      for (const [command, args, options] of commands.mock.calls) {
        if (command === 'git' && options?.cwd === root) {
          expect(args).toContain('core.fsmonitor=false');
          expect(args.find(arg => /^(?:rev-parse|rev-list|symbolic-ref)$/.test(arg))).toBeDefined();
        }
      }
    } finally { commands.mockRestore(); }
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

  it('polls Git metadata without a watch and coalesces tool refreshes', async () => {
    const { parent, root } = await repository();
    const clock = new Clock();
    const metadata = new SessionGit(clock);
    const runtime = host(root);
    const watch = vi.spyOn(runtime, 'watch');
    const commands = vi.spyOn(runtime, 'exec');
    const branchReads = () => commands.mock.calls.filter(([, args]) => args.includes('symbolic-ref')).length;
    const changed = vi.fn();
    metadata.observe((session, git) => changed(session, git));
    try {
      await metadata.bind('session', runtime);
      expect(branchReads()).toBe(1);
      expect(metadata.get('session', root)?.branch).toBe('main');

      await git(root, 'symbolic-ref', 'HEAD', 'refs/heads/topic');
      clock.advance(5_000);
      await metadata.bind('session', runtime);
      expect(branchReads()).toBe(2);
      expect(metadata.get('session', root)?.branch).toBe('topic');

      await git(root, 'symbolic-ref', 'HEAD', 'refs/heads/tool');
      void metadata.refresh('session');
      clock.advance(999);
      void metadata.refresh('session');
      expect(branchReads()).toBe(2);
      expect(metadata.get('session', root)?.branch).toBe('topic');
      clock.advance(1);
      await metadata.bind('session', runtime);
      expect(branchReads()).toBe(3);
      expect(metadata.get('session', root)?.branch).toBe('tool');
      expect(watch).not.toHaveBeenCalled();

      const moved = host(parent);
      await metadata.bind('session', moved);
      expect(metadata.get('session', root)).toBeUndefined();
      expect(metadata.get('session', parent)).toEqual({ repository: false });
      expect(changed.mock.calls).toEqual([
        ['session', { repository: true, worktree: false, branch: 'main' }],
        ['session', { repository: true, worktree: false, branch: 'topic' }],
        ['session', { repository: true, worktree: false, branch: 'tool' }],
        ['session', { repository: false }],
      ]);
      const movedExec = vi.spyOn(moved, 'exec');
      await metadata.unbind('session');
      clock.advance(5_000);
      expect(movedExec).not.toHaveBeenCalled();
      expect(branchReads()).toBe(3);
    } finally { await metadata.close(); }
  });
});

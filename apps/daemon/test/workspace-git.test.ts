import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, realpath, rename, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { HostAgentRuntime, type AgentRuntime } from '@felan-ai/agent-core';
import { WORKSPACE_LIMITS } from '@felan-ai/session-protocol';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { gitHandlers as handlers, gitSearchPaths, ignoredEntries } from '../src/workspace/git.js';
import { WorkspaceService } from '../src/workspace/index.js';

const tempPaths: string[] = [];
afterEach(async () => {
  await Promise.all(tempPaths.splice(0).map(path => rm(path, { recursive: true, force: true })));
});

async function workspaceRoot() {
  const temp = await mkdtemp(join(tmpdir(), 'felan-workspace-git-'));
  tempPaths.push(temp);
  return realpath(temp);
}

async function repository(directory?: string) {
  if (directory) await mkdir(directory);
  const root = directory ?? await workspaceRoot();
  const runtime = new HostAgentRuntime(root, { agentStorageRoot: root, sessionStorageRoot: root, pathAccess: 'host' });
  const folder = { root, runtime };
  const git = async (...args: string[]) => {
    const result = await runtime.exec('git', args, { cwd: root, timeout: 10_000 });
    if (result.code !== 0 || result.killed) throw new Error(`Git ${args.join(' ')} failed: ${result.stderr}`);
    return result.stdout.trimEnd();
  };
  const put = (path: string, value: string | Buffer) => writeFile(join(root, path), value);
  await git('init', '--quiet', '--initial-branch=main');
  await git('config', 'user.name', 'Workspace Git Test');
  await git('config', 'user.email', 'workspace-git@example.test');
  await git('config', 'core.autocrlf', 'false');
  await git('config', 'commit.gpgsign', 'false');
  const commit = async (message = 'Initial commit') => {
    await git('add', '--all');
    await git('commit', '--quiet', '-m', message);
    return git('rev-parse', 'HEAD');
  };
  return { root, folder, git, put, commit };
}

function nonHostRuntime(host: HostAgentRuntime, env?: Readonly<Record<string, string>>) {
  const exec = vi.fn<AgentRuntime['exec']>(async (command, args, options) => {
    expect(options?.stdin).toBeUndefined();
    const result = await host.exec(command === 'node' ? process.execPath : command, args, { ...options, env: { ...env, ...options?.env } });
    return { ...result, stdout: result.stdout + result.stderr, stderr: '' };
  });
  return { kind: 'docker', cwd: host.cwd, exec, readFile: host.readFile.bind(host), writeFile: host.writeFile.bind(host) } as unknown as AgentRuntime;
}

describe('workspace Git', { timeout: 40_000 }, () => {
  it('reads real status and honors push remote precedence through the non-host runtime', async () => {
    const { root, folder, git, put, commit } = await repository();
    const nested = "nested 'work'";
    const branch = "topic/it's-$literal";
    await mkdir(join(root, nested));
    await put(`${nested}/old.txt`, 'edits');
    await commit();
    await git('switch', '-c', branch);
    await rename(join(root, nested, 'old.txt'), join(root, nested, 'new.txt'));
    await git('add', '--all');
    await put('different directory.txt', 'unstaged');
    for (const remote of ['origin', 'tracking', 'default', 'branch']) await git('remote', 'add', remote, `https://example.test/${remote}`);
    await git('config', `branch.${branch}.remote`, 'tracking');
    await git('config', `branch.${branch}.merge`, 'refs/heads/main');
    await git('update-ref', 'refs/remotes/tracking/main', 'HEAD');

    const runtime = nonHostRuntime(folder.runtime);
    const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: join(root, nested) }) });
    const status = () => service.call('session', 'git.status', {}, 'view');
    try {
      expect(await status()).toMatchObject({ available: true, repository: true, prefix: nested, branch, remote: 'tracking',
        upstream: 'tracking/main', ahead: 0, behind: 0, changeCount: 2, changes: expect.arrayContaining([
          { path: `${nested}/new.txt`, oldPath: `${nested}/old.txt`, status: 'renamed', staged: true },
          { path: 'different directory.txt', status: 'untracked', staged: false },
        ]) });
      await git('config', 'remote.pushDefault', 'default');
      expect(await status()).toMatchObject({ remote: 'default' });
      await git('config', `branch.${branch}.pushRemote`, 'branch');
      expect(await status()).toMatchObject({ remote: 'branch' });
      await git('config', `branch.${branch}.pushRemote`, 'nonexistent');
      expect(await status()).not.toHaveProperty('remote');
      await git('config', `branch.${branch}.pushRemote`, '.');
      expect(await status()).toMatchObject({ remote: 'origin' });
      await git('switch', '--detach');
      const detached = await status();
      expect(detached).not.toHaveProperty('branch');
      expect(detached).toMatchObject({ remote: 'default' });
    } finally { await service.close(); }
  });

  it('distinguishes plain and missing folders with merged stderr and invalidates a replaced non-host cwd', async () => {
    const { root, folder, put, commit } = await repository();
    await put('tracked.txt', 'data');
    await commit();
    const nested = join(root, 'nested');
    await mkdir(nested);
    const plainTemp = await mkdtemp(join(tmpdir(), 'felan-workspace-plain-'));
    tempPaths.push(plainTemp);
    const plain = await realpath(plainTemp);
    const runtime = nonHostRuntime(folder.runtime);
    const service = new WorkspaceService({ lookup: async session => ({ runtime, folder: session === 'plain' ? plain : nested }) });
    const status = (session: string) => service.call(session, 'git.status', {}, 'view');
    vi.useFakeTimers({ toFake: ['performance'] });
    try {
      expect(await status('plain')).toEqual({ available: true, repository: false });
      expect(await service.call('plain', 'git.branches', {}, 'view')).toEqual([]);
      expect(await status('nested')).toMatchObject({ repository: true, prefix: 'nested' });
      const relocated = join(root, 'relocated');
      await rename(nested, relocated);
      await symlink(relocated, nested, 'junction');
      await expect(status('nested')).rejects.toMatchObject({ code: 'unavailable', message: 'The workspace folder changed.' });
      expect(await status('nested')).toMatchObject({ repository: true, prefix: 'relocated' });
      await rm(plain, { recursive: true });
      expect(await status('plain')).toEqual({ available: false, reason: 'folder-missing' });
    } finally { vi.useRealTimers(); await service.close(); }
  });

  it('returns folder-missing for selected Git status when the session folder is gone', async () => {
    const root = await workspaceRoot();
    const parent = join(root, 'parent');
    await mkdir(parent);
    await repository(join(parent, 'child'));
    const host = new HostAgentRuntime(root, { agentStorageRoot: root, sessionStorageRoot: root, pathAccess: 'host' });
    const runtime = nonHostRuntime(host);
    const service = new WorkspaceService({ lookup: async session => ({ runtime, folder: session === 'cached' ? parent : join(root, 'missing') }) });
    try {
      const status = (session: string) => service.call(session, 'git.status', { repository: 'child' }, 'view');
      await expect(status('fresh')).resolves.toEqual({ available: false, reason: 'folder-missing' });
      await expect(status('cached')).resolves.toMatchObject({ repository: true });
      await rm(parent, { recursive: true });
      await expect(status('cached')).resolves.toEqual({ available: false, reason: 'folder-missing' });
    } finally { await service.close(); }
  });

  it('keeps Git diagnostics out of default and selected reads in a merged-output runtime', async () => {
    const root = await workspaceRoot();
    const { folder, put, commit } = await repository(join(root, 'checkout'));
    await put('note.txt', 'committed\n');
    const hash = await commit();
    await put('note.txt', 'edited\n');
    const runtime = nonHostRuntime(folder.runtime, { GIT_TRACE: 'invalid-value' });
    const trace = await runtime.exec('git', ['rev-parse', '--show-toplevel'], { cwd: folder.root });
    expect(trace).toMatchObject({ code: 0, stdout: expect.stringContaining("warning: unknown trace value for 'GIT_TRACE'"), stderr: '' });
    const service = new WorkspaceService({ lookup: async session => ({ runtime, folder: session === 'parent' ? root : folder.root }) });
    try {
      const branches = [{ name: 'main', current: true }];
      await expect(service.call('default', 'git.branches', {}, 'view')).resolves.toEqual(branches);
      await expect(service.call('default', 'git.branches', {}, 'view')).resolves.toEqual(branches);
      await expect(service.call('parent', 'git.branches', { repository: 'checkout' }, 'view')).resolves.toEqual(branches);
      await expect(service.call('default', 'git.log', { limit: 1 }, 'view')).resolves.toMatchObject({ commits: [{ hash }] });
      await expect(service.call('default', 'git.diff', { path: 'note.txt', staged: false }, 'view')).resolves.toMatchObject({
        original: { content: 'committed\n' }, modified: { content: 'edited\n' },
      });
      await expect(service.call('default', 'git.action', { type: 'stage-hunk', path: 'note.txt',
        hunk: { originalStart: 1, originalLines: 1, modifiedStart: 1, modifiedLines: 1 } }, 'control')).resolves.toBeNull();
      await expect(service.call('default', 'git.status', {}, 'view')).resolves.toMatchObject({ changes: [{ path: 'note.txt', staged: true }] });
    } finally { await service.close(); }
  });

  it('reports real Git failures as errors in a merged-output runtime', async () => {
    const { folder, put } = await repository();
    await put('.git/config', '[broken\n');
    const runtime = nonHostRuntime(folder.runtime);
    const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: folder.root }) });
    try {
      for (const method of ['git.status', 'git.branches'] as const) {
        await expect(service.call('session', method, {}, 'view')).rejects.toMatchObject({
          code: 'unavailable', message: expect.stringContaining('bad config line'),
        });
      }
    } finally { await service.close(); }
  });

  it.each(['host', 'merged runtime'] as const)('discovers and uses direct child worktrees on the %s', async mode => {
    const root = await workspaceRoot();
    const alpha = await repository(join(root, 'alpha repo'));
    const zeta = await repository(join(root, 'zeta'));
    const outside = await repository();
    await mkdir(join(root, 'plain'));
    await repository(join(root, 'plain', 'nested'));
    await mkdir(join(alpha.root, 'inside'));
    await writeFile(join(root, 'file.txt'), 'not a directory');
    await symlink(outside.root, join(root, 'escape'), 'junction');
    await symlink(alpha.root, join(root, 'alias'), 'junction');
    await mkdir(join(root, 'redirected-file'));
    await writeFile(join(root, 'redirected-file', '.git'), `gitdir: ${join(outside.root, '.git')}\n`);
    await mkdir(join(root, 'redirected-link'));
    await symlink(join(outside.root, '.git'), join(root, 'redirected-link', '.git'), 'junction');
    const path = 'note.txt';
    await alpha.put(path, 'alpha committed\n');
    const commit = await alpha.commit('Alpha commit');
    await alpha.put(path, 'alpha edited\n');
    await alpha.git('remote', 'add', 'origin', 'https://github.com/example/alpha.git');
    await alpha.git('worktree', 'add', '-b', 'linked', join(root, 'linked'));
    await zeta.put(path, 'zeta\n');
    await zeta.commit('Zeta commit');
    const host = new HostAgentRuntime(root, { agentStorageRoot: root, sessionStorageRoot: root, pathAccess: 'host' });
    const runtime = mode === 'host' ? host : nonHostRuntime(host);
    const ask = vi.fn(async () => 'Edit alpha note');
    const service = new WorkspaceService({ lookup: async session => ({ runtime, folder: session === 'alpha' ? alpha.root : root }), ask });
    const selected = { repository: 'alpha repo' };
    try {
      expect(await service.call('all', 'git.repositories', {}, 'view')).toEqual([
        { path: 'alpha repo', name: 'alpha repo' }, { path: 'linked', name: 'linked' }, { path: 'zeta', name: 'zeta' },
      ]);
      expect(await service.call('all', 'git.status', {}, 'view')).toEqual({ available: true, repository: false });
      expect(await service.call('all', 'git.status', selected, 'view')).toMatchObject({ repository: true, prefix: '', branch: 'main',
        changes: [{ path, status: 'modified', staged: false }] });
      expect(await service.call('all', 'git.status', { repository: 'linked' }, 'view')).toMatchObject({ repository: true, prefix: '', branch: 'linked' });
      expect(await service.call('all', 'git.diff', { ...selected, path, staged: false }, 'view')).toMatchObject({
        original: { content: 'alpha committed\n' }, modified: { content: 'alpha edited\n' },
      });
      expect(await service.call('all', 'git.log', { ...selected, limit: 1 }, 'view')).toMatchObject({ commits: [{ hash: commit, subject: 'Alpha commit' }] });
      expect(await service.call('all', 'git.branches', selected, 'view')).toEqual([{ name: 'linked', current: false }, { name: 'main', current: true }]);
      expect(await service.call('all', 'git.commitFiles', { ...selected, commit }, 'view')).toEqual([{ path, status: 'added' }]);
      expect(await service.call('all', 'git.commitDiff', { ...selected, commit, path }, 'view')).toMatchObject({
        original: { kind: 'missing' }, modified: { content: 'alpha committed\n' },
      });
      expect(await service.call('all', 'git.pullRequestUrl', selected, 'view')).toBe('https://github.com/example/alpha/compare/main?expand=1');
      await expect(service.call('all', 'git.action', { ...selected, type: 'stage', paths: [path] }, 'view')).rejects.toMatchObject({ code: 'forbidden' });
      expect(await service.call('all', 'git.action', { ...selected, type: 'stage', paths: [path] }, 'control')).toBeNull();
      expect(await alpha.git('diff', '--staged', '--name-only')).toBe(path);
      expect(await zeta.git('diff', '--staged', '--name-only')).toBe('');
      expect(await service.call('all', 'git.commitMessage', selected, 'control')).toBe('Edit alpha note');
      expect(ask).toHaveBeenCalledWith(expect.objectContaining({ input: expect.stringContaining('+alpha edited') }));

      for (const repository of [outside.root, '../outside', 'escape', 'alias', 'plain/nested', 'plain', 'file.txt', 'missing', '.git',
        'redirected-file', 'redirected-link']) {
        await expect(service.call('all', 'git.status', { repository }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
        await expect(service.call('all', 'git.action', { repository, type: 'stage', paths: [path] }, 'control'))
          .rejects.toMatchObject({ code: 'invalid_request' });
      }
      await expect(service.call('alpha', 'git.status', { repository: 'inside' }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
      await expect(service.call('alpha', 'git.branches', { repository: 'inside' }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
    } finally { await service.close(); }
  });

  it('shares the write queue with default Git calls and refuses a replaced selected checkout', async () => {
    const root = await workspaceRoot();
    const { root: child } = await repository(join(root, 'child'));
    const { root: replacement } = await repository(join(root, 'replacement'));
    await writeFile(join(replacement, 'second.txt'), 'keep unstaged');
    const host = new HostAgentRuntime(root, { agentStorageRoot: root, sessionStorageRoot: root, pathAccess: 'host' });
    const execute = host.exec.bind(host);
    const firstStarted = Promise.withResolvers<void>();
    const releaseFirst = Promise.withResolvers<void>();
    const inspected = Promise.withResolvers<void>();
    const secondStarted = vi.fn();
    vi.spyOn(host, 'exec').mockImplementation(async (command, args, options) => {
      if (command === 'git' && args.includes('add')) {
        if (args.includes('first.txt')) {
          firstStarted.resolve();
          await releaseFirst.promise;
          return { stdout: '', stderr: '', code: 0, killed: false };
        }
        secondStarted();
      }
      const result = await execute(command, args, options);
      if (args[3] === 'repositories') inspected.resolve();
      return result;
    });
    const service = new WorkspaceService({ lookup: async session => ({ runtime: host, folder: session === 'child' ? child : root }) });
    const first = service.call('child', 'git.action', { type: 'stage', paths: ['first.txt'] }, 'control');
    try {
      await firstStarted.promise;
      const second = service.call('parent', 'git.action', { repository: 'child', type: 'stage', paths: ['second.txt'] }, 'control');
      const rejection = expect(second).rejects.toMatchObject({ code: 'stale_request' });
      await inspected.promise;
      await new Promise<void>(resolve => setImmediate(resolve));
      expect(secondStarted).not.toHaveBeenCalled();
      await rename(child, join(root, 'old'));
      await rename(replacement, child);
      releaseFirst.resolve();
      await expect(first).resolves.toBeNull();
      await rejection;
      expect(secondStarted).not.toHaveBeenCalled();
      expect(await execute('git', ['diff', '--staged', '--name-only'], { cwd: child })).toMatchObject({ code: 0, stdout: '' });
    } finally { releaseFirst.resolve(); await service.close(); }
  });

  it('rejects a repository override visible only inside the non-host runtime', async () => {
    const { root, folder } = await repository();
    const runtime = nonHostRuntime(folder.runtime, { GIT_INDEX_FILE: join(root, 'different-index') });
    await expect(handlers['git.status']({ root, runtime }, {})).rejects.toMatchObject({ code: 'unavailable',
      message: 'Git repository overrides are not supported for workspace requests.' });
  });

  it('uses repository-relative paths for status, diff and commits from a nested session', async () => {
    const { root, folder, git, put, commit } = await repository();
    await mkdir(join(root, 'session dir'));
    await put('session dir/old.txt', 'first\nsecond\nthird\n');
    await put('outside.txt', 'original');
    const first = await commit();
    await rename(join(root, 'session dir/old.txt'), join(root, 'session dir/new.txt'));
    await put('outside.txt', 'indexed');
    await git('add', '--all');
    await put('outside.txt', 'working');
    await put('session dir/untracked.txt', 'new');

    const service = new WorkspaceService({ lookup: async () => ({ runtime: folder.runtime, folder: join(root, 'session dir') }) });
    expect(await service.call('nested', 'git.status', {}, 'view')).toMatchObject({ available: true, repository: true, prefix: 'session dir',
      branch: 'main', changeCount: 4, changes: expect.arrayContaining([
        { path: 'session dir/new.txt', oldPath: 'session dir/old.txt', status: 'renamed', staged: true },
        { path: 'outside.txt', status: 'modified', staged: true }, { path: 'outside.txt', status: 'modified', staged: false },
        { path: 'session dir/untracked.txt', status: 'untracked', staged: false },
      ]) });
    expect(await service.call('nested', 'git.diff', { path: 'session dir/new.txt', staged: true }, 'view')).toMatchObject({
      original: { kind: 'text', content: 'first\nsecond\nthird\n' }, modified: { kind: 'text', content: 'first\nsecond\nthird\n' },
    });
    expect(await service.call('nested', 'git.diff', { path: 'outside.txt', staged: false }, 'view')).toMatchObject({
      original: { content: 'indexed' }, modified: { content: 'working' },
    });
    const second = await commit('Rename and update');
    expect(await service.call('nested', 'git.log', { limit: 1 }, 'view')).toMatchObject({ more: true, current: { name: 'main', revision: second },
      commits: [{ hash: second, parents: [first], subject: 'Rename and update', stats: { files: 3 } }] });
    expect(await service.call('nested', 'git.branches', {}, 'view')).toEqual([{ name: 'main', current: true }]);
    expect(await service.call('nested', 'git.commitFiles', { commit: second }, 'view')).toEqual(expect.arrayContaining([
      { path: 'session dir/new.txt', oldPath: 'session dir/old.txt', status: 'renamed' }, { path: 'outside.txt', status: 'modified' },
    ]));
    expect(await service.call('nested', 'git.commitDiff', { commit: first, path: 'outside.txt' }, 'view')).toMatchObject({
      original: { kind: 'missing' }, modified: { kind: 'text', content: 'original' },
    });
  });

  it('only serves working diffs for the requested side of a reported change', async () => {
    const { root, folder, git, put, commit } = await repository();
    await mkdir(join(root, 'nested'));
    await put('.gitignore', '.env\n');
    await put('unchanged.txt', 'unchanged');
    await put('staged.txt', 'before');
    await commit();
    await put('.env', 'ignored fixture');
    await put('staged.txt', 'after');
    await git('add', 'staged.txt');
    if (process.platform !== 'win32') await symlink('.env', join(root, 'link.txt'));

    const service = new WorkspaceService({ lookup: async () => ({ runtime: folder.runtime, folder: join(root, 'nested') }) });
    const viewer = service.subscribe('nested', vi.fn());
    try {
      for (const path of ['.env', 'unchanged.txt', 'staged.txt']) {
        await expect(viewer.call('git.diff', { path, staged: false }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
      }
      await expect(viewer.call('git.diff', { path: 'unchanged.txt', staged: true }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
      await expect(viewer.call('git.diff', { path: 'staged.txt', staged: true }, 'view')).resolves.toMatchObject({
        original: { content: 'before' }, modified: { content: 'after' },
      });
      if (process.platform !== 'win32') {
        await expect(viewer.call('git.diff', { path: 'link.txt', staged: false }, 'view')).resolves.toEqual({
          original: { kind: 'missing' }, modified: { kind: 'missing' },
        });
      }
    } finally { service.close(); }
  });

  it('only serves commit diffs for reported paths and uses the reported rename source', async () => {
    const { root, folder, put, commit } = await repository();
    await put('unchanged.txt', 'unchanged');
    await put('old.txt', 'renamed');
    await commit();
    await rename(join(root, 'old.txt'), join(root, 'new.txt'));
    const revision = await commit('Rename');

    const service = new WorkspaceService({ lookup: async () => ({ runtime: folder.runtime, folder: root }) });
    const viewer = service.subscribe('session', vi.fn());
    try {
      await expect(viewer.call('git.commitDiff', { commit: revision, path: 'unchanged.txt' }, 'view'))
        .rejects.toMatchObject({ code: 'invalid_request' });
      await expect(viewer.call('git.commitDiff', { commit: revision, path: 'new.txt', oldPath: 'unchanged.txt' }, 'view'))
        .rejects.toMatchObject({ code: 'invalid_request' });
      await expect(viewer.call('git.commitDiff', { commit: revision, path: 'new.txt', oldPath: 'old.txt' }, 'view')).resolves.toMatchObject({
        original: { content: 'renamed' }, modified: { content: 'renamed' },
      });
    } finally { service.close(); }
  });

  it('reports a merge conflict once and rejects its hunks', async () => {
    const { folder, git, put, commit } = await repository();
    const path = 'conflict.txt';
    await put(path, 'original\n');
    await commit();
    await git('switch', '-c', 'topic');
    await put(path, 'topic\n');
    await commit('Topic');
    await git('switch', 'main');
    await put(path, 'main\n');
    await commit('Main');
    expect((await folder.runtime.exec('git', ['merge', 'topic'], { cwd: folder.root })).code).toBe(1);
    expect(await handlers['git.status'](folder, {})).toMatchObject({ changes: [{ path, status: 'conflicted', conflict: 'UU', staged: false }] });
    await expect(handlers['git.action'](folder, { type: 'stage-hunk', path,
      hunk: { originalStart: 1, originalLines: 1, modifiedStart: 1, modifiedLines: 1 } })).rejects.toThrow('Resolve the file conflict');
  });

  it('returns at most 2,000 status changes while reporting their total', async () => {
    const { folder, put } = await repository();
    for (let start = 0; start < 2_001; start += 32) {
      await Promise.all(Array.from({ length: Math.min(32, 2_001 - start) }, (_, i) => put(`new-${start + i}.txt`, '')));
    }
    const status = await handlers['git.status'](folder, {});
    expect(status).toMatchObject({ available: true, repository: true, changeCount: 2_001, truncated: true });
    expect(await handlers['git.status']({ ...folder, runtime: nonHostRuntime(folder.runtime) }, {})).toEqual(status);
    if (status.available && status.repository) {
      expect(status.changes).toHaveLength(2_000);
      const omitted = Array.from({ length: 2_001 }, (_, i) => `new-${i}.txt`).find(path => !status.changes.some(change => change.path === path));
      expect(omitted).toBeDefined();
      await expect(handlers['git.diff'](folder, { path: omitted!, staged: false })).rejects.toMatchObject({ code: 'invalid_request' });
    }
  });

  it('distinguishes binary blobs from literal replacement characters and caps blob size', async () => {
    const { folder, put, commit } = await repository();
    await put('binary.txt', Buffer.from([0xf0, 0x90, 0x80]));
    await put('text.txt', '\uFFFD');
    await put('large.txt', Buffer.alloc(WORKSPACE_LIMITS.fileBytes + 1, 0x61));
    const revision = await commit();
    const show = async (path: string) => (await handlers['git.commitDiff'](folder, { commit: revision, path })).modified;
    expect(await show('binary.txt')).toEqual({ kind: 'binary' });
    expect(await show('text.txt')).toEqual({ kind: 'text', content: '\uFFFD', language: 'plaintext' });
    expect(await show('large.txt')).toEqual({ kind: 'too-large', size: WORKSPACE_LIMITS.fileBytes + 1 });
  });

  it('does not fetch or store missing objects when a viewer requests a partial clone diff', async () => {
    const { root, git, put, commit } = await repository();
    await put('partial.txt', 'object on remote only');
    const revision = await commit();
    await git('config', 'uploadpack.allowFilter', 'true');
    const clone = join(root, 'partial-clone');
    await git('clone', '--no-local', '--no-checkout', '--filter=blob:none', root, clone);
    const runtime = new HostAgentRuntime(clone, { agentStorageRoot: clone, sessionStorageRoot: clone, pathAccess: 'host' });
    const contents = () => git('-C', clone, 'rev-list', '--objects', '--all', '--missing=print');
    const before = await contents();
    expect(before).toMatch(/^\?[a-f0-9]+$/m);
    const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: clone }) });
    try {
      await expect(service.call('partial', 'git.commitDiff', { commit: revision, path: 'partial.txt' }, 'view'))
        .rejects.toMatchObject({ code: 'unavailable' });
      expect(await contents()).toBe(before);
    } finally { service.close(); }
  });

  it('preserves CRLF and an unterminated last line while staging, unstaging and discarding separate hunks', async () => {
    const { folder, git, put, commit } = await repository();
    const path = 'work.txt';
    const original = 'first\r\nnext\r\nlast';
    await put(path, original);
    await commit();
    await put(path, 'first edit\r\nnext\r\nlast edit');
    const first = { originalStart: 1, originalLines: 1, modifiedStart: 1, modifiedLines: 1 };
    const last = { originalStart: 3, originalLines: 1, modifiedStart: 3, modifiedLines: 1 };
    await handlers['git.diff'](folder, { path, staged: false });
    await handlers['git.action'](folder, { type: 'stage-hunk', path, hunk: first });
    expect(await git('show', `:${path}`)).toBe('first edit\r\nnext\r\nlast');
    await handlers['git.diff'](folder, { path, staged: true });
    await handlers['git.action'](folder, { type: 'unstage-hunk', path, hunk: first });
    expect(await git('show', `:${path}`)).toBe(original);
    await handlers['git.diff'](folder, { path, staged: false });
    await put(path, 'first edit\r\nnext\r\nlast later');
    await expect(handlers['git.action'](folder, { type: 'discard-hunk', path, hunk: last })).rejects.toMatchObject({ code: 'stale_request' });
    await handlers['git.diff'](folder, { path, staged: false });
    await handlers['git.action'](folder, { type: 'discard-hunk', path, hunk: last });
    expect(await folder.runtime.readFile(join(folder.root, path))).toEqual(new Uint8Array(Buffer.from('first edit\r\nnext\r\nlast')));
    expect(await git('show', `:${path}`)).toBe(original);
  });

  it('stages literal paths, unstages before the first commit and uses the model for the commit message', async () => {
    const { folder, git, put } = await repository();
    await put('-dash.txt', 'dash');
    await put('file[1].txt', 'one');
    await put('file1.txt', 'glob');
    await expect(handlers['git.action'](folder, { type: 'stage', paths: ['-dash.txt', '.git/config'] })).rejects.toMatchObject({ code: 'invalid_request' });
    expect(await git('ls-files')).toBe('');
    const paths = ['-dash.txt', 'file[1].txt'];
    await handlers['git.action'](folder, { type: 'stage', paths });
    expect(await git('ls-files')).toBe(paths.join('\n'));
    await handlers['git.action'](folder, { type: 'unstage', paths });
    expect(await git('ls-files')).toBe('');
    await handlers['git.action'](folder, { type: 'stage', paths });
    const ask = vi.fn(async (_prompt: { instructions: string; input: string }) => '```\nAdd literal paths\n```');
    const service = new WorkspaceService({ lookup: async () => ({ runtime: folder.runtime, folder: folder.root }), ask });
    await expect(service.call('local', 'git.commitMessage', {}, 'view')).rejects.toMatchObject({ code: 'forbidden' });
    expect(ask).not.toHaveBeenCalled();
    const message = await service.call('local', 'git.commitMessage', {}, 'control');
    expect(ask).toHaveBeenCalledWith(expect.objectContaining({ input: expect.stringContaining('+dash') }));
    await service.call('local', 'git.action', { type: 'commit', message }, 'control');
    expect(await git('log', '-1', '--format=%s')).toBe('Add literal paths');
  });

  it('never sends a workspace escape to Git as a path or a branch beginning with a dash as an option', async () => {
    const { folder, git, put } = await repository();
    const outside = await mkdtemp(join(tmpdir(), 'felan-workspace-outside-'));
    tempPaths.push(outside);
    await writeFile(join(outside, 'outside.txt'), 'outside');
    await symlink(outside, join(folder.root, 'escape'), 'junction');
    await put('ordinary.txt', 'unstaged');
    const exec = vi.spyOn(folder.runtime, 'exec');
    const service = new WorkspaceService({ lookup: async () => ({ runtime: folder.runtime, folder: folder.root }) });
    try {
      for (const path of [`../${basename(outside)}/outside.txt`, 'escape/outside.txt']) {
        await expect(service.call('local', 'git.diff', { path, staged: false }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
        await expect(service.call('local', 'git.action', { type: 'stage', paths: ['ordinary.txt', path] }, 'control'))
          .rejects.toMatchObject({ code: 'invalid_request' });
      }
      for (const type of ['create-branch', 'switch-branch'] as const) {
        await expect(service.call('local', 'git.action', { type, branch: '--detach' }, 'control'))
          .rejects.toMatchObject({ code: 'invalid_request' });
      }
      const gitArgs = exec.mock.calls.filter(([command]) => command === 'git').map(([, args]) => args);
      expect(gitArgs.length).toBeGreaterThan(0);
      for (const args of gitArgs) {
        expect(args).not.toContain('add');
        expect(args).not.toContain('switch');
        expect(args).not.toContain('check-ref-format');
        expect(args.join(' ')).not.toContain('outside.txt');
      }
      expect(await git('ls-files')).toBe('');
    } finally { service.close(); }
  });

  it('passes a dash-prefixed path and a branch with shell metacharacters as literal Git argv', async () => {
    const { folder, git, put, commit } = await repository();
    await put('base.txt', 'base');
    await commit();
    await put('--all', 'stage me');
    await put('ordinary.txt', 'leave unstaged');
    const exec = vi.spyOn(folder.runtime, 'exec');
    const shell = vi.spyOn(folder.runtime, 'shell');
    const branch = 'feature/$release;candidate';
    await handlers['git.action'](folder, { type: 'stage', paths: ['--all'] });
    await handlers['git.action'](folder, { type: 'create-branch', branch });
    await handlers['git.action'](folder, { type: 'switch-branch', branch: 'main' });
    await handlers['git.action'](folder, { type: 'switch-branch', branch });

    const argv = exec.mock.calls.filter(([command]) => command === 'git').map(([, args]) => args);
    expect(argv.find(args => args.includes('add'))?.slice(-3)).toEqual(['add', '--', '--all']);
    expect(argv.find(args => args.includes('check-ref-format'))?.slice(-3)).toEqual(['check-ref-format', '--branch', branch]);
    expect(argv.filter(args => args.includes('switch')).map(args => args.slice(-3))).toEqual([
      ['switch', '-c', branch], ['switch', '--', 'main'], ['switch', '--', branch],
    ]);
    expect(shell).not.toHaveBeenCalled();
    expect(await git('branch', '--show-current')).toBe(branch);
    expect(await git('diff', '--cached', '--name-only')).toBe('--all');
  });

  it('uses the push remote for pull requests and strips credentials', async () => {
    const { folder, git, put, commit } = await repository();
    await put('file.txt', 'data');
    await commit();
    await handlers['git.action'](folder, { type: 'create-branch', branch: 'feature/next' });
    await git('remote', 'add', 'origin', 'https://github.com/acme/fetch.git');
    await git('remote', 'set-url', '--push', 'origin', 'https://user:example-secret@github.com/acme/push.git?token=sample');
    expect(await handlers['git.pullRequestUrl'](folder, {})).toBe('https://github.com/acme/push/compare/feature%2Fnext?expand=1');
    await handlers['git.action'](folder, { type: 'switch-branch', branch: 'main' });
    expect(await handlers['git.branches'](folder, {})).toContainEqual({ name: 'main', current: true });
  });

  it('reports ignored candidates and searches relative to the session folder', async () => {
    const { root, folder, put, commit } = await repository();
    const ignored = process.platform === 'win32' ? '日本語.ignored' : '日本語\n.ignored';
    await mkdir(join(root, 'nested'));
    await put('.gitignore', '*.ignored\n');
    await put('nested/visible.txt', 'data');
    await put('outside.txt', 'data');
    await commit();
    await put(`nested/${ignored}`, 'ignored');
    const nested = { ...folder, root: join(root, 'nested') };
    expect(await ignoredEntries(nested, [ignored, 'visible.txt'])).toEqual(new Set([ignored]));
    expect(await gitSearchPaths(nested)).toEqual(['visible.txt']);
    const service = new WorkspaceService({ lookup: async () => ({ runtime: folder.runtime, folder: nested.root }) });
    const result = await service.call('nested', 'files.list', { path: '.' }, 'view');
    expect(result.available && result.entries).toHaveLength(2);
    expect(result).toMatchObject({ entries: expect.arrayContaining([
      { name: 'visible.txt', path: 'visible.txt', type: 'file' },
      { name: ignored, path: ignored, type: 'file', ignored: true },
    ]) });
  });

  it('checks ignored files in one runtime listing without runtime stdin', async () => {
    const { root, folder, put } = await repository();
    const nested = join(root, 'nested');
    await mkdir(nested);
    await put('.gitignore', '*.ignored\n');
    await put('nested/visible.txt', 'data');
    const ignored = process.platform === 'win32' ? '引.ignored' : '引\n.ignored';
    await put(`nested/${ignored}`, 'data');
    const exec = vi.fn<AgentRuntime['exec']>((command, args, options) => {
      expect(command).toBe('node');
      expect(options?.stdin).toBeUndefined();
      return folder.runtime.exec(process.execPath, args, options);
    });
    const runtime = { kind: 'docker', cwd: root, exec } as unknown as AgentRuntime;
    const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: root }) });
    try {
      const list = () => service.call('session', 'files.list', { path: 'nested' }, 'view');
      const result = await list();
      expect(result.available && result.entries).toHaveLength(2);
      expect(result).toMatchObject({ available: true, entries: expect.arrayContaining([
        { name: 'visible.txt', path: 'nested/visible.txt', type: 'file' },
        { name: ignored, path: `nested/${ignored}`, type: 'file', ignored: true },
      ]) });
      expect(await list()).toMatchObject({ available: true });
      expect(exec.mock.calls.map(([, args]) => args[3])).toEqual(['root', 'list', 'list']);
    } finally { await service.close(); }
  });

  it('rejects a stale hunk even when a different subscription has read a newer diff', async () => {
    const { folder, git, put, commit } = await repository();
    const path = 'shared.txt';
    await put(path, 'original\n');
    await commit();
    const service = new WorkspaceService({ lookup: async () => ({ runtime: folder.runtime, folder: folder.root }) });
    const first = service.subscribe('session', () => {});
    const second = service.subscribe('session', () => {});
    await put(path, 'first edit\n');
    await first.call('git.diff', { path, staged: false }, 'view');
    await put(path, 'second edit\n');
    await second.call('git.diff', { path, staged: false }, 'view');
    const action = { type: 'stage-hunk' as const, path, hunk: { originalStart: 1, originalLines: 1, modifiedStart: 1, modifiedLines: 1 } };
    await expect(first.call('git.action', action, 'control')).rejects.toMatchObject({ code: 'stale_request' });
    expect(await git('show', `:${path}`)).toBe('original');
    await second.call('git.action', action, 'control');
    expect(await git('show', `:${path}`)).toBe('second edit');
    service.close();
  });

  it('creates a Git commit through the four-method runtime and cleans up its input', async () => {
    const root = '/virtual/commit-worktree';
    const contents = new Map<string, Uint8Array>();
    const exec: AgentRuntime['exec'] = async (command, args) => {
      expect(command).toBe('node');
      let value: unknown;
      switch (args[3]) {
        case 'root': value = root; break;
        case 'paths': value = (JSON.parse(args[5]!) as string[]).map(path => ({ absolute: `${root}/${path}`,
          kind: path === '.git' ? 'directory' : 'missing' })); break;
        case 'unlink': value = contents.delete(`${root}/${(JSON.parse(args[5]!) as string[])[0]}`); break;
        case 'git-command': {
          if (args.includes('--show-toplevel')) return gitCommandReply(`${root}\n`);
          if (args.includes('--git-common-dir')) return gitCommandReply(`${root}/.git\n`);
          expect(args).toContain('commit');
          expect(JSON.parse(args[4]!)).toMatchObject({ write: true });
          const file = args.find(arg => arg.startsWith('--file=./'))?.slice('--file=./'.length);
          expect(contents.get(`${root}/${file}`)).toEqual(Buffer.from('Commit using the runtime'));
          return gitCommandReply('');
        }
        default: throw new Error('Unexpected workspace metadata operation');
      }
      return { stdout: JSON.stringify(value), stderr: '', code: 0, killed: false };
    };
    const writeFile = vi.fn<AgentRuntime['writeFile']>(async (path, content) => { contents.set(path, content); });
    const runtime = { kind: 'docker', cwd: root, exec, writeFile, readFile: vi.fn(), listFiles: vi.fn() } as unknown as AgentRuntime;
    const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: root }) });
    expect(await service.call('virtual', 'git.action', { type: 'commit', message: 'Commit using the runtime' }, 'control')).toBeNull();
    expect(writeFile).toHaveBeenCalledExactlyOnceWith(expect.stringContaining(`${root}/.git/.felan-git-`),
      expect.any(Uint8Array), { exclusive: true, noFollow: true });
    expect(contents.size).toBe(0);
  });

  it('reads index and working text through a runtime with no local checkout', async () => {
    const root = '/virtual/worktree';
    const indexed = 'indexed\n';
    const working = 'working\n';
    const oid = createHash('sha1').update(`blob ${indexed.length}\0${indexed}`).digest('hex');
    const readFile = vi.fn(async () => Buffer.from(working));
    const exec: AgentRuntime['exec'] = async (command, args) => {
      expect(command).toBe('node');
      let stdout: string;
      if (args[3] !== 'git-command') {
        if (args[3] === 'root') stdout = JSON.stringify(root);
        else {
          expect(args[3]).toBe('paths');
          stdout = JSON.stringify([{ absolute: `${root}/file.txt`, kind: 'file', identity: 'fixture', size: working.length }]);
        }
      } else {
        expect(args[1]).toContain('"readEnv":{"LC_ALL":"C","GIT_NO_LAZY_FETCH":"1","GIT_OPTIONAL_LOCKS":"0","GIT_ALLOW_PROTOCOL":""}');
        // A write runs the user's hooks, so it must not force a locale on them.
        expect(args[1]).toContain('"env":{}');
        expect(args).toContain('core.fsmonitor=false');
        if (args.includes('--show-toplevel')) stdout = `${root}\n`;
        else if (args.includes('status')) stdout = '1 .M N... 100644 100644 100644 abc abc file.txt\0';
        else if (args.includes(':0:file.txt')) stdout = `${oid}\n`;
        else if (args.includes('-t')) stdout = 'blob\n';
        else if (args.includes('-s')) stdout = `${indexed.length}\n`;
        else if (args.includes('blob')) stdout = indexed;
        else throw new Error(`Unexpected runtime arguments: ${args.join(' ')}`);
        return gitCommandReply(stdout);
      }
      return { stdout, stderr: '', code: 0, killed: false };
    };
    const runtime = { kind: 'docker', cwd: root, exec, readFile, listFiles: vi.fn(), writeFile: vi.fn() } as unknown as AgentRuntime;
    const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: root }) });
    expect(await service.call('virtual', 'git.diff', { path: 'file.txt', staged: false }, 'view')).toEqual({
      original: { kind: 'text', content: indexed, language: 'plaintext' }, modified: { kind: 'text', content: working, language: 'plaintext' },
    });
    expect(readFile).toHaveBeenCalledExactlyOnceWith(`${root}/file.txt`, { maxBytes: WORKSPACE_LIMITS.fileBytes });
  });
});

function gitCommandReply(stdout: string) {
  return { stdout: `{"kind":"output","truncated":false}\n${stdout}`, stderr: '', code: 0, killed: false };
}

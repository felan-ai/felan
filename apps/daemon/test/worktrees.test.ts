import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { devNull, tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { promisify } from 'node:util';
import { afterEach, describe, expect, it } from 'vitest';
import { createWorktree, describeFolder, listWorktrees, removeWorktree, managedWorktreePath } from '../src/daemon/worktrees.js';

const exec = promisify(execFile);
const tempDirectories: string[] = [];

afterEach(async () => {
  await Promise.all(tempDirectories.splice(0).map(path => rm(path, { recursive: true, force: true })));
});

async function git(cwd: string, ...args: string[]): Promise<string> {
  const { stdout } = await exec('git', args, {
    cwd, timeout: 30_000, maxBuffer: 1024 * 1024,
    env: { ...process.env, LC_ALL: 'C', GIT_CONFIG_GLOBAL: devNull, GIT_CONFIG_NOSYSTEM: '1' },
  });
  return stdout.trimEnd();
}

async function fixture({ symlinked = false } = {}) {
  const temp = await mkdtemp(join(tmpdir(), 'felan-worktrees-'));
  tempDirectories.push(temp);
  const real = join(temp, 'real');
  await mkdir(real);
  const base = symlinked ? join(temp, 'alias') : real;
  if (symlinked) await symlink(real, base, process.platform === 'win32' ? 'junction' : 'dir');
  const cwd = join(base, 'repo');
  const agentDir = join(base, 'agent');
  await mkdir(cwd);
  await git(cwd, '-c', 'init.defaultBranch=main', 'init', '--quiet');
  await git(cwd, 'config', '--local', 'user.name', 'Worktree Test');
  await git(cwd, 'config', '--local', 'user.email', 'worktrees@example.test');
  await writeFile(join(cwd, 'tracked.txt'), 'initial\n');
  await git(cwd, 'add', '--', 'tracked.txt');
  await git(cwd, 'commit', '--quiet', '-m', 'Initial commit');
  const head = await git(cwd, 'rev-parse', 'HEAD');
  return { base, cwd, agentDir, head, root: await realpath(cwd) };
}

describe('daemon worktrees', { timeout: 30_000 }, () => {
  it('lists the main checkout first, then external, detached and missing worktrees in Git order', async () => {
    const { cwd, base, root, head } = await fixture();
    const external = join(base, process.platform === 'win32' ? 'external space' : 'external space\nand newline');
    const detached = join(base, 'detached');
    const gone = join(base, 'gone');
    await git(cwd, 'worktree', 'add', '-b', 'external', '--', external, 'HEAD');
    await git(cwd, 'worktree', 'add', '--detach', '--', detached, 'HEAD');
    await git(cwd, 'worktree', 'add', '-b', 'gone', '--', gone, 'HEAD');
    await rm(gone, { recursive: true });

    const output = await git(external, 'worktree', 'list', '--porcelain', '-z');
    const names = output.split('\0').filter(field => field.startsWith('worktree ')).map(field => basename(field.slice('worktree '.length)));
    const linked = [
      { path: await realpath(detached), head, main: false },
      { path: await realpath(external), head, branch: 'external', main: false },
      { path: join(await realpath(base), 'gone'), head, branch: 'gone', main: false, missing: true },
    ];
    expect(await listWorktrees(external)).toEqual({ root, entries: [
      { path: root, head, branch: 'main', main: true },
      ...linked.sort((a, b) => names.indexOf(basename(a.path)) - names.indexOf(basename(b.path))),
    ] });
  });

  it('returns no entries outside Git, for a nonexistent folder and for a bare repository', async () => {
    const { base } = await fixture();
    const bare = join(base, 'bare.git');
    await git(base, '-c', 'init.defaultBranch=main', 'init', '--bare', '--quiet', bare);

    for (const cwd of [base, join(base, 'absent'), bare]) {
      expect(await listWorktrees(cwd)).toEqual({ entries: [] });
      expect(await describeFolder(cwd)).toEqual({ worktree: false });
    }
  });

  it('omits the commit for an unborn main checkout', async () => {
    const { base } = await fixture();
    const cwd = join(base, 'unborn');
    await git(base, '-c', 'init.defaultBranch=main', 'init', '--quiet', cwd);
    const root = await realpath(cwd);

    expect(await listWorktrees(cwd)).toEqual({ root, entries: [{ path: root, branch: 'main', main: true }] });
  });

  it('returns canonical paths when the repository and agent directory were created under a symlink', async () => {
    const { cwd, agentDir, root, head } = await fixture({ symlinked: true });
    const branch = 'topic';
    const alias = managedWorktreePath(agentDir, root, branch);
    const created = await createWorktree({ cwd, agentDir, branch });
    const path = await realpath(alias);
    expect(path).not.toBe(alias);
    expect(created).toEqual({ path, branch, created: true });
    expect(await listWorktrees(alias)).toEqual({ root, entries: [
      { path: root, head, branch: 'main', main: true },
      { path, head, branch, main: false },
    ] });
    expect(await removeWorktree({ cwd, path: alias })).toEqual({ removed: true });
  });

  it('returns an existing checkout, including the main checkout, before considering the managed path or start point', async () => {
    const { cwd, base, agentDir, root } = await fixture();
    const external = join(base, 'external');
    const branch = 'existing';
    await git(cwd, 'worktree', 'add', '-b', branch, '--', external, 'HEAD');
    const occupied = managedWorktreePath(agentDir, root, branch);
    await mkdir(occupied, { recursive: true });
    await writeFile(join(occupied, 'leave-alone'), 'sentinel');

    expect(await createWorktree({ cwd, agentDir, branch, startFrom: 'not-a-ref' })).toEqual({ path: await realpath(external), branch, created: false });
    expect(await createWorktree({ cwd: external, agentDir, branch: 'main' })).toEqual({ path: root, branch: 'main', created: false });
    expect(await readFile(join(occupied, 'leave-alone'), 'utf8')).toBe('sentinel');
  });

  it('checks out an existing local branch at its own commit and ignores the start point', async () => {
    const { cwd, agentDir, head } = await fixture();
    const branch = 'existing';
    await git(cwd, 'branch', branch);
    await git(cwd, 'commit', '--quiet', '--allow-empty', '-m', 'New main tip');

    const result = await createWorktree({ cwd, agentDir, branch, startFrom: 'not-a-ref' });
    expect(result).toMatchObject({ branch, created: true });
    expect(await git(result.path, 'symbolic-ref', 'HEAD')).toBe(`refs/heads/${branch}`);
    expect(await git(result.path, 'rev-parse', 'HEAD')).toBe(head);
  });

  it('creates a new branch at an explicit start point and replaces every slash in its folder name', async () => {
    const { cwd, agentDir, root, head } = await fixture();
    await git(cwd, 'commit', '--quiet', '--allow-empty', '-m', 'New main tip');
    const branch = 'one/two/three/four';
    const expected = join(agentDir, 'worktrees', 'repo', 'one-two-three-four');

    expect(managedWorktreePath(agentDir, root, branch)).toBe(expected);
    const result = await createWorktree({ cwd, agentDir, branch, startFrom: 'HEAD~1' });
    expect(result).toEqual({ path: await realpath(expected), branch, created: true });
    expect(await git(result.path, 'symbolic-ref', 'HEAD')).toBe(`refs/heads/${branch}`);
    expect(await git(result.path, 'rev-parse', 'HEAD')).toBe(head);
  });

  it('defaults to the source worktree HEAD and leaves staged, unstaged and untracked changes in place', async () => {
    const { cwd, agentDir, base } = await fixture();
    const source = join(base, 'source');
    await git(cwd, 'worktree', 'add', '-b', 'source', '--', source, 'HEAD');
    await writeFile(join(source, 'tracked.txt'), 'source commit\n');
    await git(source, 'commit', '--quiet', '-am', 'Source-only commit');
    const sourceHead = await git(source, 'rev-parse', 'HEAD');
    await writeFile(join(source, 'tracked.txt'), 'staged\n');
    await git(source, 'add', '--', 'tracked.txt');
    await writeFile(join(source, 'tracked.txt'), 'unstaged\n');
    await writeFile(join(source, 'untracked.txt'), 'untracked\n');
    const sourceStatus = await git(source, 'status', '--porcelain');

    const result = await createWorktree({ cwd: source, agentDir, branch: 'new' });
    expect(await git(result.path, 'rev-parse', 'HEAD')).toBe(sourceHead);
    expect(await git(result.path, 'status', '--porcelain')).toBe('');
    expect(await readFile(join(result.path, 'tracked.txt'), 'utf8')).toBe('source commit\n');
    expect(await git(source, 'status', '--porcelain')).toBe(sourceStatus);
    expect(await git(source, 'show', ':tracked.txt')).toBe('staged');
    expect(await readFile(join(source, 'tracked.txt'), 'utf8')).toBe('unstaged\n');
    expect(await readFile(join(source, 'untracked.txt'), 'utf8')).toBe('untracked\n');
  });

  it('uses an option-shaped tag as a revision, not a Git option', async () => {
    const { cwd, agentDir, head } = await fixture();
    await git(cwd, 'update-ref', 'refs/tags/--quiet', head);
    await git(cwd, 'commit', '--quiet', '--allow-empty', '-m', 'New main tip');

    const result = await createWorktree({ cwd, agentDir, branch: 'new', startFrom: '--quiet' });
    expect(await git(result.path, 'rev-parse', 'HEAD')).toBe(head);
  });

  it('rejects invalid branch names, option-shaped names and nonexistent start points without creating the agent directory', async () => {
    const { cwd, agentDir } = await fixture();
    await expect(createWorktree({ cwd, agentDir, branch: 'bad branch' })).rejects.toMatchObject({ code: 'invalid_request', message: expect.stringContaining('is not a valid branch name') });
    await expect(createWorktree({ cwd, agentDir, branch: '--force' })).rejects.toMatchObject({ code: 'invalid_request' });
    await expect(createWorktree({ cwd, agentDir, branch: 'new', startFrom: 'missing-revision' })).rejects.toMatchObject({ code: 'invalid_request', message: expect.stringContaining('does not resolve to a commit') });
    await expect(realpath(agentDir)).rejects.toMatchObject({ code: 'ENOENT' });
    expect(await git(cwd, 'branch', '--list', '--format=%(refname:short)')).toBe('main');
  });

  it('refuses to create a different branch at an occupied path even when Git would reuse an empty folder', async () => {
    const { cwd, agentDir, root } = await fixture();
    const branch = 'one/two';
    const path = managedWorktreePath(agentDir, root, branch);
    await mkdir(path, { recursive: true });
    await expect(createWorktree({ cwd, agentDir, branch })).rejects.toMatchObject({ code: 'invalid_request', message: expect.stringContaining('already exists') });
    await expect(realpath(join(path, '.git'))).rejects.toMatchObject({ code: 'ENOENT' });

    await rm(path, { recursive: true });
    const existing = await createWorktree({ cwd, agentDir, branch });
    await expect(createWorktree({ cwd, agentDir, branch: 'one-two' })).rejects.toMatchObject({ code: 'invalid_request', message: expect.stringContaining('already exists') });
    expect(await git(existing.path, 'symbolic-ref', 'HEAD')).toBe('refs/heads/one/two');
  });

  it('removes a clean linked checkout without deleting its branch', async () => {
    const { cwd, agentDir, head } = await fixture();
    const { path } = await createWorktree({ cwd, agentDir, branch: 'clean' });

    expect(await removeWorktree({ cwd, path })).toEqual({ removed: true });
    await expect(realpath(path)).rejects.toMatchObject({ code: 'ENOENT' });
    expect((await listWorktrees(cwd)).entries.map(entry => entry.branch)).toEqual(['main']);
    expect(await git(cwd, 'rev-parse', 'refs/heads/clean')).toBe(head);
  });

  it('protects tracked changes and untracked files unless forced', async () => {
    const { cwd, agentDir, head } = await fixture();
    const { path } = await createWorktree({ cwd, agentDir, branch: 'dirty' });
    await writeFile(join(path, 'tracked.txt'), 'changed\n');
    expect(await removeWorktree({ cwd, path })).toEqual({ removed: false, dirty: true });
    expect(await readFile(join(path, 'tracked.txt'), 'utf8')).toBe('changed\n');

    await writeFile(join(path, 'tracked.txt'), 'initial\n');
    await git(cwd, 'config', '--local', 'status.showUntrackedFiles', 'no');
    await writeFile(join(path, 'untracked.txt'), 'leave alone\n');
    expect(await removeWorktree({ cwd, path })).toEqual({ removed: false, dirty: true });
    expect(await readFile(join(path, 'untracked.txt'), 'utf8')).toBe('leave alone\n');

    expect(await removeWorktree({ cwd, path, force: true })).toEqual({ removed: true });
    await expect(realpath(path)).rejects.toMatchObject({ code: 'ENOENT' });
    expect(await git(cwd, 'rev-parse', 'refs/heads/dirty')).toBe(head);
  });

  it('prunes only the requested missing worktree and keeps its branch', async () => {
    const { cwd, root, agentDir, head } = await fixture({ symlinked: true });
    for (const branch of ['gone', 'also-gone']) {
      const { path } = await createWorktree({ cwd, agentDir, branch });
      await rm(path, { recursive: true });
    }
    const alias = managedWorktreePath(agentDir, root, 'gone');

    expect(await removeWorktree({ cwd, path: alias })).toEqual({ removed: true });
    expect((await listWorktrees(cwd)).entries).toEqual([
      { path: root, branch: 'main', head, main: true },
      { path: join(await realpath(agentDir), 'worktrees', 'repo', 'also-gone'), branch: 'also-gone', head, main: false, missing: true },
    ]);
    expect(await git(cwd, 'rev-parse', 'refs/heads/gone')).toBe(head);
  });

  it('refuses the main checkout and a worktree belonging to a different repository even with force', async () => {
    const { cwd, agentDir, root } = await fixture();
    const other = await fixture();
    const { path } = await createWorktree({ cwd: other.cwd, agentDir: other.agentDir, branch: 'other' });

    await expect(removeWorktree({ cwd, path: root, force: true })).rejects.toMatchObject({ code: 'invalid_request', message: expect.stringContaining('main checkout') });
    await expect(removeWorktree({ cwd, path, force: true })).rejects.toMatchObject({ code: 'not_found', message: expect.stringContaining('not a worktree') });
    expect(await git(cwd, 'symbolic-ref', 'HEAD')).toBe('refs/heads/main');
    expect(await git(path, 'symbolic-ref', 'HEAD')).toBe('refs/heads/other');
    expect((await listWorktrees(cwd)).entries).toEqual([expect.objectContaining({ path: root, main: true })]);
    await expect(realpath(agentDir)).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('marks a prunable registration missing even after another folder takes its place', async () => {
    const { cwd, agentDir } = await fixture();
    const { path } = await createWorktree({ cwd, agentDir, branch: 'prunable' });
    await rm(path, { recursive: true });
    await mkdir(path);
    await writeFile(join(path, 'sentinel'), 'leave alone');

    expect((await listWorktrees(cwd)).entries[1]).toMatchObject({ path, missing: true });
    await expect(removeWorktree({ cwd, path, force: true })).rejects.toMatchObject({ code: 'unavailable', message: expect.stringContaining('validation failed') });
    expect(await readFile(join(path, 'sentinel'), 'utf8')).toBe('leave alone');
  });

  it('describes changes, branches and linked status from subdirectories and leaves detached branches absent', async () => {
    const { cwd, root, agentDir, base } = await fixture();
    const linked = await createWorktree({ cwd, agentDir, branch: 'linked' });
    const detached = join(base, 'detached');
    await git(cwd, 'worktree', 'add', '--detach', '--', detached, 'HEAD');
    await writeFile(join(cwd, 'tracked.txt'), 'changed');
    await mkdir(join(cwd, 'nested'));
    await writeFile(join(cwd, 'nested', 'untracked.txt'), 'untracked');
    await mkdir(join(linked.path, 'nested'));

    expect(await describeFolder(join(cwd, 'nested'))).toEqual({ root, branch: 'main', worktree: false, uncommitted: 2 });
    expect(await describeFolder(join(linked.path, 'nested'))).toEqual({ root, branch: 'linked', worktree: true, uncommitted: 0 });
    expect(await describeFolder(detached)).toEqual({ root, worktree: true, uncommitted: 0 });
  });

  it('omits the change count when Git status fails', async () => {
    const { cwd, root } = await fixture();
    await writeFile(join(cwd, '.git', 'index'), 'broken');
    expect(await describeFolder(cwd)).toEqual({ root, branch: 'main', worktree: false });
  });
});

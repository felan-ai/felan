import { execFile } from 'node:child_process';
import { realpathSync } from 'node:fs';
import { lstat, mkdir, realpath, rmdir, stat } from 'node:fs/promises';
import { basename, dirname, isAbsolute, join, resolve } from 'node:path';
import { promisify } from 'node:util';
import type { HostWorktreesCreateResult, HostWorktreesListResult, HostWorktreesRemoveResult, Worktree } from '@felan-ai/session-protocol';
import { canonicalProspectivePath, pathInside } from './target.js';

const exec = promisify(execFile);
const heads = 'refs/heads/';
const timeout = 60_000;
const maxBuffer = 1024 * 1024;
/** The variables `git rev-parse --local-env-vars` lists: each one points Git at a particular repository. */
const repositoryVariables = new Set(['GIT_ALTERNATE_OBJECT_DIRECTORIES', 'GIT_CONFIG', 'GIT_CONFIG_PARAMETERS', 'GIT_CONFIG_COUNT', 'GIT_OBJECT_DIRECTORY',
  'GIT_DIR', 'GIT_WORK_TREE', 'GIT_IMPLICIT_WORK_TREE', 'GIT_GRAFT_FILE', 'GIT_INDEX_FILE', 'GIT_NO_REPLACE_OBJECTS', 'GIT_REPLACE_REF_BASE',
  'GIT_PREFIX', 'GIT_SHALLOW_FILE', 'GIT_COMMON_DIR']);
type WorktreeErrorCode = 'invalid_request' | 'not_found' | 'unavailable' | 'forbidden';
export interface TrustedWorkspaceProject { root: string; authorize(): void }

interface GitResult { stdout: string; stderr: string; status: number }
interface RegisteredWorktree { entry: Worktree; gitPath: string }

function worktreeError(code: WorktreeErrorCode, message: string, detail = ''): Error & { code: WorktreeErrorCode } {
  const clean = (text: string) => text.replace(/[\u0000-\u001f\u007f-\u009f]+/g, ' ').trim().slice(0, 640);
  const diagnostic = clean(detail);
  return Object.assign(new Error(`${clean(message)}${diagnostic ? `: ${diagnostic}` : ''}`), { code });
}

async function git(cwd: string, args: string[], readOnly = true): Promise<GitResult> {
  // Inherited repository variables can redirect a command away from the requested checkout. The person's Git
  // configuration and hooks stay in effect, because checkout filters such as LFS and the global ignore file live there.
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !repositoryVariables.has(key.toUpperCase())));
  Object.assign(env, { LC_ALL: 'C', GIT_TERMINAL_PROMPT: '0' });
  if (readOnly) env.GIT_OPTIONAL_LOCKS = '0';
  try {
    const output = await exec('git', args, { cwd, env, timeout, maxBuffer });
    return { ...output, status: 0 };
  } catch (error) {
    const failure = error as Error & { code?: string | number; killed?: boolean; stderr?: string };
    if (typeof failure.code === 'number') return { stdout: '', stderr: failure.stderr ?? '', status: failure.code };
    throw worktreeError('unavailable', `Could not run git ${args[0]} in ${cwd}`,
      failure.stderr?.trim() || (failure.killed ? `Git did not finish within ${timeout / 1000} seconds.` : failure.message));
  }
}

function gitOutput(result: GitResult, message: string, code: WorktreeErrorCode = 'unavailable'): string {
  if (result.status !== 0) throw worktreeError(code, message, result.stderr);
  return result.stdout;
}

function missingPath(error: unknown): boolean {
  const code = (error as NodeJS.ErrnoException).code;
  return code === 'ENOENT' || code === 'ENOTDIR';
}

async function pathStat(path: string, follow = true) {
  try { return await (follow ? stat(path) : lstat(path)); }
  catch (error) {
    if (!missingPath(error)) throw worktreeError('unavailable', `Could not inspect ${path}`, (error as Error).message);
  }
}

async function canonicalPath(path: string): Promise<string> {
  try { return await realpath(path); }
  catch (error) {
    const parent = dirname(path);
    if (!missingPath(error) || parent === path) throw worktreeError('unavailable', `Could not resolve ${path}`, (error as Error).message);
    return join(await canonicalPath(parent), basename(path));
  }
}

export function workspacePath(project: TrustedWorkspaceProject, path: string, mustExist = true): string {
  project.authorize();
  const outside = () => worktreeError('forbidden', 'Path is outside the trusted project.');
  if (!pathInside(project.root, path) || realpathSync(project.root) !== project.root) throw outside();
  try {
    const canonical = mustExist ? realpathSync(path) : canonicalProspectivePath(path);
    if (!pathInside(project.root, canonical)) throw outside();
    return canonical;
  } catch (error) {
    if (missingPath(error)) throw worktreeError('not_found', 'Folder does not exist.');
    throw error;
  }
}

async function trustedGitPath(cwd: string, project: TrustedWorkspaceProject, option: string): Promise<string> {
  const directory = gitOutput(await git(cwd, ['rev-parse', '--path-format=absolute', option]), 'Could not resolve the Git checkout.').replace(/\r?\n$/, '');
  return workspacePath(project, directory);
}

async function registeredWorktrees(cwd: string, project?: TrustedWorkspaceProject): Promise<RegisteredWorktree[]> {
  if (project) cwd = workspacePath(project, cwd);
  if (!(await pathStat(cwd))?.isDirectory()) return [];
  const inside = await git(cwd, ['rev-parse', '--is-inside-work-tree']);
  if (inside.status === 128 && inside.stderr.startsWith('fatal: not a git repository')) return [];
  if (gitOutput(inside, `Could not find the Git checkout for ${cwd}`).trim() !== 'true') return [];

  if (project) {
    for (const option of ['--show-toplevel', '--git-dir', '--git-common-dir']) {
      await trustedGitPath(cwd, project, option);
    }
  }
  const listed = await git(cwd, ['worktree', 'list', '--porcelain', '-z']);
  const records = gitOutput(listed, `Could not list worktrees for ${cwd}`).split('\0\0').filter(Boolean);
  if (records[0]?.split('\0').includes('bare')) return [];
  const entries = await Promise.all(records.map(async (record, index) => {
    const [location, ...fields] = record.split('\0');
    if (!location?.startsWith('worktree ')) throw worktreeError('unavailable', `Git returned an invalid worktree entry for ${cwd}`);
    const gitPath = location.slice('worktree '.length);
    if (!isAbsolute(gitPath)) throw worktreeError('unavailable', `Git returned a non-absolute worktree path for ${cwd}`, gitPath);
    if (project && !pathInside(project.root, gitPath)) return;
    const path = await canonicalPath(resolve(gitPath));
    if (project && !pathInside(project.root, path)) return;
    const head = fields.find(field => field.startsWith('HEAD '))?.slice('HEAD '.length);
    const branch = fields.find(field => field.startsWith(`branch ${heads}`))?.slice(`branch ${heads}`.length);
    const missing = fields.some(field => field === 'prunable' || field.startsWith('prunable ')) || !(await pathStat(path))?.isDirectory();
    return { gitPath, entry: {
      path, main: index === 0, ...(branch && { branch }), ...(head && !/^0+$/.test(head) && { head }), ...(missing && { missing: true as const }),
    } };
  }));
  if (project && records.length && !entries[0]) throw worktreeError('forbidden', 'The main checkout is outside the trusted project.');
  return entries.filter(entry => entry !== undefined);
}

async function porcelainStatus(cwd: string, includeUntracked = false): Promise<string> {
  return gitOutput(await git(cwd, ['status', '--porcelain', ...(includeUntracked ? ['--untracked-files=normal'] : [])]),
    `Could not check for uncommitted changes in ${cwd}`);
}

export async function listWorktrees(cwd: string, project?: TrustedWorkspaceProject): Promise<HostWorktreesListResult> {
  const entries = (await registeredWorktrees(cwd, project)).map(({ entry }) => entry);
  return entries[0] ? { root: entries[0].path, entries } : { entries };
}

export async function createWorktree({ cwd, branch, startFrom, agentDir, project }: {
  cwd: string; branch: string; startFrom?: string; agentDir: string; project?: TrustedWorkspaceProject;
}): Promise<HostWorktreesCreateResult> {
  if (branch.startsWith('-') || branch.includes('\0')) throw worktreeError('invalid_request', `Invalid Git branch name ${JSON.stringify(branch)}`);
  const { root, entries } = await listWorktrees(cwd, project);
  if (!root) throw worktreeError('invalid_request', `Choose a folder in a Git checkout before creating a worktree: ${cwd}`);

  const checked = await git(cwd, ['check-ref-format', '--branch', branch]);
  if (gitOutput(checked, `Invalid Git branch name ${JSON.stringify(branch)}`, 'invalid_request').replace(/\r?\n$/, '') !== branch) {
    throw worktreeError('invalid_request', `Use a branch name rather than a checkout shortcut: ${JSON.stringify(branch)}`);
  }
  const existing = entries.find(entry => entry.branch === branch && !entry.missing);
  if (existing) return { path: existing.path, branch, created: false };

  // Remote checkouts must stay under the project without appearing as untracked files in the main checkout.
  const path = project ? join(await trustedGitPath(cwd, project, '--git-common-dir'), 'felan-checkouts', branch.replaceAll('/', '-'))
    : managedWorktreePath(agentDir, root, branch);
  const assertDestination = () => {
    if (project && (workspacePath(project, cwd) !== cwd || workspacePath(project, path, false) !== path)) {
      throw worktreeError('forbidden', 'Worktree paths must not be redirected.');
    }
  };
  assertDestination();
  const occupied = () => worktreeError('invalid_request', `Cannot create a worktree at ${path} because that path already exists`);
  if (await pathStat(path, false)) throw occupied();

  const ref = await git(cwd, ['show-ref', '--verify', '--quiet', `${heads}${branch}`]);
  let args = ['worktree', 'add', '--', path, branch];
  if (ref.status === 1) {
    const start = startFrom ?? 'HEAD';
    if (start.includes('\0')) throw worktreeError('invalid_request', 'The worktree start point cannot contain a NUL character');
    const commit = gitOutput(await git(cwd, ['rev-parse', '--verify', '--quiet', '--end-of-options', `${start}^{commit}`]),
      `Git start point ${JSON.stringify(start)} does not resolve to a commit in ${cwd}`, 'invalid_request');
    // Worktree add forwards the start point to git branch without the option separator.
    args = ['worktree', 'add', '-b', branch, '--', path, start.startsWith('-') ? commit.trim() : start];
  } else gitOutput(ref, `Could not check whether branch ${branch} exists`);

  try {
    assertDestination();
    await mkdir(dirname(path), { recursive: true });
    assertDestination();
    // Git accepts an empty destination directory, so reserve it before another create can use the same path.
    await mkdir(path);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'forbidden') throw error;
    if ((error as NodeJS.ErrnoException).code === 'EEXIST') throw occupied();
    throw worktreeError('unavailable', `Could not prepare ${path} for a worktree`, (error as Error).message);
  }
  try {
    assertDestination();
    gitOutput(await git(cwd, args, false), `Could not create worktree for ${branch} at ${path}`);
  } catch (error) {
    // Do not remove any files Git wrote before it failed.
    if (!project) await rmdir(path).catch(() => undefined);
    else {
      try { if (workspacePath(project, path, false) === path) await rmdir(path); }
      catch {}
    }
    throw error;
  }
  return { path: await canonicalPath(path), branch, created: true };
}

export async function removeWorktree({ cwd, path, force, project }: { cwd: string; path: string; force?: boolean; project?: TrustedWorkspaceProject }): Promise<HostWorktreesRemoveResult> {
  if (!isAbsolute(path)) throw worktreeError('invalid_request', 'Use the absolute path of the worktree to remove');
  const canonical = project ? workspacePath(project, path, false) : await canonicalPath(resolve(path));
  const target = (await registeredWorktrees(cwd, project)).find(({ entry }) => entry.path === canonical);
  if (!target) throw worktreeError('not_found', `${path} is not a worktree of the repository at ${cwd}`);
  if (target.entry.main) throw worktreeError('invalid_request', `Cannot remove the main checkout at ${path}`);

  const assertTarget = () => {
    if (project && (workspacePath(project, cwd) !== cwd || workspacePath(project, target.gitPath, false) !== canonical || canonical === project.root)) {
      throw worktreeError('forbidden', 'Worktree paths must not be redirected or remove the trusted project.');
    }
  };
  assertTarget();
  if (!force && !target.entry.missing && await porcelainStatus(canonical, true)) return { removed: false, dirty: true };
  assertTarget();
  const removed = await git(cwd, ['worktree', 'remove', ...(force ? ['--force'] : []), '--', target.gitPath], false);
  // Git also checks for files that appeared after status ran, and protects ignored files.
  if (!force && removed.status !== 0 && removed.stderr.includes(' contains modified or untracked files, use --force to delete it')) {
    return { removed: false, dirty: true };
  }
  gitOutput(removed, `Could not remove worktree at ${path}`);
  return { removed: true };
}

export async function describeFolder(cwd: string): Promise<{ branch?: string; worktree: boolean; root?: string; uncommitted?: number }> {
  const { root } = await listWorktrees(cwd);
  if (!root) return { worktree: false };
  const [ref, gitDir, commonDir, status] = await Promise.all([
    git(cwd, ['symbolic-ref', '--quiet', 'HEAD']),
    git(cwd, ['rev-parse', '--path-format=absolute', '--git-dir']),
    git(cwd, ['rev-parse', '--path-format=absolute', '--git-common-dir']),
    porcelainStatus(cwd).catch(() => undefined),
  ]);
  const branch = ref.status === 1 ? undefined : gitOutput(ref, `Could not identify the current branch in ${cwd}`).trimEnd().slice(heads.length);
  const directory = gitOutput(gitDir, `Could not find the Git directory for ${cwd}`).replace(/\r?\n$/, '');
  const commonDirectory = gitOutput(commonDir, `Could not find the common Git directory for ${cwd}`).replace(/\r?\n$/, '');
  return { root, worktree: resolve(directory) !== resolve(commonDirectory), ...(branch && { branch }),
    ...(status !== undefined && { uncommitted: status.split('\n').length - 1 }) };
}

export function managedWorktreePath(agentDir: string, root: string, branch: string): string {
  return join(agentDir, 'worktrees', basename(root), branch.replaceAll('/', '-'));
}

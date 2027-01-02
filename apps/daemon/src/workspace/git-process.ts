import { randomUUID } from 'node:crypto';
import { win32 } from 'node:path';
import type { AgentRuntimeExecResult } from '@felan-ai/agent-core';
import { LIMITS, parseWorkspaceResult, ProtocolValidationError, WORKSPACE_LIMITS } from '@felan-ai/session-protocol';
import { WorkspaceError, workspaceError } from './errors.js';
import { GIT_NOT_WORK_TREE, GIT_REPLY_HEADER_BYTES, gitCommandProgram, gitStatusProgram } from './git-status-program.js';
import { inspectPaths, inspectRuntimeRepositories, removeWorkspaceFile, resolveInside, runtimePath, WorkspaceFolderMissing,
  type WorkspaceFolder, type WorkspacePath } from './paths.js';

const GIT_ARGS = ['--no-pager', '--no-replace-objects', '-c', 'core.fsmonitor=false', '-c', 'core.untrackedCache=false',
  '-c', 'credential.interactive=false', '-c', 'protocol.ext.allow=never'];
// Reads are classified by Git's message text, so they run untranslated. Writes keep the user's locale, which their hooks inherit.
const GIT_READ_ENV = { LC_ALL: 'C', GIT_NO_LAZY_FETCH: '1', GIT_OPTIONAL_LOCKS: '0', GIT_ALLOW_PROTOCOL: '' };
const REPOSITORY_OVERRIDES = ['GIT_DIR', 'GIT_WORK_TREE', 'GIT_COMMON_DIR', 'GIT_INDEX_FILE', 'GIT_OBJECT_DIRECTORY',
  'GIT_ALTERNATE_OBJECT_DIRECTORIES', 'GIT_NAMESPACE'];
const GIT_READ_POLICY = { args: [...GIT_ARGS, '--no-optional-locks', '--literal-pathspecs'], env: GIT_READ_ENV, overrides: REPOSITORY_OVERRIDES };
const STATUS_PROGRAM = gitStatusProgram({ ...GIT_READ_POLICY, limit: WORKSPACE_LIMITS.gitOutputBytes });
const COMMAND_PROGRAM = gitCommandProgram({ env: {}, readEnv: GIT_READ_ENV, overrides: REPOSITORY_OVERRIDES });
export const OBJECT_ID = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/;

class GitError extends WorkspaceError {
  readonly notWorkTree: boolean;

  constructor(exitCode: number, diagnostics: string, killed: boolean) {
    const lines = diagnostics.split(/\r?\n/).map(line => line.trim()).filter(line => line && !line.startsWith('hint:'));
    const last = lines.at(-1);
    const rejection = last?.startsWith('error: failed to push some refs') ? lines.slice().reverse().find(line => /^!\s+\[.*rejected\]/.test(line)) : undefined;
    const message = killed ? 'The Git command did not finish in time.' : rejection ?? last ?? 'The Git command failed.';
    super('unavailable', message.replace(/\b[a-z][a-z0-9+.-]*:\/\/[^\s"'<>]+/gi, '[remote URL]')
      .replace(/[^\s"'<>]+@([\w.-]+):[^\s"'<>]+/g, '[remote URL]')
      .replace(/\b(?:authorization\s*:\s*\S+\s+|(?:password|token|secret)\s*[:=]\s*)\S+/gi, '[redacted]')
      .replace(/[\x00-\x1f\x7f-\x9f]/g, ' ').slice(0, 1000), killed);
    this.notWorkTree = !killed && exitCode === 128 && GIT_NOT_WORK_TREE.test(diagnostics);
  }
}

interface GitOptions {
  write?: boolean;
  network?: boolean;
  literalPaths?: boolean;
  maxOutputBytes?: number;
  allowPartial?: boolean;
  acceptCode?: number;
  stdin?: Uint8Array;
}

export function listIgnoreCommand(runtime: WorkspaceFolder['runtime']) {
  if (REPOSITORY_OVERRIDES.some(key => runtime.getEnvironmentVariable?.(key))) return;
  return { args: [...GIT_ARGS, '--no-optional-locks', 'check-ignore', '--stdin', '-z'], env: GIT_READ_ENV, overrides: REPOSITORY_OVERRIDES };
}

function assertNoRepositoryOverrides(folder: WorkspaceFolder) {
  if (REPOSITORY_OVERRIDES.some(key => folder.runtime.getEnvironmentVariable?.(key))) {
    throw repositoryOverrideError();
  }
}

const repositoryOverrideError = () => workspaceError('unavailable', 'Git repository overrides are not supported for workspace requests.');
const gitCapacityError = () => workspaceError('request_capacity', 'Git output exceeded the workspace limit.');

export async function listRepositories(folder?: WorkspaceFolder) {
  if (!folder) return [];
  return parseWorkspaceResult('git.repositories', await repositoryMetadata(folder));
}

async function repositoryMetadata(folder: WorkspaceFolder, repository?: string) {
  assertNoRepositoryOverrides(folder);
  const result = await inspectRuntimeRepositories(folder, GIT_READ_POLICY, repository);
  if (result === false) throw repositoryOverrideError();
  if (result === null) throw new WorkspaceFolderMissing();
  return result;
}

export async function gitOutput(folder: WorkspaceFolder, args: readonly string[], options: GitOptions = {}) {
  assertNoRepositoryOverrides(folder);
  const maxOutputBytes = options.maxOutputBytes ?? WORKSPACE_LIMITS.gitOutputBytes;
  const gitArgs = [
    ...GIT_ARGS, ...(options.write ? [] : ['--no-optional-locks']),
    ...(options.literalPaths === false ? [] : ['--literal-pathspecs']), ...args,
  ];
  const { runtime, processes } = folder;
  const exec = (command: string, args: readonly string[], capacity: number, env?: Readonly<Record<string, string>>) => {
    const execOptions = { cwd: folder.root, maxOutputBytes: capacity, timeout: options.network ? 120_000 : 10_000,
      ...(env ? { env } : {}), ...(options.stdin ? { stdin: options.stdin } : {}) };
    return processes ? processes.exec(runtime, command, args, execOptions) : runtime.exec(command, args, execOptions);
  };
  if (runtime.kind !== 'host') {
    const config = { limit: maxOutputBytes, write: options.write, partial: options.allowPartial, accept: options.acceptCode,
      input: options.stdin !== undefined };
    const result = await exec('node', ['-e', COMMAND_PROGRAM, '--', 'git-command', JSON.stringify(config), ...gitArgs], maxOutputBytes + GIT_REPLY_HEADER_BYTES);
    const unavailable = () => workspaceError('unavailable', 'Git output is unavailable.');
    const { header, stdout } = runtimeGitReply(result, unavailable);
    if (header?.kind !== 'output' || typeof header.truncated !== 'boolean') throw unavailable();
    const output = boundedOutput(stdout, header.truncated || result.truncated === true, maxOutputBytes);
    if (output.truncated && !options.allowPartial) throw gitCapacityError();
    return output;
  }
  const result = await exec('git', gitArgs, maxOutputBytes, options.write ? undefined : GIT_READ_ENV);
  const output = boundedOutput(result.stdout, result.truncated === true, maxOutputBytes);
  if (!result.killed && output.truncated && !options.allowPartial) throw gitCapacityError();
  if (result.killed || (result.code !== 0 && result.code !== options.acceptCode)) {
    throw new GitError(result.code, result.stderr.trim() || result.stdout, result.killed);
  }
  return output;
}

function boundedOutput(stdout: string, truncated: boolean, maxOutputBytes: number) {
  const overLimit = Buffer.byteLength(stdout) > maxOutputBytes;
  return { stdout: overLimit ? Buffer.from(stdout).subarray(0, maxOutputBytes).toString('utf8') : stdout, truncated: truncated || overLimit };
}

function runtimeGitReply(result: AgentRuntimeExecResult, unavailable: () => WorkspaceError) {
  if (result.killed) throw new GitError(result.code, '', true);
  const split = result.stdout.indexOf('\n');
  if (result.code !== 0 || split < 0 || Buffer.byteLength(result.stdout.slice(0, split + 1)) > GIT_REPLY_HEADER_BYTES) throw unavailable();
  let header: Record<string, unknown> | null;
  try { header = JSON.parse(result.stdout.slice(0, split)) as Record<string, unknown> | null; }
  catch { throw unavailable(); }
  const stdout = result.stdout.slice(split + 1);
  switch (header?.kind) {
    case 'override': throw repositoryOverrideError();
    case 'capacity': throw gitCapacityError();
    case 'git-error': {
      if (typeof header.code !== 'number' || typeof header.killed !== 'boolean') throw unavailable();
      throw new GitError(header.code, stdout, header.killed);
    }
  }
  return { header, stdout };
}

type RuntimeGitStatus = { kind: 'missing' } | { kind: 'plain' }
  | { kind: 'status'; prefix: string; remote?: string; stdout: string; truncated: boolean };

export async function readRuntimeGitStatus(folder: WorkspaceFolder, selected: boolean): Promise<RuntimeGitStatus> {
  assertNoRepositoryOverrides(folder);
  const { runtime, processes } = folder;
  const mode = selected ? 'selected' : folder.reused ? 'reused' : undefined;
  const args = ['-e', STATUS_PROGRAM, '--', 'git-status', folder.root, ...(mode ? [mode] : [])];
  const limit = WORKSPACE_LIMITS.gitOutputBytes;
  const options = { cwd: runtime.cwd, timeout: 10_000, maxOutputBytes: limit + GIT_REPLY_HEADER_BYTES };
  const result = await (processes ? processes.exec(runtime, 'node', args, options) : runtime.exec('node', args, options));
  const unavailable = () => workspaceError('unavailable', 'Git status is unavailable.');
  const { header, stdout } = runtimeGitReply(result, unavailable);
  switch (header?.kind) {
    case 'missing': folder.invalidate?.(); return { kind: 'missing' };
    case 'plain': return { kind: 'plain' };
    case 'changed':
    case 'unidentified':
      folder.invalidate?.();
      throw workspaceError('unavailable', header.kind === 'changed' ? 'The workspace folder changed.' : 'Git did not identify the workspace folder.');
    case 'status': {
      const { prefix, remote, truncated } = header;
      if (typeof prefix !== 'string' || (remote !== undefined && typeof remote !== 'string') || typeof truncated !== 'boolean') throw unavailable();
      return { kind: 'status', prefix, ...(remote !== undefined && { remote }), ...boundedOutput(stdout, truncated || result.truncated === true, limit) };
    }
    default: throw unavailable();
  }
}

export async function git(folder: WorkspaceFolder, args: readonly string[], options?: GitOptions): Promise<string> {
  return (await gitOutput(folder, args, options)).stdout;
}

function stripGitNewline(output: string): string {
  return output.endsWith('\n') ? output.slice(0, -1) : output;
}

export async function gitLine(folder: WorkspaceFolder, args: readonly string[]): Promise<string> {
  return stripGitNewline(await git(folder, args));
}

export async function optionalGitLine(folder: WorkspaceFolder, args: readonly string[]): Promise<string | undefined> {
  const result = await gitOutput(folder, args, { acceptCode: 1 });
  return stripGitNewline(result.stdout) || undefined;
}

async function revParse(folder: WorkspaceFolder, ...args: string[]): Promise<string | undefined> {
  try {
    return await gitLine(folder, ['rev-parse', ...args]);
  } catch (error) {
    if (!(error instanceof GitError && error.notWorkTree)) throw error;
  }
}

export async function findRepository(folder?: WorkspaceFolder): Promise<(WorkspaceFolder & { prefix: string }) | undefined> {
  if (!folder) return;
  if (!folder.reused) return repositoryAt(folder, await revParse(folder, '--show-toplevel'));
  // Check that Git resolved the cached cwd itself, not a new symlink to another folder in the same repository.
  const location = await revParse(folder, '--show-prefix', '--show-toplevel');
  if (location === undefined) return;
  const split = location.indexOf('\n');
  if (split < 0) {
    folder.invalidate?.();
    throw workspaceError('unavailable', 'Git did not identify the workspace folder.');
  }
  const windows = runtimePath(folder.root) === win32;
  const nativeLine = (line: string) => windows ? line.replace(/\r$/, '') : line;
  const repository = repositoryAt(folder, nativeLine(location.slice(split + 1)));
  if (!repository || nativeLine(location.slice(0, split)) !== (repository.prefix ? `${repository.prefix}/` : '')) {
    folder.invalidate?.();
    throw workspaceError('unavailable', 'The workspace folder changed.');
  }
  return repository;
}

function repositoryAt(folder: WorkspaceFolder, root: string | undefined) {
  const paths = runtimePath(folder.root);
  if (!root || !paths.isAbsolute(root)) return;
  const relative = paths.relative(root, folder.root);
  if (paths.isAbsolute(relative) || relative === '..' || relative.startsWith(`..${paths.sep}`)) return;
  const prefix = relative.split(paths.sep).join('/');
  return { ...folder, root: paths.normalize(root), prefix };
}

export async function findRepositoryGitDirs(folder: WorkspaceFolder) {
  const output = await revParse(folder, '--path-format=absolute', '--show-toplevel', '--absolute-git-dir', '--git-common-dir');
  if (output === undefined) return;
  const lines = runtimePath(folder.root) === win32 ? output.replace(/\r$/, '').split(/\r?\n/) : output.split('\n');
  const [root, gitDir, commonDir, ...extra] = lines;
  if (root && gitDir && commonDir && !extra.length) {
    const repository = repositoryAt(folder, root);
    return repository ? { repository, gitDir, commonDir } : undefined;
  }
  // Git prints these paths unquoted, so a path with a newline needs its own command.
  const repository = await findRepository(folder);
  if (!repository) return;
  const separateGitDir = await gitLine(repository, ['rev-parse', '--absolute-git-dir']);
  const separateCommonDir = await gitLine(repository, ['rev-parse', '--path-format=absolute', '--git-common-dir']);
  return { repository, gitDir: separateGitDir, commonDir: separateCommonDir };
}

export function validGitPath(path: string): boolean {
  return path.length > 0 && Buffer.byteLength(path) <= LIMITS.pathBytes && !/[\\\0]/.test(path)
    && !/^[a-z]:/i.test(path) && path.split('/').every(part => part && part !== '.' && part !== '..'
      && !/^\.git$/i.test(part.replace(/[\u200c-\u200f\u202a-\u202e\u206a-\u206f\ufeff]/g, '')));
}

function validatePath(folder: WorkspaceFolder, path: string): void {
  if (!validGitPath(path)) throw new ProtocolValidationError('invalid_request', 'Choose a file inside the Git repository.');
  if (runtimePath(folder.root) === win32 && path.split('/').some(part => /[:"<>|?*]|[. ]$|^(?:con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])(?:\.|$)|^\.?git~[1-9]/i.test(part))) {
    throw new ProtocolValidationError('invalid_request', 'Choose a valid Windows file path.');
  }
}

export const invalidRepository = () => new ProtocolValidationError('invalid_request', 'Choose a Git worktree directly inside the session folder.');

export async function resolveSelectedRepository(folder: WorkspaceFolder | undefined, repository: string) {
  if (!folder) throw new WorkspaceFolderMissing();
  if (repository.includes('/')) throw invalidRepository();
  validatePath(folder, repository);
  const target = await repositoryMetadata(folder, repository);
  if (!target || typeof target !== 'object' || 'invalid' in target) throw invalidRepository();
  if ('gitError' in target) {
    const { gitError } = target;
    if (!gitError || typeof gitError !== 'object' || !('code' in gitError) || typeof gitError.code !== 'number' ||
        !('diagnostics' in gitError) || typeof gitError.diagnostics !== 'string' || !('killed' in gitError) || typeof gitError.killed !== 'boolean') {
      throw workspaceError('unavailable', 'Git did not identify the repository.');
    }
    const error = new GitError(gitError.code, gitError.diagnostics, gitError.killed);
    if (error.notWorkTree) throw invalidRepository();
    throw error;
  }
  if (!('root' in target) || typeof target.root !== 'string' || !('commonDir' in target) || typeof target.commonDir !== 'string' ||
      !('identity' in target) || typeof target.identity !== 'string') throw workspaceError('unavailable', 'Git did not identify the repository.');
  const { root, commonDir, identity } = target;
  const paths = runtimePath(folder.root);
  if (!paths.isAbsolute(root) || paths.relative(paths.join(folder.root, repository), root) || !paths.isAbsolute(commonDir)) throw invalidRepository();
  return { runtime: folder.runtime, root, commonDir, identity, prefix: '', ...(folder.processes && { processes: folder.processes }) };
}

export async function findWorkspaceRepository(folder: WorkspaceFolder | undefined, repository?: string) {
  return repository === undefined ? findRepository(folder) : resolveSelectedRepository(folder, repository);
}

function safeTarget(folder: WorkspaceFolder, path: string, target: WorkspacePath, forWrite: boolean) {
  const paths = runtimePath(folder.root);
  const relative = paths.relative(folder.root, target.absolute).split(paths.sep).join('/');
  if (target.kind === 'outside' || !validGitPath(relative)) {
    throw new ProtocolValidationError('invalid_request', 'Path must stay inside the Git repository.');
  }
  if (forWrite && (target.kind === 'directory' || paths.relative(paths.resolve(folder.root, path), target.absolute))) {
    throw new ProtocolValidationError('invalid_request', 'Git actions require a file path without symbolic links.');
  }
  return target;
}

export async function gitTarget(folder: WorkspaceFolder, path: string, forWrite = false) {
  validatePath(folder, path);
  return safeTarget(folder, path, await resolveInside(folder, path), forWrite);
}

export async function gitWriteTargets(folder: WorkspaceFolder, files: string[]) {
  for (const path of files) validatePath(folder, path);
  const targets = await inspectPaths(folder, files);
  return targets.map((target, i) => ({ path: files[i]!, ...safeTarget(folder, files[i]!, target, true) }));
}

export async function withGitInput<T>(folder: WorkspaceFolder, content: Uint8Array, use: (path: string) => Promise<T>): Promise<T> {
  const name = `.felan-git-${randomUUID()}.tmp`;
  const paths = runtimePath(folder.root);
  const metadata = await resolveInside(folder, '.git', { allowGitMetadata: true }).catch((error: unknown) => {
    if (!(error instanceof ProtocolValidationError)) throw error;
  });
  // Standard worktrees can hide the input from status and hooks. Linked worktrees may keep metadata outside the runtime's root.
  const relative = metadata?.kind === 'directory' && !paths.relative(paths.join(folder.root, '.git'), metadata.absolute) ? `.git/${name}` : name;
  const target = await resolveInside(folder, relative, { allowGitMetadata: true });
  if (target.kind !== 'missing' || paths.relative(paths.resolve(folder.root, relative), target.absolute)) {
    throw workspaceError('unavailable', 'Could not reserve a Git input file.');
  }
  const { absolute } = target;
  await folder.runtime.writeFile(absolute, content, { exclusive: true, noFollow: true });
  try {
    return await use(`./${relative}`);
  } finally {
    await removeWorkspaceFile(folder, relative);
  }
}

// The default leaves room for Windows command-line quoting and the fixed Git arguments.
export function* pathBatches(paths: Iterable<string>, maxBytes = 8_192): Generator<string[]> {
  let batch: string[] = [];
  let bytes = 0;
  for (const path of paths) {
    const size = Buffer.byteLength(path) + 1;
    if (batch.length && bytes + size > maxBytes) {
      yield batch;
      batch = [];
      bytes = 0;
    }
    batch.push(path);
    bytes += size;
  }
  if (batch.length) yield batch;
}

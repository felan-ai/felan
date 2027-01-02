import type { AgentRuntime } from '@felan-ai/agent-core';
import { ProtocolValidationError, WORKSPACE_LIMITS, type WorkspaceMethod, type WorkspaceParams,
  type WorkspaceResult } from '@felan-ai/session-protocol';
import { writeCommitMessage, type AskCommitMessage } from './commit-message.js';
import { WorkspaceError, workspaceError } from './errors.js';
import { MISSING_FILE, readWorkingFile } from './file-text.js';
import { diffFingerprint, readGitFile, runHunk, type FileDiff, type HunkPreview } from './git-hunks.js';
import { findRepository, findWorkspaceRepository, git, gitLine, gitOutput, gitTarget, gitWriteTargets, invalidRepository, listRepositories,
  optionalGitLine, pathBatches, readRuntimeGitStatus, resolveSelectedRepository, validGitPath, withGitInput } from './git-process.js';
import { GIT_BRANCH_HEAD, GIT_STATUS_ARGS } from './git-status-program.js';
import { folderMissing, removeWorkspaceFile, runtimePath, WorkspaceFolderMissing, type WorkspaceFolder } from './paths.js';

interface GitContext { readonly caller: object; readonly session: string; readonly ask: AskCommitMessage }

type GitHandlers = { [M in Extract<WorkspaceMethod, `git.${string}`>]: (
  folder: WorkspaceFolder | undefined, params: WorkspaceParams<M>, context?: GitContext,
) => Promise<WorkspaceResult<M>> };

type CommitFile = WorkspaceResult<'git.commitFiles'>[number];
type Change = CommitFile & { staged: boolean; conflict?: string };
type GitLog = WorkspaceResult<'git.log'>;
type Commit = GitLog['commits'][number];
const MAX_CHANGES = 2_000;
const MAX_PREVIEWS = 128;
const MISSING_DIFF = { original: MISSING_FILE, modified: MISSING_FILE };

function statusKind(code: string | undefined): CommitFile['status'] | undefined {
  switch (code) {
    case 'M': case 'T': return 'modified';
    case 'A': case 'C': return 'added';
    case 'D': return 'deleted';
    case 'R': return 'renamed';
    case 'U': return 'conflicted';
  }
}

function nulRecords(output: string): string[] {
  const records = output.split('\0');
  records.pop();
  return records;
}

function* statusChanges(records: string[]): Iterable<Change> {
  for (let i = 0; i < records.length; i++) {
    const record = records[i]!;
    if (record.startsWith('? ')) {
      const path = record.slice(2);
      if (validGitPath(path)) yield { path, status: 'untracked', staged: false };
      continue;
    }
    const fields = record[0] === 'u' ? 10 : record[0] === '2' ? 9 : record[0] === '1' ? 8 : 0;
    if (!fields) continue;
    let pathStart = 0;
    for (let field = 0; field < fields; field++) pathStart = record.indexOf(' ', pathStart) + 1;
    const path = record.slice(pathStart);
    const oldPath = record[0] === '2' ? records[++i] : undefined;
    if (!validGitPath(path) || (record[0] === '2' && !oldPath)) continue;
    if (record[0] === 'u') {
      yield { path, status: 'conflicted', conflict: record.slice(2, 4), staged: false };
      continue;
    }
    for (const [statusCode, staged] of [[record[2], true], [record[3], false]] as const) {
      const status = statusKind(statusCode);
      if (!status) continue;
      if (status !== 'renamed') yield { path, status, staged };
      else if (oldPath && validGitPath(oldPath)) yield { path, oldPath, status, staged };
      else yield { path, status: 'added', staged };
    }
  }
}

function parseStatus({ stdout, truncated }: { stdout: string; truncated: boolean }) {
  const records = nulRecords(stdout);
  const header = (prefix: string) => records.find(record => record.startsWith(prefix))?.slice(prefix.length);
  const branch = header(GIT_BRANCH_HEAD);
  const upstream = header('# branch.upstream ');
  const counts = /^\+(\d+) -(\d+)$/.exec(header('# branch.ab ') ?? '');
  const changes: Change[] = [];
  let changeCount = 0;
  let bytes = 0;
  for (const change of statusChanges(records)) {
    changeCount++;
    if (changes.length >= MAX_CHANGES) continue;
    bytes += Buffer.byteLength(JSON.stringify(change)) + 1;
    if (bytes < WORKSPACE_LIMITS.gitOutputBytes - 8_192) changes.push(change);
  }
  return { branch: branch === '(detached)' ? undefined : branch, upstream, counts, changes,
    ...(!truncated && { changeCount }), ...((truncated || changeCount > changes.length) && { truncated: true as const }) };
}

async function readStatus(repository: WorkspaceFolder) {
  return parseStatus(await gitOutput(repository, GIT_STATUS_ARGS, { allowPartial: true }));
}

function parseCommitFiles(output: string): CommitFile[] {
  const fields = nulRecords(output);
  const files: CommitFile[] = [];
  for (let i = 0; i + 1 < fields.length; i++) {
    const code = fields[i]![0];
    const status = statusKind(code);
    const source = fields[++i]!;
    const path = code === 'R' || code === 'C' ? fields[++i] : source;
    if (!status || !path || !validGitPath(path)) continue;
    if (status === 'renamed' && validGitPath(source)) files.push({ oldPath: source, path, status });
    else files.push({ path, status: status === 'renamed' ? 'added' : status });
  }
  return files;
}

async function readCommitFiles(repository: WorkspaceFolder, commit: string): Promise<CommitFile[]> {
  const parent = await historyRef(repository, `${commit}^1`);
  return parseCommitFiles(await git(repository, ['diff-tree', '-r', '-z', '--no-commit-id', '--name-status', '--find-renames',
    '--ignore-submodules=dirty', ...(parent ? [parent.revision, commit] : ['--root', commit]), '--']));
}

const COMMIT_FIELDS = 6;
const COMMIT_FORMAT = '--format=%H%x00%P%x00%D%x00%an%x00%at%x00%B';

function commitRefs(decoration: string): Commit['refs'] {
  return decoration.split(', ').flatMap(entry => {
    const id = entry.replace(/^(?:HEAD -> |tag: )/, '');
    const name = /^refs\/(?:heads|remotes|tags)\/(.+)$/.exec(id)?.[1];
    return name && !/^refs\/remotes\/[^/]+\/HEAD$/.test(id) ? [{ id, name }] : [];
  });
}

function parseLog(output: string): Commit[] {
  const fields = output.split('\0');
  const commits: Commit[] = [];
  for (let i = 0; i < fields.length; i += COMMIT_FIELDS) {
    // Git puts shortstat after the last NUL of a commit, before the next commit's hash.
    const [, summary, hash] = /^(?:\n(.+)\n?)?([\da-f]{40,64})?$/.exec(fields[i]!) ?? [];
    const previous = commits.at(-1);
    if (summary && previous) {
      const count = (unit: string) => Number(new RegExp(`(\\d+) ${unit}`).exec(summary)?.[1] ?? 0);
      previous.stats = { files: count('file'), insertions: count('insertion'), deletions: count('deletion') };
    }
    if (!hash || i + COMMIT_FIELDS >= fields.length) continue;
    const message = fields[i + 5]!.trimEnd();
    const time = Number(fields[i + 4]) * 1_000;
    commits.push({ hash, parents: fields[i + 1]!.split(' ').filter(Boolean), refs: commitRefs(fields[i + 2]!),
      author: fields[i + 3]!, time: Number.isSafeInteger(time) && time >= 0 ? time : 0, subject: message.split('\n', 1)[0]!, message });
  }
  return commits;
}

async function historyRef(repository: WorkspaceFolder, id: string | undefined): Promise<GitLog['current']> {
  const revision = id && await optionalGitLine(repository, ['rev-parse', '--verify', '--quiet', '--end-of-options', `${id}^{commit}`]);
  if (id && revision) return { id, name: id.replace(/^refs\/(?:heads|remotes)\//, ''), revision };
}

const GIT_PATH_ESCAPES: Record<string, string> = { a: '\x07', b: '\b', t: '\t', n: '\n', v: '\v', f: '\f', r: '\r', '"': '"', '\\': '\\' };

function unquoteGitPath(line: string): string {
  if (!line.startsWith('"') || !line.endsWith('"')) return line;
  const bytes = line.slice(1, -1).replace(/\\([0-7]{3}|.)/g, (_, value: string) =>
    GIT_PATH_ESCAPES[value] ?? String.fromCharCode(Number.parseInt(value, 8)));
  return Buffer.from(bytes, 'latin1').toString('utf8');
}

function optionalForFiles(error: unknown): undefined {
  if (!(error instanceof WorkspaceError)) throw error;
}

export async function ignoredEntries(folder: WorkspaceFolder, paths: string[]): Promise<Set<string>> {
  const ignored = new Set<string>();
  const candidates = paths.filter(validGitPath);
  if (!candidates.length || !await findRepository(folder).catch(optionalForFiles)) return ignored;
  // check-ignore rejects --literal-pathspecs. The ./ prefix prevents pathspec magic.
  const literal = candidates.map(path => `./${path}`);
  const host = folder.runtime.kind === 'host';
  for (const batch of pathBatches(literal, host ? 1024 * 1024 : undefined)) {
    const output = host
      ? await git(folder, ['check-ignore', '--stdin', '-z'], { stdin: Buffer.from(`${batch.join('\0')}\0`), acceptCode: 1, literalPaths: false }).catch(optionalForFiles)
      : await git(folder, ['-c', 'core.quotePath=true', 'check-ignore', '--', ...batch], { acceptCode: 1, literalPaths: false }).catch(optionalForFiles);
    if (!output) continue;
    const originals = new Set(batch.map(path => path.slice(2)));
    for (const entry of host ? nulRecords(output) : output.split('\n').map(unquoteGitPath)) {
      const path = entry.replace(/^\.\//, '');
      if (originals.has(path)) ignored.add(path);
    }
  }
  return ignored;
}

export async function gitSearchPaths(folder: WorkspaceFolder): Promise<string[] | undefined> {
  if (!await findRepository(folder).catch(optionalForFiles)) return;
  const result = await gitOutput(folder, ['ls-files', '-co', '--exclude-standard', '-z', '--', '.'], { allowPartial: true }).catch(optionalForFiles);
  if (result) return [...new Set(nulRecords(result.stdout).filter(validGitPath))];
}

const config = (folder: WorkspaceFolder, key: string) => optionalGitLine(folder, ['config', '--get', key]);
const currentBranch = (folder: WorkspaceFolder) => optionalGitLine(folder, ['symbolic-ref', '--quiet', '--short', 'HEAD']);
const head = (folder: WorkspaceFolder) => optionalGitLine(folder, ['rev-parse', '--verify', '--quiet', 'HEAD']);

async function pushRemote(repository: WorkspaceFolder, branch: string | undefined, trackingRemote?: string): Promise<string | undefined> {
  const remotes = (await gitLine(repository, ['remote'])).split('\n').filter(Boolean);
  if (!remotes.length) return;
  const configured = (branch && await config(repository, `branch.${branch}.pushRemote`))
    || await config(repository, 'remote.pushDefault') || trackingRemote || (branch && await config(repository, `branch.${branch}.remote`));
  if (configured && configured !== '.') return remotes.includes(configured) ? configured : undefined;
  if (remotes.includes('origin')) return 'origin';
  if (remotes.length === 1) return remotes[0];
}

async function workspaceStatus(folder: WorkspaceFolder, selected: boolean) {
  if (folder.runtime.kind !== 'host') {
    const result = await readRuntimeGitStatus(folder, selected);
    if (result.kind !== 'status') return result;
    return { kind: 'status' as const, prefix: result.prefix, remote: result.remote, status: parseStatus(result) };
  }
  const repository = await findRepository(folder);
  if (!repository || (selected && repository.prefix)) return { kind: 'plain' as const };
  const status = await readStatus(repository);
  return { kind: 'status' as const, prefix: repository.prefix, remote: await pushRemote(repository, status.branch), status };
}

function pullRequestUrl(remote: string, branch: string): string | null {
  const scp = !remote.includes('://') && /^(?:[^@/]+@)?([\w.-]+):([^/].+)$/.exec(remote);
  let url: URL;
  try { url = new URL(scp ? `ssh://${scp[1]}/${scp[2]}` : remote); } catch { return null; }
  if (url.protocol !== 'https:' && url.protocol !== 'ssh:') return null;
  const project = url.pathname.replace(/\/$/, '').replace(/\.git$/, '');
  if (!/^\/[^/]+\/.+/.test(project)) return null;
  const source = encodeURIComponent(branch);
  const base = `https://${url.hostname}${project}`;
  switch (url.hostname) {
    case 'github.com': return `${base}/compare/${source}?expand=1`;
    case 'gitlab.com': return `${base}/-/merge_requests/new?merge_request%5Bsource_branch%5D=${source}`;
    case 'bitbucket.org': return `${base}/pull-requests/new?source=${source}`;
    default: return null;
  }
}

const previewsByCaller = new WeakMap<object, Map<string, HunkPreview>>();
function previews(folder: WorkspaceFolder, context?: GitContext): Map<string, HunkPreview> {
  const owner = context?.caller ?? folder.runtime;
  const existing = previewsByCaller.get(owner);
  if (existing) return existing;
  const created = new Map<string, HunkPreview>();
  previewsByCaller.set(owner, created);
  return created;
}

function previewKey(repository: WorkspaceFolder, path: string, staged: boolean, context?: GitContext) {
  return JSON.stringify([context?.session, repository.root, path, staged]);
}

async function gitDiff(folder: WorkspaceFolder | undefined, change: WorkspaceParams<'git.diff'>, context?: GitContext): Promise<FileDiff> {
  const repository = await findWorkspaceRepository(folder, change.repository);
  if (!repository) return MISSING_DIFF;
  const { path, staged } = change;
  await gitTarget(repository, path);
  const { changes } = await readStatus(repository);
  const entry = changes.find(candidate => candidate.path === path && candidate.staged === staged);
  if (!entry) throw new ProtocolValidationError('invalid_request', 'This file is not a reported Git change.');
  const oldPath = entry.oldPath ?? path;
  if (entry.oldPath) await gitTarget(repository, oldPath);
  const [original, modified] = await Promise.all(staged ? [
    entry.status === 'added' ? MISSING_FILE : readGitFile(repository, `HEAD:${oldPath}`, oldPath),
    readGitFile(repository, `:0:${path}`, path),
  ] : [
    entry.status === 'untracked' ? MISSING_FILE : readGitFile(repository, `:0:${oldPath}`, oldPath),
    readWorkingFile(repository, path, false),
  ]);
  const diff = { original, modified };
  const cache = previews(repository, context);
  const key = previewKey(repository, path, staged, context);
  cache.delete(key);
  cache.set(key, { fingerprint: diffFingerprint(diff), ...(staged && { headPath: oldPath }) });
  if (cache.size > MAX_PREVIEWS) cache.delete(cache.keys().next().value!);
  return diff;
}

async function runFileAction(repository: WorkspaceFolder, action: Extract<WorkspaceParams<'git.action'>, { paths: string[] }>) {
  const write = { write: true };
  const paths = [...new Set(action.paths)];
  // Validate the entire batch before touching the index or worktree.
  const files = await gitWriteTargets(repository, paths);
  const usePaths = async (args: string[], input: string[]) => {
    if (!input.length) return;
    const batches = pathBatches(input);
    const first = batches.next().value;
    if (batches.next().done && first) await git(repository, [...args, '--', ...first], write);
    else await withGitInput(repository, Buffer.from(`${input.join('\0')}\0`), async file => {
      await git(repository, [...args, `--pathspec-from-file=${file}`, '--pathspec-file-nul'], write);
    });
  };
  if (action.type === 'stage') return usePaths(['add'], paths);
  if (action.type === 'unstage') return usePaths(await head(repository) ? ['restore', '--staged'] : ['rm', '--cached', '-f', '--ignore-unmatch'], paths);

  const tracked = new Set<string>();
  for (const batch of pathBatches(paths)) {
    const output = await git(repository, ['ls-files', '-z', '--', ...batch]);
    for (const path of nulRecords(output)) tracked.add(path);
  }
  await usePaths(['restore', '--worktree'], paths.filter(path => tracked.has(path)));
  for (const file of files) {
    if (file.kind !== 'file' || tracked.has(file.path)) continue;
    await removeWorkspaceFile(repository, file.path, file.identity);
  }
}

async function runAction(repository: WorkspaceFolder, action: WorkspaceParams<'git.action'>, context?: GitContext) {
  const write = { write: true };
  const network = { ...write, network: true };
  switch (action.type) {
    case 'stage': case 'unstage': case 'discard':
      return runFileAction(repository, action);
    case 'stage-hunk': case 'unstage-hunk': case 'discard-hunk': {
      const cache = previews(repository, context);
      const key = previewKey(repository, action.path, action.type === 'unstage-hunk', context);
      await runHunk(repository, action, cache.get(key));
      cache.delete(key);
      return;
    }
    case 'commit': {
      if (!action.amend && !action.message.trim()) throw new ProtocolValidationError('invalid_request', 'Enter a commit message.');
      const args = ['commit', ...(action.amend ? ['--amend'] : [])];
      if (action.message.includes('\0')) throw new ProtocolValidationError('invalid_request', 'A commit message cannot contain a NUL character.');
      if (!action.message) await git(repository, [...args, '--no-edit'], write);
      else await withGitInput(repository, Buffer.from(action.message), async input => {
        await git(repository, [...args, `--file=${input}`], write);
      });
      return;
    }
    case 'push': {
      const branch = await currentBranch(repository);
      if (!branch) throw workspaceError('invalid_request', 'Switch to a branch before pushing.');
      const [merge, trackingRemote] = await Promise.all([config(repository, `branch.${branch}.merge`), config(repository, `branch.${branch}.remote`)]);
      const remote = await pushRemote(repository, branch, trackingRemote);
      if (!remote) throw workspaceError('invalid_request', 'Set a push remote before publishing this branch.');
      const branchRef = `refs/heads/${branch}`;
      const destination = trackingRemote === remote && merge?.startsWith('refs/heads/') ? merge : branchRef;
      await git(repository, ['push', ...(!merge ? ['--set-upstream'] : []), '--', remote, `${branchRef}:${destination}`], network);
      return;
    }
    case 'pull':
      await git(repository, ['pull', '--ff-only'], network);
      return;
    case 'fetch': {
      const branch = await currentBranch(repository);
      const remote = (branch && await config(repository, `branch.${branch}.remote`)) || await pushRemote(repository, branch);
      await git(repository, ['fetch', ...(remote ? ['--', remote] : [])], network);
      return;
    }
    case 'create-branch': case 'switch-branch': {
      const { branch } = action;
      if (branch.startsWith('-') || branch.includes('\0') || await gitLine(repository, ['check-ref-format', '--branch', branch]).catch(() => undefined) !== branch) {
        throw new ProtocolValidationError('invalid_request', 'Enter a valid branch name.');
      }
      if (action.type === 'create-branch') await git(repository, ['switch', '-c', branch], write);
      else {
        const refs = new Set((await gitLine(repository, ['for-each-ref', '--format=%(refname)', `refs/heads/${branch}`, `refs/remotes/${branch}`])).split('\n'));
        const track = !refs.has(`refs/heads/${branch}`) && refs.has(`refs/remotes/${branch}`);
        await git(repository, ['switch', ...(track ? ['--track'] : []), '--', branch], write);
      }
      return;
    }
  }
}

const hostWrites = new Map<string, Promise<void>>();
const runtimeWrites = new WeakMap<AgentRuntime, Map<string, Promise<void>>>();
function writesFor(runtime: AgentRuntime): Map<string, Promise<void>> {
  if (runtime.kind === 'host') return hostWrites;
  const existing = runtimeWrites.get(runtime);
  if (existing) return existing;
  const created = new Map<string, Promise<void>>();
  runtimeWrites.set(runtime, created);
  return created;
}

export const gitHandlers: GitHandlers = {
  'git.repositories': listRepositories,
  async 'git.status'(folder, { repository }) {
    if (!folder) return folderMissing;
    const selected = repository !== undefined;
    const target = selected ? await resolveSelectedRepository(folder, repository).catch((error: unknown) => {
      if (!(error instanceof WorkspaceFolderMissing)) throw error;
      folder.invalidate?.();
    }) : folder;
    if (!target) return folderMissing;
    const result = await workspaceStatus(target, selected);
    if (selected && result.kind !== 'status') throw invalidRepository();
    if (result.kind === 'missing') return folderMissing;
    if (result.kind === 'plain') return { available: true, repository: false };
    const { prefix, remote, status: { branch, upstream, counts, ...status } } = result;
    return { available: true, repository: true, prefix, ...status,
      ...(branch && { branch }), ...(upstream && { upstream }), ...(remote && { remote }),
      ...(counts && { ahead: Number(counts[1]), behind: Number(counts[2]) }) };
  },
  'git.diff': gitDiff,
  async 'git.log'(folder, { limit, repository: selected }) {
    const repository = await findWorkspaceRepository(folder, selected);
    const revision = repository && await head(repository);
    if (!repository || !revision) return { commits: [], more: false };
    const branch = await currentBranch(repository);
    const [upstreamId, trackingRemote] = branch ? await Promise.all([
      optionalGitLine(repository, ['for-each-ref', '--format=%(upstream)', `refs/heads/${branch}`]),
      config(repository, `branch.${branch}.remote`),
    ]) : [];
    const remote = await pushRemote(repository, branch, trackingRemote);
    const defaultId = remote && await optionalGitLine(repository, ['symbolic-ref', '--quiet', `refs/remotes/${remote}/HEAD`]);
    const [upstream, base] = await Promise.all([historyRef(repository, upstreamId),
      historyRef(repository, branch && defaultId !== upstreamId ? defaultId : undefined)]);
    const mergeBase = upstream && upstream.revision !== revision
      ? await optionalGitLine(repository, ['merge-base', revision, upstream.revision]) : undefined;
    const revisions = [...new Set([revision, upstream?.revision, base?.revision].filter(value => value !== undefined))];
    const read = (options: string[]) => gitOutput(repository, ['log', '--topo-order', '--decorate=full', '-z', COMMIT_FORMAT,
      `--max-count=${limit + 1}`, ...options, ...revisions, '--'], { allowPartial: true });
    const { stdout, truncated } = await read(['--shortstat', '--no-ext-diff', '--no-textconv']).catch(() => read([]));
    const parsed = parseLog(stdout);
    const result: GitLog = { commits: [], more: true,
      current: branch ? { id: `refs/heads/${branch}`, name: branch, revision } : { id: 'HEAD', name: revision.slice(0, 8), revision },
      ...(upstream && { upstream }), ...(base && { base }), ...(mergeBase && { mergeBase }) };
    let bytes = Buffer.byteLength(JSON.stringify(result)) + 1;
    for (const commit of parsed.slice(0, limit)) {
      bytes += Buffer.byteLength(JSON.stringify(commit)) + 1;
      if (bytes > WORKSPACE_LIMITS.gitOutputBytes) break;
      result.commits.push(commit);
    }
    result.more = truncated || parsed.length > result.commits.length;
    return result;
  },
  async 'git.branches'(folder, { repository: selected }) {
    const repository = await findWorkspaceRepository(folder, selected);
    if (!repository) return [];
    const output = await gitLine(repository, ['for-each-ref', '--format=%(refname)%00%(HEAD)%00%(symref)', 'refs/heads', 'refs/remotes']);
    return output.split('\n').flatMap(line => {
      const [ref, head, alias] = line.split('\0');
      if (!ref || alias) return [];
      if (ref.startsWith('refs/heads/')) return [{ name: ref.slice('refs/heads/'.length), current: head === '*' }];
      return [{ name: ref.slice('refs/remotes/'.length), current: false, remote: true as const }];
    });
  },
  async 'git.commitFiles'(folder, { commit, repository: selected }) {
    const repository = await findWorkspaceRepository(folder, selected);
    return repository ? readCommitFiles(repository, commit) : [];
  },
  async 'git.commitDiff'(folder, { commit, path, oldPath, repository: selected }) {
    const repository = await findWorkspaceRepository(folder, selected);
    if (!repository) return MISSING_DIFF;
    const entry = (await readCommitFiles(repository, commit)).find(candidate => candidate.path === path);
    if (!entry || (oldPath !== undefined && oldPath !== (entry.oldPath ?? path))) {
      throw new ProtocolValidationError('invalid_request', 'This file is not a reported change in the commit.');
    }
    const source = entry.oldPath ?? path;
    await Promise.all([gitTarget(repository, path), ...(source !== path ? [gitTarget(repository, source)] : [])]);
    const [original, modified] = await Promise.all([
      entry.status === 'added' ? MISSING_FILE : readGitFile(repository, `${commit}^1:${source}`, source),
      readGitFile(repository, `${commit}:${path}`, path),
    ]);
    return { original, modified };
  },
  async 'git.pullRequestUrl'(folder, { repository: selected }) {
    const repository = await findWorkspaceRepository(folder, selected);
    if (!repository) return null;
    const branch = await currentBranch(repository);
    if (!branch) return null;
    const remote = await pushRemote(repository, branch);
    if (!remote) return null;
    return pullRequestUrl(await gitLine(repository, ['remote', 'get-url', '--push', '--', remote]), branch);
  },
  async 'git.commitMessage'(folder, { repository: selected }, context) {
    const ask = context?.ask;
    if (!ask) throw workspaceError('unsupported_operation', 'The commit message writer is not available.');
    const repository = await findWorkspaceRepository(folder, selected);
    if (!repository) throw workspaceError('unavailable', 'A Git repository is required.');
    return writeCommitMessage(repository, ask);
  },
  async 'git.action'(folder, action, context) {
    const selected = action.repository === undefined ? undefined : await resolveSelectedRepository(folder, action.repository);
    const repository = selected ?? await findRepository(folder);
    if (!repository) throw workspaceError('unavailable', 'A Git repository is required.');
    const writes = writesFor(repository.runtime);
    const commonDir = selected?.commonDir ?? await gitLine(repository, ['rev-parse', '--path-format=absolute', '--git-common-dir']);
    const paths = runtimePath(repository.root);
    const key = paths.sep === '\\' ? paths.normalize(commonDir.replace(/\r$/, '')).toLowerCase() : paths.normalize(commonDir);
    const previous = writes.get(key);
    const pending = (previous ?? Promise.resolve()).catch(() => {}).then(async () => {
      if (previous && selected && action.repository !== undefined) {
        const current = await resolveSelectedRepository(folder, action.repository);
        if (current.identity !== selected.identity || paths.relative(commonDir, current.commonDir)) {
          throw workspaceError('stale_request', 'The Git repository changed before the action could run.');
        }
      }
      await runAction(repository, action, context);
    });
    writes.set(key, pending);
    try { await pending; } finally { if (writes.get(key) === pending) writes.delete(key); }
    return null;
  },
};

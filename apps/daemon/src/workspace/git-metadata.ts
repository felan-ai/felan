import type { PublishedGit } from '@felan-ai/session-protocol';
import { redact } from '../logger.js';
import { workspaceError } from './errors.js';
import type { WorkspaceFolder } from './paths.js';

export function publishedGitBranch(branch?: string): string | undefined {
  if (branch && !branch.startsWith('/') && !/[:\\\x00-\x20\x7f]/.test(branch) && Buffer.byteLength(branch) <= 1024 && redact(branch) === branch) {
    return branch;
  }
}

async function mayHaveHostRepository(folder: WorkspaceFolder): Promise<boolean> {
  const { runtime, processes } = folder;
  if (runtime.kind !== 'host' || !runtime.files || (runtime.getEnvironmentVariable?.('GIT_DIR') ?? process.env.GIT_DIR)) return true;
  const { runtimePath, hasCode } = await import('./paths.js');
  const paths = runtimePath(folder.root);
  for (let directory = folder.root; ; directory = paths.dirname(directory)) {
    processes?.signal.throwIfAborted();
    try { await runtime.files.inspect(paths.join(directory, '.git')); return true; }
    catch (error) { if (!hasCode(error, 'ENOENT', 'ENOTDIR')) return true; }
    if (paths.dirname(directory) === directory) return false;
  }
}

export async function readPublishedGit(folder: WorkspaceFolder): Promise<PublishedGit> {
  if (!await mayHaveHostRepository(folder)) return { repository: false };
  const [{ findRepositoryGitDirs, gitOutput, optionalGitLine }, { runtimePath }] = await Promise.all([
    import('./git-process.js'), import('./paths.js'),
  ]);
  const dirs = await findRepositoryGitDirs(folder);
  if (!dirs) return { repository: false };
  const { repository, gitDir, commonDir } = dirs;
  const branchRef = await optionalGitLine(repository, ['symbolic-ref', '--quiet', 'HEAD']);
  const paths = runtimePath(repository.root);
  if (!paths.isAbsolute(gitDir) || !paths.isAbsolute(commonDir)) throw workspaceError('unavailable', 'Git metadata paths are unavailable.');
  const branch = branchRef?.startsWith('refs/heads/') ? branchRef.slice('refs/heads/'.length) : undefined;
  const name = publishedGitBranch(branch);
  const git: PublishedGit = { repository: true, worktree: paths.relative(gitDir, commonDir) !== '', ...(name ? { branch: name } : {}) };
  if (branch) {
    const { stdout } = await gitOutput(repository, ['rev-list', '--left-right', '--count', 'HEAD...@{upstream}', '--'], { acceptCode: 128 });
    const counts = /^(\d+)\s+(\d+)\s*$/.exec(stdout);
    if (counts) {
      const ahead = Number(counts[1]); const behind = Number(counts[2]);
      if (Number.isSafeInteger(ahead) && Number.isSafeInteger(behind)) { git.ahead = ahead; git.behind = behind; }
    }
  }
  return git;
}

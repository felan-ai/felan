import { posix } from 'node:path';
import type { WorkspaceDirectoryEntry } from '@felan-ai/session-protocol';
import { gitSearchPaths } from './git.js';
import { inspectPaths, isGitMetadataPath, isWorkspacePath, runtimePath, type WorkspaceFolder } from './paths.js';

const maxResults = 50;
const maxWalkEntries = 20_000;

export async function findFiles(folder: WorkspaceFolder, query: string): Promise<WorkspaceDirectoryEntry[]> {
  const { root, runtime } = folder;
  if (isGitMetadataPath(root, '.')) return [];
  const gitPaths = await gitSearchPaths(folder);
  const paths = gitPaths ?? (await runtime.listFiles(root, {
    recursive: true, maxDepth: 32, limit: maxWalkEntries,
    ignore: ['**/.*', '**/node_modules'],
  })).map(path => runtimePath(root).sep === '\\' ? path.replaceAll('\\', '/') : path);
  const needle = query.trim().toLowerCase();
  const results = [...new Set(paths)].flatMap(path => {
    if (!isWorkspacePath(path)) return [];
    if (!gitPaths && path.split('/').some(part => part.startsWith('.') || part === 'node_modules')) return [];
    const name = posix.basename(path);
    const lower = name.toLowerCase();
    const rank = lower.startsWith(needle) ? 0 : lower.includes(needle) ? 1 : path.toLowerCase().includes(needle) ? 2 : -1;
    return rank === -1 ? [] : [{ name, path, rank }];
  });
  results.sort((a, b) => a.rank - b.rank || a.name.localeCompare(b.name) || a.path.localeCompare(b.path));
  const kept: WorkspaceDirectoryEntry[] = [];
  for (let offset = 0; offset < results.length && kept.length < maxResults; offset += maxResults) {
    const candidates = results.slice(offset, offset + maxResults);
    const resolved = await inspectPaths(folder, candidates.map(entry => entry.path));
    for (const [index, { name, path }] of candidates.entries()) {
      if (resolved[index]?.kind === 'file') kept.push({ name, path, type: 'file' });
      if (kept.length === maxResults) return kept;
    }
  }
  return kept;
}

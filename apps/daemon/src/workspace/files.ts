import { posix } from 'node:path';
import { WORKSPACE_LIMITS, type WorkspaceDirectoryEntry, type WorkspaceParams, type WorkspaceResult } from '@felan-ai/session-protocol';
import { MISSING_FILE, readWorkingFile } from './file-text.js';
import { findFiles } from './file-search.js';
import { listIgnoreCommand } from './git-process.js';
import { ignoredEntries } from './git.js';
import { folderMissing, hasCode, inspectPaths, isWorkspacePath, listRuntimeDirectory, resolveInside, type WorkspaceFolder } from './paths.js';

const hidden = new Set(['.git', '.svn', '.hg', '.ds_store', 'thumbs.db']);
const ignore = [...hidden, '.DS_Store', 'Thumbs.db'];
const collator = new Intl.Collator(undefined, { sensitivity: 'accent' });

function fitEntries<T>(entries: T[]): T[] {
  let bytes = 2;
  const end = entries.findIndex(entry => {
    bytes += Buffer.byteLength(JSON.stringify(entry)) + 1;
    return bytes > WORKSPACE_LIMITS.frameBytes - 1024;
  });
  return end === -1 ? entries : entries.slice(0, end);
}

async function list(folder: WorkspaceFolder | undefined, { path }: WorkspaceParams<'files.list'>): Promise<WorkspaceResult<'files.list'>> {
  if (!folder) return folderMissing;
  if (folder.runtime.kind !== 'host') {
    const result = await listRuntimeDirectory(folder, path, [...hidden], listIgnoreCommand(folder.runtime));
    if (result.available) sortEntries(result.entries);
    return result;
  }
  const target = await resolveInside(folder, path);
  const entries: WorkspaceDirectoryEntry[] = [];
  if (target.kind !== 'directory') return { available: true, entries };
  const names = await folder.runtime.listFiles(target.absolute, {
    includeDirectories: true, includeOther: true, ignore, limit: WORKSPACE_LIMITS.directoryEntries,
  }).catch((error: unknown) => {
    if (!hasCode(error, 'ENOENT', 'ENOTDIR')) throw error;
    return [];
  });
  const paths = names.slice(0, WORKSPACE_LIMITS.directoryEntries).filter(name =>
    isWorkspacePath(name) && !name.includes('/') && name !== '.' && !hidden.has(name.toLowerCase()),
  ).map(name => ({ name, path: posix.join(path, name) })).filter(entry => isWorkspacePath(entry.path));
  const resolved = await inspectPaths(folder, paths.map(entry => entry.path));
  const kept = paths.flatMap((entry, index) => {
    const type = resolved[index]?.kind;
    return type === 'file' || type === 'directory' ? [{ ...entry, type }] : [];
  });
  const ignored = await ignoredEntries(folder, kept.map(entry => entry.path));
  for (const entry of kept) entries.push({ ...entry, ...(ignored.has(entry.path) ? { ignored: true as const } : {}) });
  sortEntries(entries);
  return { available: true, entries: fitEntries(entries) };
}

function sortEntries(entries: WorkspaceDirectoryEntry[]): void {
  entries.sort((a, b) => {
    if (a.type !== b.type) return a.type === 'directory' ? -1 : 1;
    return collator.compare(a.name, b.name) || (a.name < b.name ? -1 : a.name === b.name ? 0 : 1);
  });
}

export const filesHandlers = {
  'files.list': list,
  'files.read': (folder: WorkspaceFolder | undefined, { path }: WorkspaceParams<'files.read'>) =>
    folder ? readWorkingFile(folder, path) : MISSING_FILE,
  'files.find': (folder: WorkspaceFolder | undefined, { query }: WorkspaceParams<'files.find'>) =>
    folder ? findFiles(folder, query) : [],
  'files.resolve': async (folder: WorkspaceFolder | undefined, { paths }: WorkspaceParams<'files.resolve'>): Promise<WorkspaceResult<'files.resolve'>> => {
    if (!folder) return [];
    const resolved = await inspectPaths(folder, paths);
    return fitEntries(paths.flatMap((input, index) => {
      const kind = resolved[index]?.kind;
      return kind === 'file' || kind === 'directory' ? [{ input, path: posix.normalize(input), kind }] : [];
    }));
  },
};

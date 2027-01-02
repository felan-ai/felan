import { posix, win32 } from 'node:path';
import type { AgentRuntime } from '@felan-ai/agent-core';
import { LIMITS, parseSchema, parseWorkspaceResult, ProtocolValidationError, WORKSPACE_LIMITS, WorkspacePathSchema } from '@felan-ai/session-protocol';
import { WorkspaceError, workspaceError } from './errors.js';
import type { WorkspaceProcessScope } from './process-scope.js';

export interface WorkspaceFolder { runtime: AgentRuntime; root: string; processes?: WorkspaceProcessScope; reused?: true; invalidate?(): void }
export interface WorkspaceTarget { runtime: AgentRuntime; folder: string; processes?: WorkspaceProcessScope }
export type WorkspacePath = { absolute: string } & (
  { kind: 'file'; size: number; identity: string } | { kind: 'directory' } | { kind: 'missing' } | { kind: 'outside' }
);

export const folderMissing = { available: false, reason: 'folder-missing' } as const;

export class WorkspaceFolderMissing extends WorkspaceError {
  constructor() { super('unavailable', 'The workspace folder is missing.'); }
}

export function hasCode(error: unknown, ...codes: string[]): boolean {
  return error instanceof Error && 'code' in error && typeof error.code === 'string' && codes.includes(error.code);
}

export function runtimePath(root: string) {
  return /^[a-z]:[/\\]|^\\\\/i.test(root) ? win32 : posix;
}

function hasGitMetadataSegment(segments: string[], windows: boolean): boolean {
  return segments.some(segment => {
    const name = segment.replace(/[\u200c-\u200f\u202a-\u202e\u206a-\u206f\ufeff]/g, '');
    return /^\.git$/i.test(name) || windows && /^(?:\.?git~[1-9]|\.git)(?:[. ]*|:.*)$/i.test(name);
  });
}

export function isGitMetadataPath(root: string, path: string): boolean {
  const paths = runtimePath(root);
  return hasGitMetadataSegment(paths.resolve(root, path).split(paths.sep), paths === win32);
}

export function isWorkspacePath(path: string): boolean {
  try { parseSchema(WorkspacePathSchema, path); return true; }
  catch { return false; }
}

// The base runtime has no metadata operation. Run this fixed helper in its path namespace, never on daemon paths.
const metadataProgram = String.raw`
const fs = require('fs');
const p = require('path');
const [operation, folder, json] = process.argv.slice(1);
const missing = error => ['ENOENT', 'ENOTDIR', 'ENAMETOOLONG'].includes(error.code);
const lstat = path => {
  try { return fs.lstatSync(path); } catch (error) { if (!missing(error)) throw error; }
};
const real = path => {
  try { return fs.realpathSync.native(path); }
  catch (error) { if (!missing(error) && error.code !== 'ELOOP') throw error; }
};
const root = real(folder);
function inside(path) {
  const rel = p.relative(root, path);
  return rel !== '..' && !rel.startsWith('..' + p.sep) && !p.isAbsolute(rel);
}
function inspect(input) {
  if (process.platform === 'win32' && input.split('/').some(part => part !== '.' && (
    /[:<>"|?*]|[ .]$/.test(part) || /^(?:CON|PRN|AUX|NUL|COM[1-9¹²³]|LPT[1-9¹²³])(?:\.|$)/i.test(part)
  ))) return { kind: 'outside', absolute: root };
  const target = p.resolve(root, input);
  if (!inside(target)) return { kind: 'outside', absolute: target };
  for (let ancestor = target; ; ancestor = p.dirname(ancestor)) {
    const absolute = real(ancestor);
    if (absolute) {
      if (!inside(absolute)) return { kind: 'outside', absolute };
      if (ancestor !== target) return { kind: 'missing', absolute: p.resolve(absolute, p.relative(ancestor, target)) };
      const info = lstat(absolute);
      if (info?.isFile()) return { kind: 'file', absolute, size: info.size,
        identity: JSON.stringify([info.dev, info.ino, info.size, info.mtimeMs, info.ctimeMs]) };
      return { kind: info?.isDirectory() ? 'directory' : 'missing', absolute };
    }
    if (lstat(ancestor)?.isSymbolicLink() || ancestor === root) return { kind: 'outside', absolute: target };
  }
}
const hasGitMetadataSegment = ${hasGitMetadataSegment.toString()};
function isGitMetadata(path) {
  return hasGitMetadataSegment(path.split(p.sep), process.platform === 'win32');
}
function sameRoot(rootInfo) {
  const info = lstat(root);
  const canonical = real(root);
  return info?.isDirectory() && info.dev === rootInfo.dev && info.ino === rootInfo.ino && canonical && !p.relative(root, canonical);
}
function identity(info) {
  return JSON.stringify([info.dev, info.ino]);
}
function list([input, hidden, checkIgnore], rootInfo) {
  const target = inspect(input);
  if (target.kind === 'outside' || isGitMetadata(target.absolute)) return false;
  if (target.kind !== 'directory') return [];
  const limit = ${WORKSPACE_LIMITS.directoryEntries};
  const pathBytes = ${LIMITS.pathBytes};
  const pathPattern = new RegExp(${JSON.stringify(Reflect.get(WorkspacePathSchema, 'pattern'))});
  const names = [];
  let dir;
  try { dir = fs.opendirSync(target.absolute); }
  catch (error) { if (missing(error)) return []; throw error; }
  try {
    for (let entry; (entry = dir.readSync()); ) {
      const { name } = entry;
      if (pathPattern.test(name) && !hidden.includes(name.toLowerCase())) names.push(name);
      if (names.length === 2 * limit) { names.sort(); names.length = limit; }
    }
  } finally { dir.closeSync(); }
  const results = [];
  let bytes = 2;
  for (const name of names.sort().slice(0, limit)) {
    const path = p.posix.join(input, name);
    if (!pathPattern.test(path) || Buffer.byteLength(path) > pathBytes) continue;
    const item = inspect(path);
    if ((item.kind !== 'file' && item.kind !== 'directory') || isGitMetadata(item.absolute)) continue;
    const entry = { name, path, type: item.kind };
    bytes += Buffer.byteLength(JSON.stringify(entry)) + 17;
    if (bytes > ${WORKSPACE_LIMITS.frameBytes - 1024}) break;
    results.push(entry);
  }
  if (!sameRoot(rootInfo)) return null;
  if (!results.length || !checkIgnore || checkIgnore.overrides.some(key => process.env[key])) return results;
  const { spawnSync } = require('node:child_process');
  const ignored = spawnSync('git', checkIgnore.args, { cwd: root, env: { ...process.env, ...checkIgnore.env },
    input: results.map(entry => './' + entry.path).join('\0') + '\0', encoding: 'utf8',
    maxBuffer: ${WORKSPACE_LIMITS.gitOutputBytes}, timeout: 8_000, windowsHide: true });
  if (!sameRoot(rootInfo)) return null;
  if (ignored.status === 0 || ignored.status === 1) {
    const paths = new Set(ignored.stdout.split('\0').map(path => path.replace(/^\.\//, '')));
    for (const entry of results) if (paths.has(entry.path)) entry.ignored = true;
  }
  return results;
}
const gitProbeBudget = 8_000;
class GitProbeError extends Error {
  constructor({ status, signal, error, stderr, stdout }) {
    super();
    this.gitError = { code: status ?? 1, killed: !!signal || error?.code === 'ETIMEDOUT',
      diagnostics: stderr?.trim() ? stderr : stdout || error?.message || '' };
  }
}
function worktreeMarker(path) {
  const info = lstat(path);
  if (info?.isDirectory() || info?.isFile()) return info;
}
function worktree(name, policy, deadline) {
  const candidate = inspect(name);
  if (candidate.kind !== 'directory' || p.relative(p.join(root, name), candidate.absolute) || isGitMetadata(candidate.absolute)) return;
  const marker = p.join(candidate.absolute, '.git');
  const markerInfo = worktreeMarker(marker);
  if (!markerInfo) return;
  const worktreeInfo = lstat(candidate.absolute);
  if (!worktreeInfo?.isDirectory()) return;
  const { spawnSync } = require('node:child_process');
  const env = { ...process.env, ...policy.env };
  const line = output => output.replace(process.platform === 'win32' ? /\r?\n$/ : /\n$/, '');
  const revParse = (...flags) => {
    const timeout = deadline === undefined ? gitProbeBudget : Math.floor(deadline - performance.now());
    if (timeout <= 0) return;
    const git = spawnSync('git', [...policy.args, 'rev-parse', '--path-format=absolute', ...flags], {
      cwd: candidate.absolute, env, encoding: 'utf8', maxBuffer: ${3 * LIMITS.pathBytes + 1024}, timeout, killSignal: 'SIGKILL', windowsHide: true,
    });
    if (git.error || git.status !== 0) throw new GitProbeError(git);
    return line(git.stdout);
  };
  const flags = ['--show-toplevel', '--absolute-git-dir', '--git-common-dir'];
  const output = revParse(...flags);
  if (!output) return;
  let paths = output.split(process.platform === 'win32' ? /\r?\n/ : '\n');
  if (paths.length !== flags.length) paths = flags.map(flag => revParse(flag));
  if (!paths.every(path => path && p.isAbsolute(path))) return;
  const [top, gitDirOutput, commonOutput] = paths;
  if (p.relative(candidate.absolute, top)) return;
  const gitDir = real(gitDirOutput);
  const commonDir = real(commonOutput);
  if (!gitDir || !commonDir) return;
  const gitInfo = lstat(gitDir);
  const commonInfo = lstat(commonDir);
  if (!gitInfo?.isDirectory() || !commonInfo?.isDirectory()) return;
  if (markerInfo.isDirectory()) {
    if (p.relative(marker, gitDir) || p.relative(marker, commonDir)) return;
  } else {
    // A linked worktree's private Git directory must point back to this checkout's .git file.
    if (p.relative(p.join(commonDir, 'worktrees'), p.dirname(gitDir))) return;
    const backlink = p.join(gitDir, 'gitdir');
    const backlinkInfo = lstat(backlink);
    if (!backlinkInfo?.isFile() || backlinkInfo.size > ${LIMITS.pathBytes + 1024}) return;
    const linked = line(fs.readFileSync(backlink, 'utf8'));
    if (!linked || p.relative(marker, p.resolve(gitDir, linked))) return;
  }
  const current = lstat(candidate.absolute);
  const canonical = real(candidate.absolute);
  if (!current?.isDirectory() || identity(current) !== identity(worktreeInfo) || !canonical || p.relative(candidate.absolute, canonical)) return;
  return { root: candidate.absolute, commonDir, identity: JSON.stringify([identity(worktreeInfo), identity(gitInfo), identity(commonInfo)]) };
}
function repositories(policy) {
  const limit = ${WORKSPACE_LIMITS.gitRepositories};
  const pathPattern = new RegExp(${JSON.stringify(Reflect.get(WorkspacePathSchema, 'pattern'))});
  const deadline = performance.now() + gitProbeBudget;
  const names = [];
  const dir = fs.opendirSync(root);
  try {
    for (let entry; performance.now() < deadline && (entry = dir.readSync()); ) {
      const { name } = entry;
      if (names.length === limit && name >= names.at(-1)) continue;
      if (!entry.isDirectory() || !pathPattern.test(name) || Buffer.byteLength(name) > ${LIMITS.pathBytes} || isGitMetadata(name)) continue;
      try { if (!worktreeMarker(p.join(root, name, '.git'))) continue; }
      catch { continue; }
      names.push(name);
      names.sort();
      if (names.length > limit) names.pop();
    }
  } finally { dir.closeSync(); }
  const results = [];
  for (const name of names) {
    if (performance.now() >= deadline) break;
    try { if (worktree(name, policy, deadline) && performance.now() <= deadline) results.push({ path: name, name }); }
    catch { continue; }
  }
  return results;
}
function repositoryMetadata({ policy, name }, rootInfo) {
  if (policy.overrides.some(key => process.env[key])) return false;
  let result;
  try { result = name === undefined ? repositories(policy) : worktree(name, policy) ?? { invalid: true }; }
  catch (error) {
    if (!(error instanceof GitProbeError)) throw error;
    result = { gitError: error.gitError };
  }
  return sameRoot(rootInfo) ? result : null;
}
function unlink([input, expected]) {
  const target = inspect(input);
  if (target.kind === 'missing' && expected === undefined) return true;
  if (target.kind !== 'file' || p.relative(p.resolve(root, input), target.absolute) ||
    expected !== undefined && target.identity !== expected) return false;
  fs.unlinkSync(target.absolute);
  return true;
}
function fingerprint() {
  const hash = require('crypto').createHash('sha256');
  let remaining = 1024;
  function visit(path, level) {
    if (remaining-- <= 0) return;
    const info = lstat(path);
    if (!info) return;
    hash.update(JSON.stringify([path, info.dev, info.ino, info.size, info.mtimeMs, info.ctimeMs]));
    if (!info.isDirectory() || level > 8) return;
    if (p.basename(path) === '.git' && path !== root) {
      for (const name of ['HEAD', 'index']) visit(p.join(path, name), level + 1);
      return;
    }
    if (path === root) visit(p.join(root, '.git'), level + 1);
    let dir;
    try { dir = fs.opendirSync(path); }
    catch (error) { if (!missing(error) && error.code !== 'EACCES' && error.code !== 'EPERM') throw error; return; }
    try {
      for (let entry; remaining > 0 && (entry = dir.readSync()); ) {
        if (entry.name !== 'node_modules' && (path !== root || entry.name !== '.git')) visit(p.join(path, entry.name), level + 1);
      }
    } finally { dir.closeSync(); }
  }
  visit(root, 0);
  return hash.digest('hex');
}
async function readPaths() {
  if (json !== undefined) return JSON.parse(json);
  process.stdin.setEncoding('utf8');
  let input = '';
  for await (const chunk of process.stdin) input += chunk;
  return JSON.parse(input);
}
async function main() {
  const paths = operation === 'paths' ? await readPaths() : undefined;
  const info = root && lstat(root);
  const result = !info || !info.isDirectory() ? null : operation === 'root' ? root :
    operation === 'fingerprint' ? fingerprint() : p.relative(folder, root) ? null :
    operation === 'unlink' ? unlink(JSON.parse(json)) : operation === 'list' ? list(JSON.parse(json), info) :
    operation === 'repositories' ? repositoryMetadata(JSON.parse(json), info) : paths.map(inspect);
  process.stdout.write(JSON.stringify(result));
}
void main();`;

async function metadata(target: WorkspaceTarget, operation: 'root' | 'paths' | 'fingerprint' | 'unlink' | 'list' | 'repositories', input?: unknown): Promise<unknown> {
  const { runtime, folder, processes } = target;
  processes?.signal.throwIfAborted();
  const json = input === undefined ? undefined : JSON.stringify(input);
  const piped = runtime.kind === 'host' && operation === 'paths' && json !== undefined;
  const args = ['-e', metadataProgram, '--', operation, folder, ...(json !== undefined && !piped ? [json] : [])];
  const command = runtime.kind === 'host' ? process.execPath : 'node';
  const options = { cwd: runtime.cwd, timeout: 10_000, maxOutputBytes: operation === 'list' || operation === 'repositories' ? WORKSPACE_LIMITS.frameBytes : piped ? 8 * 1024 * 1024 : 512 * 1024,
    ...(piped ? { stdin: Buffer.from(json) } : {}) };
  const result = await (processes ? processes.exec(runtime, command, args, options) : runtime.exec(command, args, options));
  if (result.code !== 0 || result.killed || result.truncated) throw workspaceError('unavailable', 'Workspace metadata is unavailable.');
  try { return JSON.parse(result.stdout) as unknown; }
  catch { throw workspaceError('unavailable', 'Workspace metadata is unavailable.'); }
}

export async function openFolder(target: WorkspaceTarget): Promise<WorkspaceFolder | undefined> {
  const { runtime, folder, processes } = target;
  processes?.signal.throwIfAborted();
  if (runtime.kind === 'host' && runtime.files) {
    try {
      const root = await runtime.files.canonicalPath(folder);
      processes?.signal.throwIfAborted();
      if ((await runtime.files.inspect(root)).kind === 'directory') return { runtime, root, ...(processes ? { processes } : {}) };
      return;
    } catch (error) {
      if (hasCode(error, 'ENOENT', 'ENOTDIR', 'ELOOP')) return;
      throw error;
    }
  }
  const root = await metadata(target, 'root');
  if (root === null) return;
  if (typeof root !== 'string' || !runtimePath(root).isAbsolute(root)) throw workspaceError('unavailable', 'Workspace metadata is unavailable.');
  return { runtime, root, ...(processes ? { processes } : {}) };
}

interface GitReadPolicy {
  args: string[]; env: Readonly<Record<string, string>>; overrides: string[];
}

export async function listRuntimeDirectory(folder: WorkspaceFolder, path: string, hidden: string[], checkIgnore?: GitReadPolicy) {
  parseSchema(WorkspacePathSchema, path);
  if (isGitMetadataPath(folder.root, path)) throw new ProtocolValidationError('invalid_request', 'Path must stay inside the workspace folder.');
  const entries = await metadata({ ...folder, folder: folder.root }, 'list', [path, hidden, checkIgnore]);
  if (entries === false) throw new ProtocolValidationError('invalid_request', 'Path must stay inside the workspace folder.');
  if (entries === null) throw new WorkspaceFolderMissing();
  return parseWorkspaceResult('files.list', { available: true, entries });
}

export async function inspectRuntimeRepositories(folder: WorkspaceFolder, policy: GitReadPolicy, name?: string) {
  return metadata({ ...folder, folder: folder.root }, 'repositories', { policy, name });
}

export async function folderFingerprint(target: WorkspaceTarget): Promise<string | null> {
  const result = await metadata(target, 'fingerprint');
  if (result === null || typeof result === 'string' && /^[a-f0-9]{64}$/.test(result)) return result;
  throw workspaceError('unavailable', 'Workspace metadata is unavailable.');
}

export async function removeWorkspaceFile(folder: WorkspaceFolder, path: string, expected?: string): Promise<void> {
  parseSchema(WorkspacePathSchema, path);
  const args = expected === undefined ? [path] : [path, expected];
  const removed = await metadata({ ...folder, folder: folder.root }, 'unlink', args);
  if (removed !== true) throw workspaceError('stale_request', 'The file changed before it could be removed.');
}

function pathInfo(value: unknown): value is WorkspacePath {
  if (!value || typeof value !== 'object' || !('kind' in value) || !('absolute' in value) || typeof value.absolute !== 'string') return false;
  if (value.kind === 'file') {
    return 'size' in value && typeof value.size === 'number' && value.size >= 0 && Number.isSafeInteger(value.size) &&
      'identity' in value && typeof value.identity === 'string';
  }
  return value.kind === 'directory' || value.kind === 'missing' || value.kind === 'outside';
}

export async function inspectPaths(folder: WorkspaceFolder, paths: readonly string[], { allowGitMetadata = false } = {}): Promise<WorkspacePath[]> {
  const results: WorkspacePath[] = [];
  const excluded = new Set<number>();
  const host = folder.runtime.kind === 'host';
  const batchBytes = host ? 1024 * 1024 : 12_000;
  const rootBytes = host ? Buffer.byteLength(JSON.stringify(folder.root)) : 0;
  let batch: string[] = [];
  let bytes = 0;
  async function flush() {
    if (!batch.length) return;
    const value = await metadata({ ...folder, folder: folder.root }, 'paths', batch);
    if (!Array.isArray(value) || value.length !== batch.length || !value.every(pathInfo)) {
      if (value === null) throw new WorkspaceFolderMissing();
      throw workspaceError('unavailable', 'Workspace metadata is unavailable.');
    }
    const paths = runtimePath(folder.root);
    for (const entry of value) {
      const relative = paths.relative(folder.root, entry.absolute);
      if (entry.kind !== 'outside' && (!paths.isAbsolute(entry.absolute) || paths.isAbsolute(relative) ||
        relative === '..' || relative.startsWith(`..${paths.sep}`))) {
        throw new ProtocolValidationError('invalid_request', 'Path must stay inside the workspace folder.');
      }
      results.push(!allowGitMetadata && isGitMetadataPath(folder.root, entry.absolute) ? { kind: 'outside', absolute: folder.root } : entry);
    }
    batch = []; bytes = 0;
  }
  for (const [index, path] of paths.entries()) {
    parseSchema(WorkspacePathSchema, path);
    if (!allowGitMetadata && isGitMetadataPath(folder.root, path)) {
      excluded.add(index);
      continue;
    }
    const size = Buffer.byteLength(JSON.stringify(path)) + rootBytes + 1;
    if (bytes + size > batchBytes) await flush();
    batch.push(path); bytes += size;
  }
  await flush();
  if (!excluded.size) return results;
  let index = 0;
  return paths.map((_, i) => excluded.has(i) ? { kind: 'outside', absolute: folder.root } : results[index++]!);
}

export async function resolveInside(folder: WorkspaceFolder, path: string, options?: { allowGitMetadata?: boolean }): Promise<Exclude<WorkspacePath, { kind: 'outside' }>> {
  const [target] = await inspectPaths(folder, [path], options);
  if (!target || target.kind === 'outside') throw new ProtocolValidationError('invalid_request', 'Path must stay inside the workspace folder.');
  return target;
}

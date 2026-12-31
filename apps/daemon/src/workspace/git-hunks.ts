import { createHash } from 'node:crypto';
import { WORKSPACE_LIMITS, type WorkspaceGitAction, type WorkspaceFileText, type WorkspaceResult } from '@felan-ai/session-protocol';
import { workspaceError } from './errors.js';
import { decodeFile, MISSING_FILE, readWorkingFile } from './file-text.js';
import { git, gitLine, gitTarget, OBJECT_ID, optionalGitLine, withGitInput } from './git-process.js';
import { removeWorkspaceFile, type WorkspaceFolder } from './paths.js';

export type HunkAction = Extract<WorkspaceGitAction, { hunk: unknown }>;
export type FileDiff = WorkspaceResult<'git.diff'>;
export type HunkPreview = { fingerprint: string; headPath?: string };
const changed = 'The file changed since the diff was loaded. Reload it and try again.';

export function diffFingerprint({ original, modified }: FileDiff): string {
  const contents = (file: WorkspaceFileText) => file.kind === 'text' ? [file.kind, file.content] : file;
  return createHash('sha256').update(JSON.stringify([contents(original), contents(modified)])).digest('hex');
}

export async function readGitFile(repository: WorkspaceFolder, spec: string, path: string): Promise<WorkspaceFileText> {
  const oid = await optionalGitLine(repository, ['rev-parse', '--verify', '--quiet', '--end-of-options', spec]);
  if (!oid || !OBJECT_ID.test(oid)) return MISSING_FILE;
  if (await gitLine(repository, ['cat-file', '-t', oid]) !== 'blob') return MISSING_FILE;
  const size = Number(await gitLine(repository, ['cat-file', '-s', oid]));
  if (!Number.isSafeInteger(size) || size < 0) throw workspaceError('unavailable', 'Git returned an invalid object size.');
  if (size > WORKSPACE_LIMITS.fileBytes) return { kind: 'too-large', size };

  const bytes = Buffer.from(await git(repository, ['cat-file', 'blob', oid], { maxOutputBytes: size * 3 + 1 }));
  // Runtime exec decodes UTF-8 before returning stdout. Check the object ID so invalid byte sequences cannot look like text.
  const actual = createHash(oid.length === 40 ? 'sha1' : 'sha256').update(`blob ${size}\0`).update(bytes).digest('hex');
  return actual === oid ? decodeFile(bytes, path) : { kind: 'binary' };
}

function lines(file: WorkspaceFileText): string[] {
  if (file.kind === 'missing') return [];
  if (file.kind !== 'text') throw workspaceError('invalid_request', 'Hunks are only available for text files within the diff size limit.');
  return file.content.match(/[^\n]*\n|[^\n]+$/g) ?? [];
}

function lineText(line: string | undefined) {
  return line?.replace(/\r?\n$/, '');
}

function lineEnding(lines: string[]) {
  let ending: string | undefined;
  for (const line of lines) {
    if (!line.endsWith('\n')) continue;
    const next = line.endsWith('\r\n') ? '\r\n' : '\n';
    if (ending && next !== ending) return;
    ending = next;
  }
  return ending;
}

function applyHunk(diff: FileDiff, hunk: HunkAction['hunk'], reverse: boolean): string {
  const original = lines(diff.original);
  const modified = lines(diff.modified);
  const a = hunk.originalStart - (hunk.originalLines ? 1 : 0);
  const b = hunk.modifiedStart - (hunk.modifiedLines ? 1 : 0);
  const aEnd = a + hunk.originalLines;
  const bEnd = b + hunk.modifiedLines;
  if (a < 0 || b < 0 || aEnd > original.length || bEnd > modified.length
    || lineText(original[a - 1]) !== lineText(modified[b - 1]) || lineText(original[aEnd]) !== lineText(modified[bEnd])) {
    throw workspaceError('stale_request', changed);
  }
  if (original.slice(a, aEnd).join('') === modified.slice(b, bEnd).join('')) throw workspaceError('stale_request', changed);

  const [target, start, end, source, from, to] = reverse
    ? [modified, b, bEnd, original, a, aEnd] as const
    : [original, a, aEnd, modified, b, bEnd] as const;
  const ending = lineEnding(target);
  const incoming = lineEnding(source);
  const prefix = target.slice(0, start);
  const replacement = source.slice(from, to).map(line => ending && incoming && ending !== incoming ? line.replace(/\r?\n$/, ending) : line);
  const suffix = target.slice(end);
  const previous = prefix.at(-1);
  if (previous !== undefined) {
    // An insertion or deletion at EOF can change the preceding line's terminator.
    if (!previous.endsWith('\n') && (replacement.length || suffix.length)) prefix[prefix.length - 1] = previous + (ending ?? incoming ?? '\n');
    else if (!replacement.length && !suffix.length && !source[from - 1]?.endsWith('\n')) prefix[prefix.length - 1] = previous.replace(/\r?\n$/, '');
  }
  return [...prefix, ...replacement, ...suffix].join('');
}

function regularMode(mode: string | undefined) {
  if (mode && mode !== '100644' && mode !== '100755') throw workspaceError('invalid_request', 'Hunks are only available for regular files.');
  return mode || undefined;
}

async function untrackedFileMode(repository: WorkspaceFolder, path: string) {
  const summary = await git(repository, ['diff', '--no-index', '--summary', '--no-ext-diff', '--no-textconv', '--', '/dev/null', `./${path}`], { acceptCode: 1 });
  const mode = regularMode(/^ create mode (\d{6}) /m.exec(summary)?.[1]);
  if (!mode) throw workspaceError('stale_request', changed);
  return mode;
}

export async function runHunk(repository: WorkspaceFolder, action: HunkAction, preview: HunkPreview | undefined): Promise<void> {
  const { path } = action;
  const target = await gitTarget(repository, path, true);
  const headPath = preview?.headPath ?? path;
  const readStage = () => git(repository, ['ls-files', '--stage', '-z', '--', path]);
  const stage = await readStage();
  const entries = stage.split('\0').filter(Boolean);
  const [indexMode, oid, stageNumber] = entries[0]?.split('\t', 1)[0]?.split(' ') ?? [];
  if (entries.length > 1 || (stageNumber && stageNumber !== '0')) throw workspaceError('invalid_request', 'Resolve the file conflict before changing its hunks.');
  regularMode(indexMode);
  if (target.kind !== 'missing' && repository.runtime.files && (await repository.runtime.files.inspect(target.absolute)).kind !== 'file') {
    throw workspaceError('invalid_request', 'Hunks are only available for regular files.');
  }
  const unstage = action.type === 'unstage-hunk';
  const readWorking = () => readWorkingFile(repository, path);
  const readHead = () => readGitFile(repository, `HEAD:${headPath}`, headPath);
  const index = oid ? await readGitFile(repository, oid, path) : MISSING_FILE;
  const diff = unstage ? { original: await readHead(), modified: index } : { original: index, modified: await readWorking() };
  const bytes = Buffer.from(applyHunk(diff, action.hunk, action.type !== 'stage-hunk'));
  if (bytes.length > WORKSPACE_LIMITS.fileBytes) throw workspaceError('request_capacity', 'The resulting file exceeds the diff size limit.');
  const fingerprint = preview?.fingerprint;
  if (fingerprint !== diffFingerprint(diff)) throw workspaceError('stale_request', changed);

  const verify = async () => {
    if (await readStage() !== stage) throw workspaceError('stale_request', changed);
    if ((await gitTarget(repository, path, true)).absolute !== target.absolute) throw workspaceError('stale_request', changed);
    const current = unstage ? { original: await readHead(), modified: index } : { original: index, modified: await readWorking() };
    if (diffFingerprint(current) !== fingerprint) throw workspaceError('stale_request', changed);
  };

  const write = { write: true };
  if (action.type === 'discard-hunk') {
    await verify();
    if (!oid && !bytes.length) await removeWorkspaceFile(repository, path, target.kind === 'file' ? target.identity : undefined);
    else if (target.kind === 'missing') await git(repository, ['restore', '--worktree', '--', path], write);
    else await repository.runtime.writeFile(target.absolute, bytes, { noFollow: true });
    return;
  }

  const source = unstage ? diff.original : diff.modified;
  if (!bytes.length && source.kind === 'missing') {
    await verify();
    if (oid) await git(repository, ['update-index', '--force-remove', '--', path], write);
    return;
  }
  const mode = indexMode ?? (unstage
    ? regularMode((await git(repository, ['ls-tree', '-z', 'HEAD', '--', headPath])).split(' ', 1)[0]) : undefined)
    ?? await untrackedFileMode(repository, path);
  await withGitInput(repository, bytes, async input => {
    const newOid = (await git(repository, ['hash-object', '-w', '--no-filters', '--', input], write)).trim();
    if (!OBJECT_ID.test(newOid)) throw workspaceError('unavailable', 'Git did not write the replacement object.');
    await verify();
    await git(repository, ['update-index', '--add', '--cacheinfo', `${mode},${newOid},${path}`], write);
  });
}

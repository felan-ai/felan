import { isUtf8 } from 'node:buffer';
import { basename, extname } from 'node:path';
import { WORKSPACE_LIMITS, type WorkspaceFileText } from '@felan-ai/session-protocol';
import { hasCode, resolveInside, runtimePath, type WorkspaceFolder } from './paths.js';

export const MISSING_FILE = { kind: 'missing' } as const;
const languages = new Map(Object.entries({
  ts: 'typescript', tsx: 'typescript', js: 'javascript', jsx: 'javascript', json: 'json', md: 'markdown',
  css: 'css', scss: 'scss', html: 'html', py: 'python', go: 'go', rs: 'rust', java: 'java', kt: 'kotlin',
  swift: 'swift', c: 'c', cpp: 'cpp', cs: 'csharp', rb: 'ruby', php: 'php', sh: 'shell', yaml: 'yaml',
  yml: 'yaml', toml: 'ini', sql: 'sql', xml: 'xml', dockerfile: 'dockerfile',
}));

export function decodeFile(bytes: Uint8Array, path: string): WorkspaceFileText {
  if (bytes.length > WORKSPACE_LIMITS.fileBytes) return { kind: 'too-large', size: bytes.length };
  if (bytes.includes(0) || !isUtf8(bytes)) return { kind: 'binary' };
  const name = basename(path).toLowerCase();
  const language = name === 'dockerfile' ? 'dockerfile' : languages.get(extname(name).slice(1)) ?? 'plaintext';
  return { kind: 'text', content: Buffer.from(bytes).toString('utf8'), language };
}

export async function readWorkingFile(folder: WorkspaceFolder, path: string, followLinks = true): Promise<WorkspaceFileText> {
  const resolve = () => resolveInside(folder, path);
  const target = await resolve();
  if (target.kind !== 'file') return MISSING_FILE;
  const paths = runtimePath(folder.root);
  if (!followLinks && paths.relative(paths.resolve(folder.root, path), target.absolute)) return MISSING_FILE;
  const maxBytes = WORKSPACE_LIMITS.fileBytes;
  if (target.size > maxBytes) return { kind: 'too-large', size: target.size };
  try {
    const files = folder.runtime.files;
    const content = files ? (await files.snapshot(target.absolute, maxBytes)).content
      : await folder.runtime.readFile(target.absolute, { maxBytes });
    const current = await resolve();
    if (current.kind !== 'file' || current.absolute !== target.absolute || current.identity !== target.identity || content.length !== target.size) {
      return current.kind === 'file' && current.size > maxBytes ? { kind: 'too-large', size: current.size } : MISSING_FILE;
    }
    return decodeFile(content, path);
  } catch (error) {
    if (hasCode(error, 'ENOENT', 'ENOTDIR', 'ELOOP')) return MISSING_FILE;
    const current = await resolve();
    if (current.kind === 'missing') return MISSING_FILE;
    if (current.kind === 'file' && current.size > maxBytes) return { kind: 'too-large', size: current.size };
    throw error;
  }
}

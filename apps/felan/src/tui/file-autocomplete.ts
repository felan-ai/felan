import { spawn } from 'node:child_process';
import { opendir, stat } from 'node:fs/promises';
import { homedir } from 'node:os';
import { basename, isAbsolute, join, resolve } from 'node:path';
import type { AutocompleteSuggestions } from '@earendil-works/pi-tui';

const MAX_ENTRIES = 10_000;
const MAX_BYTES = 2 * 1024 * 1024;
const TIMEOUT_MS = 1_500;
const separators = /(?:\s|(?=\p{Punctuation})[\p{Script_Extensions=Han}\p{Script_Extensions=Hiragana}\p{Script_Extensions=Katakana}\p{Script_Extensions=Hangul}\p{Script_Extensions=Bopomofo}]|[，．：；！？（）［］｛｝“”‘’…—])/u;

function atPrefix(text: string): string | undefined {
  const boundary = `(?:^|${separators.source}|[='"(\\[{<\x60])`;
  const match = new RegExp(`${boundary}(@"[^"\\r\\n]*|@(?:(?!${separators.source})[^'"=])*)$`, 'u').exec(text);
  return match?.[1];
}

async function gitFiles(cwd: string, signal: AbortSignal): Promise<string[] | null> {
  return new Promise(resolveFiles => {
    if (signal.aborted) { resolveFiles([]); return; }
    const child = spawn('git', ['ls-files', '--cached', '--others', '--exclude-standard', '-z'], {
      cwd, stdio: ['ignore', 'pipe', 'ignore'], windowsHide: true,
    });
    const files: string[] = [];
    let pending = '';
    let bytes = 0;
    let settled = false;
    const finish = (result: string[] | null) => {
      if (settled) return;
      settled = true;
      signal.removeEventListener('abort', onAbort);
      resolveFiles(result);
    };
    const stop = () => { child.kill(); };
    const onAbort = () => { stop(); finish([]); };
    signal.addEventListener('abort', onAbort, { once: true });
    child.stdout.setEncoding('utf8');
    child.stdout.on('data', (chunk: string) => {
      if (settled) return;
      bytes += Buffer.byteLength(chunk);
      if (bytes > MAX_BYTES) { stop(); finish(files); return; }
      pending += chunk;
      let end: number;
      while ((end = pending.indexOf('\0')) !== -1) {
        files.push(pending.slice(0, end));
        pending = pending.slice(end + 1);
        if (files.length >= MAX_ENTRIES) { stop(); finish(files); return; }
      }
    });
    child.on('error', () => finish(null));
    child.on('close', code => finish(code === 0 ? files : null));
  });
}

async function walkFiles(cwd: string, signal: AbortSignal, expiresAt: number): Promise<string[]> {
  const files: string[] = [];
  const pending = [''];
  let visited = 0;
  while (pending.length && !signal.aborted && Date.now() < expiresAt && visited < MAX_ENTRIES) {
    const parent = pending.shift()!;
    try {
      const directory = await opendir(join(cwd, parent));
      for await (const entry of directory) {
        if (signal.aborted || Date.now() >= expiresAt || visited++ >= MAX_ENTRIES) break;
        if (entry.name === '.git' || entry.name === 'node_modules') continue;
        const path = `${parent}${entry.name}`;
        if (entry.isDirectory()) {
          files.push(`${path}/`);
          pending.push(`${path}/`);
        } else if (entry.isFile() || entry.isSymbolicLink()) files.push(path);
      }
    } catch {}
  }
  return files;
}

function score(path: string, query: string): number {
  const name = basename(path.replace(/\/$/u, '')).toLowerCase();
  const lower = query.toLowerCase();
  const value = !query ? 1 : name === lower ? 100 : name.startsWith(lower) ? 80
    : name.includes(lower) ? 50 : path.toLowerCase().includes(lower) ? 30 : 0;
  return value && path.endsWith('/') ? value + 10 : value;
}

export async function fallbackFileSuggestions(text: string, cwd: string, signal: AbortSignal): Promise<AutocompleteSuggestions | null> {
  const prefix = atPrefix(text);
  if (!prefix || signal.aborted) return null;
  const quoted = prefix.startsWith('@"');
  const rawQuery = prefix.slice(quoted ? 2 : 1).replace(/\\/gu, '/');
  const expiresAt = Date.now() + TIMEOUT_MS;
  const deadline = new AbortController();
  const timer = setTimeout(() => deadline.abort(), TIMEOUT_MS);
  const combined = AbortSignal.any([signal, deadline.signal]);
  let onAbort: () => void = () => {};
  const aborted = new Promise<null>(resolveAbort => {
    onAbort = () => resolveAbort(null);
    combined.addEventListener('abort', onAbort, { once: true });
  });
  const search = async (): Promise<AutocompleteSuggestions | null> => {
    let base = cwd;
    let displayBase = '';
    let query = rawQuery;
    const slash = rawQuery.lastIndexOf('/');
    if (slash !== -1) {
      const scope = rawQuery.slice(0, slash + 1);
      const path = scope.startsWith('~/') ? join(homedir(), scope.slice(2))
        : isAbsolute(scope) ? scope : resolve(cwd, scope);
      try {
        if ((await stat(path)).isDirectory()) {
          base = path; displayBase = scope; query = rawQuery.slice(slash + 1);
        }
      } catch {}
    }
    if (combined.aborted || Date.now() >= expiresAt) return null;
    const paths = await gitFiles(base, combined) ?? await walkFiles(base, combined, expiresAt);
    if (combined.aborted || Date.now() >= expiresAt) return null;
    const entries = new Set<string>();
    let entryBytes = 0;
    collect: for (const path of paths) {
      if (path.split('/').includes('.git')) continue;
      let end = path.length;
      while (end > 0) {
        if (Date.now() >= expiresAt) return null;
        const candidate = path.slice(0, end);
        if (!entries.has(candidate)) {
          entryBytes += Buffer.byteLength(candidate);
          if (entryBytes > MAX_BYTES || entries.size >= MAX_ENTRIES) break collect;
          entries.add(candidate);
        }
        end = path.lastIndexOf('/', end - 2) + 1;
      }
    }
    const items = [...entries].map(path => ({ path, score: score(path, query) }))
      .filter(entry => entry.score > 0)
      .sort((a, b) => b.score - a.score || a.path.length - b.path.length || a.path.localeCompare(b.path))
      .slice(0, 20).map(({ path }) => {
        const display = `${displayBase}${path}`;
        return {
          value: quoted || separators.test(display) ? `@"${display}"` : `@${display}`,
          label: `${basename(path.replace(/\/$/u, ''))}${path.endsWith('/') ? '/' : ''}`,
          description: display.replace(/\/$/u, ''),
        };
      });
    return items.length && Date.now() < expiresAt ? { items, prefix } : null;
  };
  try { return await Promise.race([search(), aborted]); }
  finally {
    clearTimeout(timer);
    combined.removeEventListener('abort', onAbort);
  }
}

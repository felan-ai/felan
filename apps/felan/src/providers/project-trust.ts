import { execFile } from 'node:child_process';
import { opendir, realpath, stat } from 'node:fs/promises';
import { basename, dirname, isAbsolute, join } from 'node:path';
import { promisify } from 'node:util';
import { ProjectTrustStore } from '@earendil-works/pi-coding-agent';
import { LIMITS } from '@felan-ai/session-protocol';
import { parsePiExtensionSettings, readDaemonGlobalSettings } from './global-settings.js';
import type { HostServices, HostServicesRequest } from '@felan-ai/daemon/session-runtime';

const execFileAsync = promisify(execFile);

export function createRootPreparation(options: {
  agentDir: string;
  homeDir: string;
  broker: HostServicesRequest['interactions'];
  assertCurrent(): void;
}): NonNullable<HostServices['prepareRoot']> {
  return async (request, caller) => {
    options.assertCurrent(); caller.signal.throwIfAborted();
    const cwd = await realpath(request.cwd);
    if (!(await stat(cwd)).isDirectory()) throw new Error('Session cwd must be a directory.');
    const settings = parsePiExtensionSettings((await readDaemonGlobalSettings(options.agentDir, options.assertCurrent)).piExtensions);
    const paths: string[] = [];
    if (settings.user) paths.push(join(options.homeDir, '.pi', 'agent', 'extensions'));
    const project = join(cwd, '.pi', 'extensions');
    if (settings.project && (await existingStat(project))?.isDirectory()) {
      const store = new ProjectTrustStore(options.agentDir);
      let trusted = store.get(cwd);
      const mainCheckout = trusted === null ? await linkedWorktreeMain(cwd, caller.signal) : undefined;
      if (mainCheckout !== undefined) trusted = store.get(mainCheckout);
      if (trusted === null && caller.recipient !== undefined) {
        const parent = dirname(cwd);
        const canTrustParent = parent !== cwd && parent !== mainCheckout;
        caller.signal.throwIfAborted(); options.assertCurrent();
        const outcome = await options.broker.request({ kind: 'select', title: `Trust project Pi extensions in ${cwd}?`, multiple: false,
          choices: [
            { id: 'trust', title: 'Trust this folder', description: 'Load its project Pi extensions with your permissions. Remember this decision.' },
            ...(canTrustParent ? [{ id: 'trust-parent', title: 'Trust parent folder', description: `Trust ${parent} and its project Pi extensions. Remember this decision.` }] : []),
            { id: 'deny', title: 'Do not trust', description: 'Skip project Pi extensions in this folder. Remember this decision.' },
          ] }, { kind: 'host', recipient: caller.recipient }, { signal: caller.signal });
        caller.signal.throwIfAborted(); options.assertCurrent();
        if (await realpath(request.cwd) !== cwd) throw new Error('The project path changed during trust approval.');
        if (outcome.state === 'answered' && outcome.answer.kind === 'select') {
          const choice = outcome.answer.choices[0];
          if (choice === 'trust-parent' && canTrustParent) {
            store.setMany([{ path: parent, decision: true }, { path: cwd, decision: null }]); trusted = true;
          } else if (choice === 'trust' || choice === 'deny') {
            trusted = choice === 'trust'; store.set(cwd, trusted);
          }
        }
      }
      if (trusted === true) paths.push(project);
    }
    paths.push(...(request.extensions ?? []));
    const extensionPaths = await collectExtensions(paths, caller.signal, new Set(request.extensions ?? []));
    caller.signal.throwIfAborted(); options.assertCurrent();
    if (await realpath(request.cwd) !== cwd) throw new Error('The project path changed during preparation.');
    return { cwd, extensionPaths };
  };
}

async function linkedWorktreeMain(cwd: string, signal: AbortSignal): Promise<string | undefined> {
  try {
    const options = { cwd, signal, timeout: 5_000 };
    const { stdout } = await execFileAsync('git', ['rev-parse', '--path-format=absolute', '--git-common-dir', '--git-dir', '--show-toplevel'], options);
    const [commonDir, gitDir, topLevel, ...extra] = stdout.replace(/\r?\n$/u, '').split(/\r?\n/u);
    if (!commonDir || !isAbsolute(commonDir) || basename(commonDir) !== '.git' || !gitDir || !topLevel || extra.length > 0) return undefined;
    const main = await realpath(dirname(commonDir));
    if (main === cwd || await realpath(topLevel) !== cwd) return undefined;
    const mainGitDir = join(main, '.git');
    if (await realpath(commonDir) !== mainGitDir || dirname(await realpath(gitDir)) !== join(mainGitDir, 'worktrees')) return undefined;
    const registered = await execFileAsync('git', ['--git-dir', mainGitDir, 'worktree', 'list', '--porcelain', '-z'], options);
    const [first, ...others] = registered.stdout.split('\0\0').map(entry => entry.split('\0'));
    if (!first?.[0]?.startsWith('worktree ') || first.includes('bare') || await realpath(first[0].slice(9)) !== main) return undefined;
    // Git follows a .git file even when it points at another checkout's metadata.
    for (const [path, ...attributes] of others) {
      if (path?.startsWith('worktree ') && !attributes.some(attribute => attribute.startsWith('prunable'))
        && await realpath(path.slice(9)).catch(() => undefined) === cwd) return main;
    }
  } catch {
    return undefined;
  }
  return undefined;
}

async function existingStat(path: string) {
  try { return await stat(path); }
  catch (error) {
    if (['ENOENT', 'ENOTDIR'].includes((error as NodeJS.ErrnoException).code ?? '')) return undefined;
    throw error;
  }
}

async function collectExtensions(paths: readonly string[], signal: AbortSignal, required: ReadonlySet<string>): Promise<string[]> {
  const result = new Set<string>(); let inspected = 0;
  const add = async (path: string) => {
    signal.throwIfAborted(); result.add(await realpath(path));
    if (result.size > LIMITS.catalogEntries) throw new Error('External extension capacity exceeded.');
  };
  for (const path of new Set(paths)) {
    signal.throwIfAborted();
    const info = await existingStat(path);
    if (!info) {
      if (required.has(path)) throw new Error('An explicit extension path does not exist.');
      continue;
    }
    if (info.isFile()) { await add(path); continue; }
    if (!info.isDirectory()) continue;
    const directory = await opendir(path);
    for await (const entry of directory) {
      signal.throwIfAborted();
      if (++inspected > 4096) throw new Error('External extension directory capacity exceeded.');
      if (entry.name.startsWith('.') || entry.name === 'node_modules') continue;
      const child = join(path, entry.name);
      if (entry.isFile() && /\.(?:ts|js)$/u.test(entry.name)) await add(child);
      else if (entry.isDirectory()) for (const name of ['index.ts', 'index.js']) {
        const index = join(child, name);
        if ((await existingStat(index))?.isFile()) { await add(index); break; }
      }
    }
  }
  return [...result];
}

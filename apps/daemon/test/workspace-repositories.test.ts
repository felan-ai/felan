import { mkdir, mkdtemp, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, posix } from 'node:path';
import { runInNewContext } from 'node:vm';
import { HostAgentRuntime, type AgentRuntime } from '@felan-ai/agent-core';
import { WORKSPACE_LIMITS } from '@felan-ai/session-protocol';
import { expect, it, vi } from 'vitest';
import { WorkspaceService } from '../src/workspace/index.js';
import { inspectRuntimeRepositories } from '../src/workspace/paths.js';

const root = '/workspace';
const readPolicy = { args: ['--no-optional-locks'], env: { GIT_OPTIONAL_LOCKS: '0' }, overrides: ['GIT_DIR'] };
const stats = { isDirectory: () => true, isFile: () => false, dev: 1, ino: 1 };
const entry = (name: string) => ({ path: name, name });
const fsError = (code: string) => Object.assign(new Error(code), { code });

function gitLocation(cwd: string) {
  return { status: 0, stdout: [cwd, posix.join(cwd, '.git'), posix.join(cwd, '.git'), ''].join('\n'), stderr: '' };
}

interface GitProbe { cwd: string; timeout: number }
interface GitResult { status: number | null; stdout: string; stderr: string; signal?: string; error?: Error }

function stubbedMetadata(names: string[], options: { plain?: string[]; markerFails?: string; realpathFails?: string;
  env?: Record<string, string>; git?: (args: string[], probe: GitProbe, advance: (ms: number) => void) => GitResult } = {}) {
  const directories = new Set([root, ...names.map(name => posix.join(root, name))]);
  const markers = new Set(names.filter(name => !options.plain?.includes(name)).map(name => posix.join(root, name, '.git')));
  let time = 0;
  const canonical = vi.fn((path: string) => {
    if (options.realpathFails && path === posix.join(root, options.realpathFails)) throw fsError('EACCES');
    if (!directories.has(path) && !markers.has(path)) throw fsError('ENOENT');
    return path;
  });
  const fs = {
    realpathSync: { native: canonical },
    lstatSync(path: string) {
      if (options.markerFails && path === posix.join(root, options.markerFails, '.git')) throw fsError('EACCES');
      if (!directories.has(path) && !markers.has(path)) throw fsError('ENOENT');
      return stats;
    },
    opendirSync(path: string) {
      expect(path).toBe(root);
      const entries = names.values();
      return { readSync() { const { value: name } = entries.next(); return name && { name, isDirectory: () => true }; }, closeSync() {} };
    },
  };
  const spawnSync = vi.fn((command: string, args: string[], probe: GitProbe) => {
    expect(command).toBe('git');
    expect(args.slice(0, 3)).toEqual([...readPolicy.args, 'rev-parse', '--path-format=absolute']);
    return options.git?.(args.slice(3), probe, ms => { time += ms; }) ?? gitLocation(probe.cwd);
  });
  const exec: AgentRuntime['exec'] = async (command, args) => {
    expect(command).toBe('node');
    const [option, program, separator, ...argv] = args;
    expect([option, separator, argv[0]]).toEqual(['-e', '--', 'repositories']);
    let stdout = '';
    const modules: Record<string, unknown> = { fs, path: posix, 'node:child_process': { spawnSync } };
    try {
      await runInNewContext(program!.replace(/void main\(\);$/, 'main();'), {
        Buffer, performance: { now: () => time },
        require: (name: string) => modules[name],
        process: { argv: ['node', ...argv], platform: 'linux', env: options.env ?? {}, stdout: { write: (text: string) => { stdout += text; } } },
      });
      return { code: 0, stdout, stderr: '', killed: false };
    } catch (error) {
      return { code: 1, stdout, stderr: String(error), killed: false };
    }
  };
  const runtime = { kind: 'docker', cwd: root, exec } as unknown as AgentRuntime;
  return { inspect: (name?: string) => inspectRuntimeRepositories({ runtime, root }, readPolicy, name), canonical, spawnSync };
}

it('skips filesystem and Git spawn failures on individual children only when listing', async () => {
  const names = ['locked-marker', 'locked-checkout', 'broken-spawn', 'healthy'];
  const { inspect } = stubbedMetadata(names, { markerFails: 'locked-marker', realpathFails: 'locked-checkout',
    git: (_, { cwd }) => posix.basename(cwd) === 'broken-spawn'
      ? { status: null, stdout: '', stderr: '', error: fsError('ENOENT') } : gitLocation(cwd),
  });
  await expect(inspect()).resolves.toEqual([entry('healthy')]);
  for (const name of names.slice(0, 2)) {
    await expect(inspect(name)).rejects.toMatchObject({ code: 'unavailable', message: 'Workspace metadata is unavailable.' });
  }
  await expect(inspect('broken-spawn')).resolves.toEqual({ gitError: { code: 1, killed: false, diagnostics: 'ENOENT' } });
});

it('selects the first sorted marker candidates before checking any Git worktrees', async () => {
  const limit = WORKSPACE_LIMITS.gitRepositories;
  const repos = Array.from({ length: limit + 1 }, (_, index) => `repo-${String(index).padStart(4, '0')}`);
  const invalid = repos.slice(0, limit - 2).map(name => `invalid-${name}`);
  const plain = repos.map(name => `plain-${name}`);
  const { inspect, canonical, spawnSync } = stubbedMetadata([...repos, ...plain, ...invalid].reverse(), {
    plain, git: (_, { cwd }) => posix.basename(cwd).startsWith('invalid-')
      ? { status: 128, stdout: '', stderr: 'fatal: not a git repository' } : gitLocation(cwd),
  });
  await expect(inspect()).resolves.toEqual(repos.slice(0, 2).map(entry));
  expect(spawnSync.mock.calls.map(([, , { cwd }]) => posix.basename(cwd))).toEqual([...invalid, ...repos.slice(0, 2)]);
  const checked = canonical.mock.calls.map(([path]) => posix.basename(path));
  expect(checked.some(name => name.startsWith('plain-'))).toBe(false);
});

it('shares the listing deadline across worktrees and fallback Git commands', async () => {
  const nested = posix.join(root, 'second');
  const { inspect, spawnSync } = stubbedMetadata(['third', 'second', 'first'], {
    git(flags, { cwd, timeout }, advance) {
      if (cwd !== nested) { advance(1000); return gitLocation(cwd); }
      if (flags.length > 1) { advance(2000); return { status: 0, stdout: 'ambiguous\nline\nsplit\noutput\n', stderr: '' }; }
      if (flags[0] === '--show-toplevel') { advance(500); return { status: 0, stdout: `${cwd}\n`, stderr: '' }; }
      advance(timeout);
      return { status: null, stdout: '', stderr: '', signal: 'SIGKILL', error: fsError('ETIMEDOUT') };
    },
  });
  await expect(inspect()).resolves.toEqual([entry('first')]);
  expect(spawnSync.mock.calls.map(([, , { cwd, timeout }]) => [posix.basename(cwd), timeout])).toEqual([
    ['first', 8000], ['second', 7000], ['second', 5000], ['second', 4500],
  ]);
});

it('rejects a repository override in the metadata process before checking children', async () => {
  const { inspect, spawnSync } = stubbedMetadata(['child'], { env: { GIT_DIR: '/another/repo' } });
  await expect(inspect()).resolves.toBe(false);
  await expect(inspect('child')).resolves.toBe(false);
  expect(spawnSync).not.toHaveBeenCalled();
});

it.each([
  { status: 128, stdout: '', stderr: 'fatal: not a git repository\n', code: 128, killed: false },
  { status: null, stdout: '', stderr: 'interrupted', signal: 'SIGKILL', error: fsError('ETIMEDOUT'), code: 1, killed: true },
])('returns named Git failures with their exit and diagnostic data', async ({ code, killed, ...result }) => {
  const { inspect } = stubbedMetadata(['child'], { git: () => result });
  await expect(inspect('child')).resolves.toEqual({ gitError: { code, diagnostics: result.stderr, killed } });
});

it('lists a healthy Git worktree beside a broken one and reports the broken configuration when selected', async () => {
  const temp = await mkdtemp(join(tmpdir(), 'felan-workspace-repositories-'));
  const folder = await realpath(temp);
  const host = new HostAgentRuntime(folder, { agentStorageRoot: folder, sessionStorageRoot: folder, pathAccess: 'host' });
  const exec: AgentRuntime['exec'] = async (command, args, options) => {
    const result = await host.exec(command === 'node' ? process.execPath : command, args, options);
    return { ...result, stdout: result.stdout + result.stderr, stderr: '' };
  };
  const runtime = { kind: 'docker', cwd: folder, exec } as unknown as AgentRuntime;
  const service = new WorkspaceService({ lookup: async () => ({ runtime, folder }) });
  try {
    for (const name of ['broken', 'healthy', 'bare']) {
      const cwd = join(folder, name);
      await mkdir(cwd);
      expect(await host.exec('git', ['init', '--quiet'], { cwd })).toMatchObject({ code: 0, killed: false });
    }
    expect(await host.exec('git', ['config', 'core.bare', 'true'], { cwd: join(folder, 'bare') })).toMatchObject({ code: 0 });
    await writeFile(join(folder, 'broken', '.git', 'config'), '[broken\n');

    await expect(service.call('session', 'git.repositories', {}, 'view')).resolves.toEqual([entry('healthy')]);
    await expect(service.call('session', 'git.status', { repository: 'broken' }, 'view')).rejects.toMatchObject({
      code: 'unavailable', message: expect.stringMatching(/bad config line/i),
    });
    await expect(service.call('session', 'git.status', { repository: 'bare' }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
  } finally {
    await service.close();
    await rm(temp, { recursive: true, force: true });
  }
});

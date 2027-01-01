import { constants as bufferConstants } from 'node:buffer';
import childProcess, { type ChildProcess } from 'node:child_process';
import { EventEmitter } from 'node:events';
import { chmod, lstat, mkdir, mkdtemp, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { syncBuiltinESMExports } from 'node:module';
import { join, resolve } from 'node:path';
import { PassThrough } from 'node:stream';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createLocalRuntimeStorage, HostAgentRuntime } from '../src/index.js';
import type { AgentRuntimeProcess, AgentRuntimeProcessSnapshot, Classifier } from '../src/index.js';

const temporaryPaths: string[] = [];

afterEach(async () => {
  vi.restoreAllMocks();
  await Promise.all(temporaryPaths.splice(0).map((path) => rm(path, { force: true, recursive: true })));
});

describe('createLocalRuntimeStorage', () => {
  it('reads, writes and lists files while rejecting root escapes', async () => {
    const root = await createTemporaryDirectory('storage');
    const outside = await createTemporaryDirectory('outside');
    const storage = createLocalRuntimeStorage(root);
    const content = new Uint8Array([1, 2, 3]);

    expect(storage.root).toBe(root);
    await storage.writeFile('state.bin', content);
    await expect(storage.readFile('state.bin')).resolves.toEqual(content);
    await expect(storage.listFiles('.')).resolves.toEqual(['state.bin']);

    await symlink(outside, join(root, 'escape'), process.platform === 'win32' ? 'junction' : 'dir');
    for (const path of ['../outside', outside, 'escape']) {
      await expect(storage.readFile(path)).rejects.toThrow('escapes runtime root');
      await expect(storage.writeFile(path, content)).rejects.toThrow('escapes runtime root');
      await expect(storage.listFiles(path)).rejects.toThrow('escapes runtime root');
    }
  });

  it.skipIf(process.platform === 'win32')('follows dangling symbolic link chains before writing', async () => {
    const root = await createTemporaryDirectory('storage');
    const outside = await createTemporaryDirectory('outside');
    const storage = createLocalRuntimeStorage(root);
    await symlink(join(outside, 'missing'), join(root, 'inner'));
    await symlink('inner', join(root, 'outer'));
    await symlink('loop-b', join(root, 'loop-a'));
    await symlink('loop-a', join(root, 'loop-b'));
    await symlink('missing', join(root, 'pending'));

    await expect(storage.writeFile('outer', new Uint8Array([1]))).rejects.toThrow('escapes runtime root');
    await expect(lstat(join(outside, 'missing'))).rejects.toMatchObject({ code: 'ENOENT' });
    await expect(storage.writeFile('loop-a', new Uint8Array([1]))).rejects.toThrow('Too many symbolic links');
    await storage.writeFile('pending', new Uint8Array([2]));
    await expect(storage.readFile('missing')).resolves.toEqual(new Uint8Array([2]));
  });
});

describe('HostAgentRuntime', { timeout: 15_000 }, () => {
  it('reads named environment values through the runtime boundary', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const key = 'FELAN_RUNTIME_ENV_TEST';
    const previous = process.env[key];
    try {
      process.env[key] = 'environment-fixture';
      expect(runtime.getEnvironmentVariable(key)).toBe('environment-fixture');
      delete process.env[key];
      expect(runtime.getEnvironmentVariable(key)).toBeUndefined();
      expect(() => runtime.getEnvironmentVariable('INVALID-NAME')).toThrow('Invalid environment variable name.');
    } finally {
      if (previous === undefined) delete process.env[key];
      else process.env[key] = previous;
    }
  });

  it('exposes a detached immutable host metadata snapshot', () => {
    const host = { name: 'Felan', version: '1.2.3' };
    const runtime = new HostAgentRuntime('/fixture', { sessionStorageRoot: '/fixture/session', agentStorageRoot: '/fixture/agent', host });
    host.version = 'changed';
    expect(runtime.host).toEqual({ name: 'Felan', version: '1.2.3' });
    expect(Object.isFrozen(runtime.host)).toBe(true);
  });

  it('keeps cwd immutable and rejects escaping execution paths', async () => {
    const workspace = await createTemporaryDirectory('workspace');
    const runtime = await createHostRuntime(workspace);

    expect(Reflect.set(runtime, 'cwd', join(workspace, 'other'))).toBe(false);
    expect(runtime.cwd).toBe(workspace);
    expect(runtime.userHome).toBeUndefined();
    await expect(runtime.exec(process.execPath, ['--version'], { cwd: '..' })).rejects.toThrow(
      'escapes runtime root',
    );
  });

  it('exposes the user resource directory only with host-path access', async () => {
    const workspace = await createTemporaryDirectory('workspace');
    const runtime = new HostAgentRuntime(workspace, { sessionStorageRoot: workspace, agentStorageRoot: workspace, pathAccess: 'host' });
    expect(runtime.userHome).toBe(homedir());
  });

  it('preserves literal argv boundaries and nonzero results', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const args = ['plain', 'two words', '"quoted"', "'single'", '$HOME', 'semi;colon', '', '--flag=value'];
    const literal = await runtime.exec(process.execPath, [
      '-e',
      'process.stdout.write(JSON.stringify(process.argv.slice(1)))',
      '--',
      ...args,
    ]);
    expect(literal).toMatchObject({ stdout: JSON.stringify(args), code: 0, killed: false });

    const failure = await runtime.exec(process.execPath, [
      '-e',
      "process.stderr.write('expected failure'); process.exit(17)",
    ]);
    expect(failure).toMatchObject({ stderr: 'expected failure', code: 17, killed: false });
  });

  it('passes explicit environment values to exec without changing the parent environment', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const name = 'FELAN_TEST_LITERAL_EXEC_ENV';
    const original = process.env[name];
    const value = 'two words; $HOME';
    const result = await runtime.exec(process.execPath, ['-e', `process.stdout.write(process.env.${name})`], { env: { [name]: value } });
    expect(result).toMatchObject({ stdout: value, code: 0 });
    expect(process.env[name]).toBe(original);
  });

  it('pipes large byte input to a command and closes stdin', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const text = 'literal ☃\0input\n'.repeat(45_000);
    const result = await runtime.exec(process.execPath, ['-e', 'process.stdin.pipe(process.stdout)'], { stdin: Buffer.from(text) });
    expect(result).toMatchObject({ code: 0, killed: false });
    expect(result.stdout === text).toBe(true);
  });

  it('kills execution on timeout', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const result = await runtime.exec(
      process.execPath,
      ['-e', 'setInterval(() => {}, 1000)'],
      { timeout: 20 },
    );

    expect(result.killed).toBe(true);
    expect(result.code).not.toBe(0);
  });

  it('bounds captured command output without killing a successful process', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const result = await runtime.exec(
      process.execPath,
      ['-e', "process.stdout.write('x'.repeat(100_000)); process.stderr.write('y'.repeat(100_000))"],
      { maxOutputBytes: 1_024 },
    );

    expect(result).toMatchObject({ code: 0, killed: false, truncated: true });
    expect(Buffer.byteLength(result.stdout) + Buffer.byteLength(result.stderr)).toBeLessThanOrEqual(1_024);
    await expect(runtime.exec(process.execPath, ['--version'], { maxOutputBytes: -1 }))
      .rejects.toThrow('maxOutputBytes must be a non-negative safe integer');
  });

  it.each(['stdout', 'stderr'] as const)(
    'discards an incomplete UTF-8 suffix when maxOutputBytes truncates %s',
    async (stream) => {
      const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
      const result = await runtime.exec(process.execPath, [
        '-e', `process.${stream}.write('😀😀')`,
      ], { maxOutputBytes: 5 });

      expect(result).toEqual({
        stdout: stream === 'stdout' ? '😀' : '',
        stderr: stream === 'stderr' ? '😀' : '',
        code: 0,
        killed: false,
        truncated: true,
      });
    },
  );

  it('does not execute a command with a pre-aborted signal', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const controller = new AbortController();
    controller.abort();

    await expect(runtime.exec(process.execPath, ['--version'], { signal: controller.signal }))
      .resolves.toEqual({ stdout: '', stderr: '', code: 143, killed: true });
  });

  it('terminates commands when combined output exceeds maxBuffer', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const result = await runtime.exec(process.execPath, [
      '-e',
      "process.stdout.write('x'.repeat(768)); process.stderr.write('y'.repeat(768))",
    ], { maxBuffer: 1_024 });

    expect(result).toMatchObject({ truncated: true, killed: true });
    expect(result.code).not.toBe(0);
    expect(Buffer.byteLength(result.stdout) + Buffer.byteLength(result.stderr)).toBe(1_024);
    expect(result.stdout).toMatch(/^x*$/);
    expect(result.stderr).toMatch(/^y*$/);
  });

  it.skipIf(process.platform === 'win32')('closes inherited output pipes on maxBuffer overflow', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    try {
      const result = await runtime.exec(process.execPath, ['-e', `
        const child = require('node:child_process').spawn(process.execPath, ['-e', 'setTimeout(() => {}, 5000)'], {
          detached: true, stdio: ['ignore', 1, 2],
        });
        require('node:fs').writeFileSync('descendant.pid', String(child.pid));
        child.unref();
        process.stdout.write('x'.repeat(2048));
      `], { maxBuffer: 1_024, timeout: 3_000 });

      expect(result).toMatchObject({ stdout: 'x'.repeat(1_024), truncated: true, killed: true });
      expect(result.code).not.toBe(0);
    } finally {
      const pid = Number(new TextDecoder().decode(await runtime.readFile('descendant.pid')));
      try {
        process.kill(pid, 'SIGKILL');
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error;
      }
    }
  }, 10_000);

  it.each([6, 7])('preserves output at or below maxBuffer %i', async (maxBuffer) => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const result = await runtime.exec(process.execPath, [
      '-e', "process.stdout.write('abc'); process.stderr.write('def')",
    ], { maxBuffer });

    expect(result).toMatchObject({ stdout: 'abc', stderr: 'def', code: 0, killed: false });
    expect(result.truncated).toBeFalsy();
  });

  it.each([-1, 1.5, NaN, Infinity, bufferConstants.MAX_STRING_LENGTH + 1])(
    'rejects invalid maxBuffer %s',
    async (maxBuffer) => {
      const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
      const execution = runtime.exec(process.execPath, ['--version'], { maxBuffer });

      await expect(execution).rejects.toBeInstanceOf(RangeError);
      await expect(execution).rejects.toThrow(
        `maxBuffer must be an integer between 0 and ${bufferConstants.MAX_STRING_LENGTH} bytes`,
      );
    },
  );

  it('supports maxBuffer zero for silent and output-producing commands', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const silent = await runtime.exec(process.execPath, ['-e', ''], { maxBuffer: 0 });
    expect(silent).toMatchObject({ stdout: '', stderr: '', code: 0, killed: false });
    expect(silent.truncated).toBeFalsy();

    const noisy = await runtime.exec(process.execPath, ['-e', "process.stdout.write('x')"], { maxBuffer: 0 });
    expect(noisy).toMatchObject({ stdout: '', stderr: '', truncated: true, killed: true });
    expect(noisy.code).not.toBe(0);
  });

  it.each([
    { maxBuffer: 1_024, maxOutputBytes: 16 },
    { maxBuffer: 16, maxOutputBytes: 1_024 },
  ])('uses the smaller capture limit while enforcing maxBuffer: %j', async (options) => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const result = await runtime.exec(process.execPath, [
      '-e', "process.stdout.write('x'.repeat(2_048))",
    ], options);

    expect(result).toMatchObject({ stdout: 'x'.repeat(16), stderr: '', truncated: true, killed: true });
    expect(result.code).not.toBe(0);
  });

  it('does not terminate at maxOutputBytes when maxBuffer allows more output', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const result = await runtime.exec(process.execPath, [
      '-e', "process.stdout.write('x'.repeat(64))",
    ], { maxBuffer: 128, maxOutputBytes: 16 });

    expect(result).toMatchObject({ stdout: 'x'.repeat(16), stderr: '', code: 0, killed: false, truncated: true });
  });

  it('discards an incomplete UTF-8 suffix rather than exceeding maxBuffer', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const result = await runtime.exec(process.execPath, [
      '-e', "process.stdout.write('😀😀')",
    ], { maxBuffer: 5 });

    expect(result).toMatchObject({ stdout: '😀', stderr: '', truncated: true, killed: true });
    expect(result.code).not.toBe(0);
    expect(Buffer.byteLength(result.stdout)).toBeLessThanOrEqual(5);
  });

  it.skipIf(process.platform === 'win32')(
    'falls back to the child when group termination is not permitted',
    async () => {
      const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
      const originalKill = process.kill.bind(process);
      const killSpy = vi.spyOn(process, 'kill').mockImplementation((pid, signal) => {
        if (pid < 0) {
          throw Object.assign(new Error('Operation not permitted'), { code: 'EPERM' });
        }
        return originalKill(pid, signal);
      });

      const result = await runtime.exec(
        process.execPath,
        ['-e', 'setInterval(() => {}, 1000)'],
        { timeout: 20 },
      );

      expect(killSpy.mock.calls.some(([pid]) => pid < 0)).toBe(true);
      expect(result).toMatchObject({ code: 143, killed: true });
    },
  );

  it('rejects lexical and symlink escapes across operations', async () => {
    const workspace = await createTemporaryDirectory('workspace');
    const outside = await createTemporaryDirectory('outside');
    const runtime = await createHostRuntime(workspace);
    await writeFile(join(outside, 'secret'), 'outside');
    await symlink(
      outside,
      join(workspace, 'escape'),
      process.platform === 'win32' ? 'junction' : 'dir',
    );

    await expect(runtime.readFile('../outside')).rejects.toThrow('escapes runtime root');
    await expect(runtime.readFile(resolve(outside, 'secret'))).rejects.toThrow('escapes runtime root');
    await expect(runtime.readFile('bad\0path')).rejects.toThrow('NUL');
    await expect(runtime.readFile('escape/secret')).rejects.toThrow('escapes runtime root');
    await expect(runtime.writeFile('escape/new', new Uint8Array([1]))).rejects.toThrow('escapes runtime root');
    await expect(runtime.listFiles('escape')).rejects.toThrow('escapes runtime root');
    await expect(runtime.mkdir('escape/new')).rejects.toThrow('escapes runtime root');
    await expect(runtime.remove('escape', { recursive: true })).rejects.toThrow('escapes runtime root');
    await expect(runtime.exec(process.execPath, ['--version'], { cwd: 'escape' })).rejects.toThrow(
      'escapes runtime root',
    );
    await expect(runtime.remove(workspace, { recursive: true })).rejects.toThrow(
      'runtime root cannot be removed',
    );
  });

  it('allows host filesystem paths and process working directories when configured', async () => {
    const root = await createTemporaryDirectory('host-access');
    const workspace = join(root, 'workspace');
    const outside = join(root, 'outside');
    const sessionStorageRoot = join(root, 'session-storage');
    const agentStorageRoot = join(root, 'agent-storage');
    await Promise.all([
      mkdir(workspace),
      mkdir(outside),
      mkdir(sessionStorageRoot),
      mkdir(agentStorageRoot),
    ]);
    const runtime = new HostAgentRuntime(workspace, {
      sessionStorageRoot,
      agentStorageRoot,
      pathAccess: 'host',
    });
    const content = new TextEncoder().encode('outside');
    await writeFile(join(outside, 'secret.txt'), content);
    await runtime.storage('agent').writeFile('state.bin', content);
    await symlink(outside, join(workspace, 'escape'), process.platform === 'win32' ? 'junction' : 'dir');

    await expect(runtime.readFile('../outside/secret.txt')).resolves.toEqual(content);
    await expect(runtime.readFile('escape/secret.txt')).resolves.toEqual(content);
    await expect(runtime.readFile(join(agentStorageRoot, 'state.bin'))).resolves.toEqual(content);
    await runtime.writeFile('../outside/written.txt', content);
    await runtime.mkdir('../outside/nested');
    await expect(runtime.listFiles('../outside')).resolves.toEqual(['secret.txt', 'written.txt']);
    await expect(runtime.readFile('bad\0path')).rejects.toThrow('NUL');

    const execution = await runtime.exec(
      process.execPath,
      ['-e', 'process.stdout.write(process.cwd())'],
      { cwd: '../outside' },
    );
    expect(resolve(execution.stdout)).toBe(outside);

    const command = [
      JSON.stringify(process.execPath),
      '-e',
      JSON.stringify('process.stdout.write(process.cwd())'),
    ].join(' ');
    const processHandle = await runtime.processes.startShell(command, { cwd: '../outside' });
    try {
      const processOutput = await readUntil(processHandle, snapshot => !snapshot.running);
      expect(resolve(new TextDecoder().decode(processOutput.output))).toBe(outside);
    } finally {
      await processHandle.dispose();
    }

    const terminal = await runtime.terminals!.startShell(command, { cwd: '../outside' });
    try {
      const terminalOutput = await readUntil(terminal, snapshot => !snapshot.running);
      expect(new TextDecoder().decode(terminalOutput.output)).toContain(outside);
    } finally {
      await terminal.dispose();
    }

    await runtime.remove('../outside/nested', { recursive: true });
  });

  it('provides stable session and agent storage handles with session as the default', async () => {
    const workspace = await createTemporaryDirectory('workspace');
    const sessionStorageRoot = await createTemporaryDirectory('session-storage');
    const agentStorageRoot = await createTemporaryDirectory('agent-storage');
    const outside = await createTemporaryDirectory('outside-storage');
    const runtime = new HostAgentRuntime(workspace, { sessionStorageRoot, agentStorageRoot });
    const content = new Uint8Array([1, 2, 3]);
    const sessionStorage = runtime.storage();
    const agentStorage = runtime.storage('agent');

    expect(runtime.logger.level).toBe('off');
    expect(sessionStorage).toBe(runtime.storage('session'));
    expect(sessionStorage.root).toBe(sessionStorageRoot);
    expect(agentStorage.root).toBe(agentStorageRoot);
    expect(() => runtime.storage('other' as never)).toThrow(
      'Unsupported runtime storage scope: other',
    );
    await sessionStorage.mkdir('background-bash', { recursive: true });
    await sessionStorage.writeFile('background-bash/state.bin', content);
    await agentStorage.writeFile('state.bin', content);
    await agentStorage.appendFile('state.bin', new Uint8Array([4, 5]));
    await writeFile(join(outside, 'secret.bin'), content);
    await symlink(
      outside,
      join(sessionStorageRoot, 'escape'),
      process.platform === 'win32' ? 'junction' : 'dir',
    );

    await expect(sessionStorage.readFile('background-bash/state.bin')).resolves.toEqual(content);
    await expect(agentStorage.readFile('state.bin')).resolves.toEqual(new Uint8Array([1, 2, 3, 4, 5]));
    await expect(runtime.readFile(resolve(sessionStorageRoot, 'background-bash/state.bin')))
      .resolves.toEqual(content);
    await expect(runtime.listFiles(sessionStorageRoot, { recursive: true }))
      .resolves.toEqual([join('background-bash', 'state.bin')]);
    await expect(runtime.readFile(resolve(agentStorageRoot, 'state.bin')))
      .rejects.toThrow('agent storage');
    await expect(runtime.listFiles(agentStorageRoot)).rejects.toThrow('agent storage');
    await expect(runtime.writeFile(resolve(sessionStorageRoot, 'ordinary.bin'), content))
      .rejects.toThrow('escapes runtime root');
    await expect(sessionStorage.readFile(resolve(workspace, 'workspace.bin')))
      .rejects.toThrow('escapes runtime root');
    await expect(sessionStorage.readFile('escape/secret.bin'))
      .rejects.toThrow('escapes runtime root');
    await expect(sessionStorage.remove(sessionStorageRoot, { recursive: true }))
      .rejects.toThrow('runtime root cannot be removed');
    await expect(agentStorage.remove(agentStorageRoot, { recursive: true }))
      .rejects.toThrow('runtime root cannot be removed');
  });

  it('exposes an optional host-injected classifier without constructing one', async () => {
    const workspace = await createTemporaryDirectory('workspace');
    const storageRoot = await createTemporaryDirectory('storage');
    const classifier: Classifier = {
      classify: async () => ({ answers: {} }),
    };
    const runtime = new HostAgentRuntime(workspace, {
      sessionStorageRoot: join(storageRoot, 'session'),
      agentStorageRoot: join(storageRoot, 'agent'),
      classifier,
    });

    expect(runtime.classifier).toBe(classifier);
    expect(new HostAgentRuntime(workspace, {
      sessionStorageRoot: join(storageRoot, 'session-2'),
      agentStorageRoot: join(storageRoot, 'agent-2'),
    }).classifier).toBeUndefined();
  });

  it('supports binary file IO, listing, mkdir, and removal', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const binary = new Uint8Array([0, 255, 128, 13, 10]);
    await runtime.mkdir('nested/deep', { recursive: true });
    await runtime.writeFile('nested/top.bin', binary);
    await runtime.writeFile('nested/deep/data.bin', binary);

    await expect(runtime.readFile('nested/top.bin')).resolves.toEqual(binary);
    await expect(runtime.listFiles('nested')).resolves.toEqual(['top.bin']);
    await expect(runtime.listFiles('nested', { recursive: true })).resolves.toEqual([
      join('deep', 'data.bin'),
      'top.bin',
    ]);
    await expect(runtime.remove('nested')).rejects.toThrow();
    await runtime.remove('nested', { recursive: true });
    await expect(runtime.readFile('nested/top.bin')).rejects.toThrow();
  });

  it('bounds recursive listings and prunes ignored directories', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    await runtime.mkdir('src/nested', { recursive: true });
    await runtime.mkdir('node_modules/pkg', { recursive: true });
    await runtime.mkdir('.git/objects', { recursive: true });
    await Promise.all([
      runtime.writeFile('root.ts', new Uint8Array([1])),
      runtime.writeFile('src/app.ts', new Uint8Array([2])),
      runtime.writeFile('src/nested/deep.ts', new Uint8Array([3])),
      runtime.writeFile('src/readme.md', new Uint8Array([4])),
      runtime.writeFile('node_modules/pkg/ignored.ts', new Uint8Array([5])),
      runtime.writeFile('.git/objects/ignored.ts', new Uint8Array([6])),
    ]);

    await expect(runtime.listFiles('.', {
      recursive: true,
      pattern: '**/*.ts',
      ignore: ['**/node_modules/**', '**/.git/**'],
      limit: 2,
    })).resolves.toEqual(['root.ts', join('src', 'app.ts')]);
    await expect(runtime.listFiles('.', {
      recursive: true,
      pattern: '**/*.ts',
      ignore: ['**/node_modules/**', '**/.git/**'],
      maxDepth: 1,
    })).resolves.toEqual(['root.ts']);
    await expect(runtime.listFiles('.', {
      recursive: true,
      pattern: '**/*.ts',
      ignore: ['**/node_modules/**', '**/.git/**'],
      maxDepth: 2,
    })).resolves.toEqual(['root.ts', join('src', 'app.ts')]);
  });

  it.skipIf(process.platform === 'win32')(
    'supports newline-containing names and pre-cancelled listings',
    async () => {
      const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
      const newlineName = 'line\nbreak.ts';
      await runtime.writeFile(newlineName, new Uint8Array([1]));

      await expect(runtime.listFiles('.', {
        recursive: true,
        pattern: '**/*.ts',
      })).resolves.toEqual([newlineName]);

      const controller = new AbortController();
      controller.abort();
      await expect(runtime.listFiles('.', {
        recursive: true,
        signal: controller.signal,
      })).rejects.toThrow('Operation aborted');
    },
  );

  it('can return immediate directories without descending into them', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    await runtime.mkdir('empty', { recursive: true });
    await runtime.mkdir('nested/deep', { recursive: true });
    await runtime.writeFile('file.txt', new Uint8Array([1]));
    await runtime.writeFile('nested/deep/value.txt', new Uint8Array([2]));

    await expect(runtime.listFiles('.', {
      includeDirectories: true,
      recursive: false,
    })).resolves.toEqual(['empty', 'file.txt', 'nested']);
    await expect(runtime.listFiles('.', {
      includeDirectories: true,
      recursive: true,
      maxDepth: 3,
    })).resolves.toEqual([
      'empty',
      'file.txt',
      'nested',
      join('nested', 'deep'),
      join('nested', 'deep', 'value.txt'),
    ]);
  });

  it('rejects invalid file-listing bounds', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));

    await expect(runtime.listFiles('.', { limit: -1 })).rejects.toThrow(
      'limit must be a non-negative safe integer',
    );
    await expect(runtime.listFiles('.', { maxDepth: 1.5 })).rejects.toThrow(
      'maxDepth must be a non-negative safe integer',
    );
  });

  it('bounds file reads without relying on a separate size check', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    await runtime.writeFile('bounded.bin', new Uint8Array([1, 2, 3, 4]));

    await expect(runtime.readFile('bounded.bin', { maxBytes: 4 }))
      .resolves.toEqual(new Uint8Array([1, 2, 3, 4]));
    await expect(runtime.readFile('bounded.bin', { maxBytes: 3 }))
      .rejects.toThrow('exceeds maximum size of 3 bytes');
  });

  it('supports exclusive file creation', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    await runtime.writeFile('exclusive.txt', new TextEncoder().encode('first'), { exclusive: true });

    await expect(runtime.writeFile(
      'exclusive.txt',
      new TextEncoder().encode('second'),
      { exclusive: true },
    )).rejects.toMatchObject({ code: 'EEXIST' });
    await expect(runtime.readFile('exclusive.txt'))
      .resolves.toEqual(new TextEncoder().encode('first'));
  });

  it('uses a shell only through the explicit shell method', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const variable = 'literal value; $HOME';
    const command = process.platform === 'win32'
      ? 'echo %HOST_RUNTIME_LITERAL%'
      : 'printf %s "$HOST_RUNTIME_LITERAL"';
    const result = await runtime.shell(command, { env: { HOST_RUNTIME_LITERAL: variable } });

    expect(result.stdout.trim()).toBe(variable);
    expect(result.code).toBe(0);
    expect(result.killed).toBe(false);
  });

  it('runs commands through an explicit POSIX shell without changing the default shell', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    let result;
    try {
      result = await runtime.shell('printf "%s" "$FELAN_POSIX_TEST"', {
        env: { FELAN_POSIX_TEST: 'posix works' },
        shellFlavor: 'posix',
      });
    } catch (error) {
      if (process.platform === 'win32' && error instanceof Error && error.message.includes('POSIX shell')) return;
      throw error;
    }

    expect(result).toMatchObject({ stdout: 'posix works', code: 0, killed: false });
  });

  it('applies the explicit POSIX shell flavor to persistent pipe processes', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    let processHandle;
    try {
      processHandle = await runtime.processes.startShell(
        'printf "%s" "$FELAN_POSIX_PROCESS_TEST"',
        { shellFlavor: 'posix', env: { FELAN_POSIX_PROCESS_TEST: 'process works' } },
      );
    } catch (error) {
      if (process.platform === 'win32' && error instanceof Error && error.message.includes('POSIX shell')) return;
      throw error;
    }
    try {
      const result = await readUntil(processHandle, snapshot => !snapshot.running);
      expect(new TextDecoder().decode(result.output)).toBe('process works');
      expect(result).toMatchObject({ running: false, exitCode: 0 });
    } finally {
      await processHandle.dispose();
    }
  });

  it('rejects an explicitly unavailable POSIX shell', async () => {
    const workspace = await createTemporaryDirectory('workspace');
    const storage = await createTemporaryDirectory('storage');
    const runtime = new HostAgentRuntime(workspace, {
      sessionStorageRoot: join(storage, 'session'),
      agentStorageRoot: join(storage, 'agent'),
      posixShell: process.platform === 'win32' ? 'C:\\missing\\felan-posix-shell.exe' : '/missing/felan-posix-shell',
    });
    await mkdir(join(storage, 'session'), { recursive: true });
    await mkdir(join(storage, 'agent'), { recursive: true });

    await expect(runtime.shell('printf nope', { shellFlavor: 'posix' })).rejects.toThrow('Configured POSIX shell');
  });

  it('reads only files inside its configured agent directory', async () => {
    const workspace = await createTemporaryDirectory('workspace');
    const storageRoot = await createTemporaryDirectory('storage');
    const agentDir = await createTemporaryDirectory('agent-dir');
    const runtime = new HostAgentRuntime(workspace, {
      sessionStorageRoot: storageRoot,
      agentStorageRoot: join(storageRoot, 'agent'),
      agentDir,
    });
    await mkdir(join(storageRoot, 'agent'), { recursive: true });
    await writeFile(join(agentDir, 'codex.json'), '{"fast":true}');

    await expect(runtime.readAgentFile('codex.json'))
      .resolves.toEqual(new TextEncoder().encode('{"fast":true}'));
    await expect(runtime.readAgentFile('../secret')).rejects.toThrow('escapes runtime root');
  });

  it('reports an unconfigured agent directory as an absent agent file', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));

    await expect(runtime.readAgentFile('codex.json')).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('supports persistent shell polling, input, and cleanup', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const script = "process.stdin.once('data', value => { process.stdout.write('got:' + value); process.exit(0) })";
    const processHandle = await runtime.processes.startShell(
      `${JSON.stringify(process.execPath)} -e ${JSON.stringify(script)}`,
      { stdin: true },
    );
    try {
      await processHandle.write(new TextEncoder().encode('input\n'));
      const snapshot = await readUntil(processHandle, result => !result.running);
      expect(new TextDecoder().decode(snapshot.output)).toContain('got:input');
      expect(snapshot).toMatchObject({ running: false, exitCode: 0 });
    } finally {
      await processHandle.dispose();
    }
    expect(await processHandle.read(0)).toMatchObject({ running: false });
  });

  it.skipIf(process.platform === 'win32')('completes when the shell exits before its background descendants', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const processHandle = await runtime.processes.startShell('(sleep 30) & echo started', {
      shellFlavor: 'posix', login: false,
    });
    try {
      const completed = await readUntil(processHandle, snapshot => !snapshot.running);
      expect(completed).toMatchObject({ running: false, exitCode: 0 });
      expect(new TextDecoder().decode(completed.output)).toBe('started\n');
    } finally {
      try { process.kill(-processHandle.pid!, 'SIGKILL'); }
      catch (error) { if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error; }
      await processHandle.dispose();
    }
  });

  it.skipIf(process.platform === 'win32').each([
    ['stdout', false], ['stderr', false], ['stdout', true],
  ] as const)(
    'discards late descendant %s output without closing its pipe, disposed=%s',
    async (stream, dispose) => {
      const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
      const script = [
        "const fs = require('node:fs')",
        'const timer = setTimeout(() => process.exit(1), 30000)',
        `process.once('SIGUSR1', () => process.${stream}.write('later'.repeat(2048), () => { fs.writeFileSync('done.tmp', 'done'); fs.renameSync('done.tmp', 'done'); clearTimeout(timer); }))`,
        "process.stdout.write('ready\\n')",
        "fs.writeFileSync('descendant.pid.tmp', String(process.pid))",
        "fs.renameSync('descendant.pid.tmp', 'descendant.pid')",
      ].join(';');
      const processHandle = await runtime.processes.startShell(
        `${JSON.stringify(process.execPath)} -e ${JSON.stringify(script)} & read release; exit 0`,
        { shellFlavor: 'posix', login: false, stdin: true },
      );
      try {
        const descendantPid = Number(new TextDecoder().decode(await waitForFile(runtime, 'descendant.pid')));
        await readUntil(processHandle, snapshot => new TextDecoder().decode(snapshot.output).includes('ready\n'));
        await processHandle.write(new TextEncoder().encode('release\n'));
        const completed = await readUntil(processHandle, snapshot => !snapshot.running);
        expect(completed).toMatchObject({ running: false, exitCode: 0 });
        expect(new TextDecoder().decode(completed.output)).toBe('ready\n');
        if (dispose) await processHandle.dispose();

        process.kill(descendantPid, 'SIGUSR1');
        await expect(waitForFile(runtime, 'done')).resolves.toEqual(new TextEncoder().encode('done'));
        await expect(processHandle.read(dispose ? 0 : completed.nextOffset)).resolves.toEqual({
          output: new Uint8Array(), nextOffset: completed.nextOffset, running: false, exitCode: 0,
        });
      } finally {
        try { process.kill(-processHandle.pid!, 'SIGKILL'); }
        catch (error) { if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error; }
        await processHandle.dispose();
      }
    },
  );

  it.skipIf(process.platform === 'win32')('escalates termination during the shell exit drain window', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const stdout = new PassThrough();
    const stderr = new PassThrough();
    const child = Object.assign(new EventEmitter(), { pid: 424242, stdout, stderr, stdin: null }) as unknown as ChildProcess;
    const spawn = vi.spyOn(childProcess, 'spawn').mockReturnValue(child);
    const kill = vi.spyOn(process, 'kill').mockImplementation((pid, signal) => {
      expect(pid).toBe(-424242);
      if (signal === 'SIGKILL') child.emit('close', 0, null);
      return true;
    });
    syncBuiltinESMExports();
    vi.useFakeTimers();
    let processHandle: AgentRuntimeProcess | undefined;
    try {
      processHandle = await runtime.processes.startShell('command', { shellFlavor: 'posix', login: false });
      stdout.write('ready\n');
      child.emit('exit', 0, null);
      await vi.advanceTimersByTimeAsync(250);
      expect(await processHandle.read(0)).toMatchObject({ running: true });
      const termination = processHandle.terminate();
      await vi.advanceTimersByTimeAsync(1_000);
      await termination;
      expect(kill).toHaveBeenNthCalledWith(1, -424242, 'SIGTERM');
      expect(kill).toHaveBeenNthCalledWith(2, -424242, 'SIGKILL');
      expect(await processHandle.read(0)).toMatchObject({ running: false, exitCode: 0, output: new TextEncoder().encode('ready\n') });
    } finally {
      child.emit('close', 0, null);
      await processHandle?.dispose();
      stdout.destroy(); stderr.destroy();
      spawn.mockRestore(); kill.mockRestore();
      syncBuiltinESMExports();
      vi.useRealTimers();
    }
  });

  it('drains shell output before completion and releases it on dispose', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const script = "process.stdout.write('x'.repeat(200_000))";
    const processHandle = await runtime.processes.startShell(
      `${JSON.stringify(process.execPath)} -e ${JSON.stringify(script)}`,
    );
    try {
      const completed = await readUntil(processHandle, snapshot => !snapshot.running);
      expect(completed).toMatchObject({ running: false, exitCode: 0 });
      expect(new TextDecoder().decode(completed.output)).toBe('x'.repeat(200_000));
      expect(completed.nextOffset).toBe(200_000);
      await processHandle.dispose();
      const disposed = { output: new Uint8Array(), nextOffset: 200_000, running: false, exitCode: 0 };
      await expect(processHandle.read(0)).resolves.toEqual(disposed);
      await expect(processHandle.read(completed.nextOffset)).resolves.toEqual(disposed);
      await processHandle.dispose();
      await expect(processHandle.read(0)).resolves.toEqual(disposed);
    } finally {
      await processHandle.dispose();
    }
  });

  it('supports literal stdio processes with separate bounded streams', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const script = "process.stdout.write('out\\n'); process.stderr.write('err\\n'); process.stdin.once('data', () => process.exit(0))";
    const processHandle = await runtime.processes.startStdio!(process.execPath, ['-e', script]);
    const stdout = await processHandle.readStdout(0, { waitMs: 1_000 });
    const stderr = await processHandle.readStderr(0, { waitMs: 1_000 });
    expect(new TextDecoder().decode(stdout.output)).toContain('out');
    expect(new TextDecoder().decode(stderr.output)).toContain('err');
    await processHandle.closeInput();
    await processHandle.dispose();
    await expect(waitForProcessExit(processHandle.pid!)).resolves.toBeUndefined();
  });

  it.skipIf(process.platform === 'win32')('creates and validates a private runtime directory', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const namespace = `felan-test-${process.pid}-${Date.now()}`;
    const path = await runtime.privateRuntime.ensureDirectory(namespace);
    temporaryPaths.push(path);
    const created = await realpath(path);
    expect(created).toBe(await realpath(path));
    await expect(lstat(path)).resolves.toMatchObject({ uid: process.getuid?.(), mode: 0o40700 });
    await chmod(path, 0o755);
    await expect(runtime.privateRuntime.ensureDirectory(namespace)).rejects.toThrow('unsafe ownership or mode');
  });

  it('provides a real PTY with terminal input', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const script = [
      "process.stdout.write('tty:' + process.stdin.isTTY + ':' + process.stdout.isTTY + '\\n')",
      "process.stdin.once('data', value => { process.stdout.write('got:' + value); process.exit(0) })",
    ].join(';');
    const terminal = await runtime.terminals!.startShell(
      `${JSON.stringify(process.execPath)} -e ${JSON.stringify(script)}`,
    );
    try {
      const ready = await readUntil(terminal, snapshot => new TextDecoder().decode(snapshot.output).includes('tty:true:true'));
      expect(new TextDecoder().decode(ready.output)).toContain('tty:true:true');
      await terminal.write(new TextEncoder().encode('hello\n'));
      const completed = await readUntil(terminal, snapshot => !snapshot.running);
      expect(new TextDecoder().decode(completed.output)).toContain('got:hello');
      expect(completed).toMatchObject({ running: false, exitCode: 0 });
    } finally {
      await terminal.dispose();
    }
  });

  it.skipIf(process.platform === 'win32')('echoes interactive login input, resizes the PTY and replays earlier output', async () => {
    const cwd = await createTemporaryDirectory('workspace');
    const runtime = await createHostRuntime(cwd);
    const folder = join(cwd, 'terminal-folder');
    const init = join(cwd, 'terminal-init');
    await mkdir(folder);
    await writeFile(init, "PS1='felan-ready> '\n");
    vi.stubEnv('SHELL', '/bin/sh');
    vi.stubEnv('FELAN_TEST_INTERACTIVE', 'inherited-runtime-env');
    try {
      const terminal = await runtime.terminals.startInteractive({
        cols: 81, rows: 27, cwd: 'terminal-folder', env: { HOME: cwd, ENV: init },
      });
      try {
        const encode = (input: string) => new TextEncoder().encode(input);
        const decode = (output: Uint8Array) => new TextDecoder().decode(output);
        await readUntil(terminal, snapshot => decode(snapshot.output).includes('felan-ready> '));
        const command = `printf 'runtime:%s:%s\\n' "$FELAN_TEST_INTERACTIVE" "$PWD"; stty size`;
        await terminal.write(encode(`${command}\n`));
        const first = await readUntil(terminal, snapshot => decode(snapshot.output).includes('27 81'));
        expect(decode(first.output)).toContain(command);
        expect(decode(first.output)).toContain(`runtime:inherited-runtime-env:${await realpath(folder)}`);

        await expect(terminal.resize(0, 40)).rejects.toThrow('Invalid terminal size');
        await terminal.resize(103, 40);
        await terminal.write(encode('stty size\n'));
        const resized = await readUntil(terminal, snapshot => decode(snapshot.output).includes('40 103'));
        expect(resized.nextOffset).toBeGreaterThan(first.nextOffset);

        const secondReader = await terminal.read(first.nextOffset);
        expect(decode(secondReader.output)).toContain('40 103');
        expect(decode(secondReader.output)).not.toContain('27 81');
        expect(decode((await terminal.read(0)).output)).toContain('27 81');

        await terminal.terminate();
        await expect(terminal.read(secondReader.nextOffset)).resolves.toMatchObject({ running: false });
      } finally {
        await terminal.dispose();
      }
    } finally {
      vi.unstubAllEnvs();
    }
  });

  it('preserves unicode output from a PTY process', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const terminal = await runtime.terminals!.startShell(
      `${JSON.stringify(process.execPath)} -e ${JSON.stringify("process.stdout.write('snowman:☃\\n')")}`,
    );
    try {
      const result = await readUntil(terminal, snapshot => !snapshot.running);
      expect(new TextDecoder().decode(result.output)).toContain('snowman:☃');
    } finally {
      await terminal.dispose();
    }
  });

  it('preserves Unicode PTY input with platform newline handling', async () => {
    const cwd = await createTemporaryDirectory('workspace');
    const runtime = await createHostRuntime(cwd);
    const content = new TextEncoder().encode('Здравей, 世界 🐈\n\r\n');
    const expected = process.platform === 'win32' ? new TextEncoder().encode('Здравей, 世界 🐈\r\n\r\n') : content;
    const script = [
      'process.stdin.setRawMode(true)',
      'const chunks = []',
      `process.stdin.on('data', chunk => { chunks.push(chunk); if (Buffer.concat(chunks).length >= ${expected.length}) {
        require('node:fs').writeFileSync('received.bin', Buffer.concat(chunks)); process.exit(0);
      } })`.replaceAll('\n', ' '),
      "process.stdout.write('ready\\n')",
    ].join(';');
    const terminal = await runtime.terminals.startShell(`${JSON.stringify(process.execPath)} -e ${JSON.stringify(script)}`);
    try {
      await readUntil(terminal, snapshot => new TextDecoder().decode(snapshot.output).includes('ready'));
      await terminal.write(content);
      const completed = await readUntil(terminal, snapshot => !snapshot.running);
      expect(completed).toMatchObject({ running: false, exitCode: 0 });
      await expect(runtime.readFile('received.bin')).resolves.toEqual(expected);
    } finally { await terminal.dispose(); }
  });

  it.skipIf(process.platform === 'win32')('interrupts a pipe-backed process group with SIGINT', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const script = [
      "process.on('SIGINT', () => { console.log('interrupted'); process.exit(0) })",
      "console.log('ready')",
      'setInterval(() => {}, 1000)',
    ].join(';');
    const processHandle = await runtime.processes.startShell(
      `${JSON.stringify(process.execPath)} -e ${JSON.stringify(script)}`,
    );
    try {
      await readUntil(processHandle, snapshot => new TextDecoder().decode(snapshot.output).includes('ready\n'));
      await processHandle.interrupt!();
      const completed = await readUntil(processHandle, snapshot => !snapshot.running);
      expect(new TextDecoder().decode(completed.output)).toContain('interrupted');
      expect([0, 130]).toContain(completed.exitCode);
    } finally {
      await processHandle.dispose();
    }
  });

  it('supports explicit forced termination for persistent processes', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const script = process.platform === 'win32' ? 'setTimeout(() => process.exit(99), 5000)' : 'setInterval(() => {}, 1000)';
    const processHandle = await runtime.processes.startShell(
      `${JSON.stringify(process.execPath)} -e "${script}"`,
    );
    try {
      await processHandle.terminate('SIGKILL');
      const completed = await processHandle.read(0);
      expect(completed.running).toBe(false);
      if (process.platform === 'win32') expect(completed.exitCode).not.toBe(99);
    } finally {
      if (process.platform === 'win32') await readUntil(processHandle, snapshot => !snapshot.running);
      await processHandle.dispose();
    }
  });

  it.skipIf(process.platform === 'win32')('reports PTY Ctrl-C as exit code 130', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const terminal = await runtime.terminals!.startShell(
      `${JSON.stringify(process.execPath)} -e "console.log('ready'); setInterval(() => {}, 1000)"`,
    );
    try {
      await readUntil(terminal, snapshot => new TextDecoder().decode(snapshot.output).includes('ready'));
      await terminal.write(new Uint8Array([3]));
      const completed = await readUntil(terminal, snapshot => !snapshot.running);
      expect(completed).toMatchObject({ running: false, exitCode: 130 });
    } finally {
      await terminal.dispose();
    }
  });

  it('enforces cwd containment for terminal processes', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));

    await expect(runtime.terminals!.startShell('pwd', { cwd: '..' }))
      .rejects.toThrow('escapes runtime root');
  });

  it.skipIf(process.platform === 'win32')('kills the spawned process group on cancellation', async () => {
    const runtime = await createHostRuntime(await createTemporaryDirectory('workspace'));
    const controller = new AbortController();
    const childScript = [
      "const fs = require('node:fs');",
      'setTimeout(() => {}, 30000);',
      "fs.writeFileSync('child.pid.tmp', String(process.pid));",
      "fs.renameSync('child.pid.tmp', 'child.pid');",
    ].join(' ');
    const script = [
      "const { spawn } = require('node:child_process');",
      `spawn(process.execPath, ['-e', ${JSON.stringify(childScript)}], { stdio: 'ignore' });`,
      'setTimeout(() => {}, 30000);',
    ].join(' ');
    const execution = runtime.exec(process.execPath, ['-e', script], { signal: controller.signal });
    let childPid: number | undefined;
    try {
      childPid = Number(new TextDecoder().decode(await waitForFile(runtime, 'child.pid')));
      controller.abort();
      await expect(execution).resolves.toMatchObject({ code: 143, killed: true });
      await expect(waitForProcessExit(childPid)).resolves.toBeUndefined();
    } finally {
      controller.abort();
      await execution;
      if (childPid !== undefined) {
        try { process.kill(childPid, 'SIGKILL'); }
        catch (error) { if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error; }
      }
    }
  });
});

async function createTemporaryDirectory(name: string): Promise<string> {
  const path = await mkdtemp(join(tmpdir(), `felan-${name}-`));
  temporaryPaths.push(path);
  return realpath(path);
}

async function createHostRuntime(cwd: string): Promise<HostAgentRuntime> {
  const storageRoot = await createTemporaryDirectory('storage');
  const sessionStorageRoot = join(storageRoot, 'session');
  const agentStorageRoot = join(storageRoot, 'agent');
  await Promise.all([
    mkdir(sessionStorageRoot, { recursive: true }),
    mkdir(agentStorageRoot, { recursive: true }),
  ]);
  return new HostAgentRuntime(cwd, { sessionStorageRoot, agentStorageRoot });
}

async function waitForFile(runtime: HostAgentRuntime, path: string): Promise<Uint8Array> {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    try {
      return await runtime.readFile(path);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
      await delay(20);
    }
  }
  throw new Error(`Timed out waiting for ${path}`);
}

async function waitForProcessExit(pid: number): Promise<void> {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    try {
      process.kill(pid, 0);
    } catch (error) {
      if (error instanceof Error && 'code' in error && error.code === 'ESRCH') return;
      throw error;
    }
    await delay(20);
  }
  throw new Error(`Process ${pid} remained alive after cancellation`);
}

async function readUntil(
  handle: AgentRuntimeProcess,
  predicate: (snapshot: AgentRuntimeProcessSnapshot) => boolean,
): Promise<AgentRuntimeProcessSnapshot> {
  const chunks: Uint8Array[] = [];
  let offset = 0;
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    const snapshot = await handle.read(offset, { waitMs: 1_000 });
    chunks.push(snapshot.output);
    offset = snapshot.nextOffset;
    const collected = { ...snapshot, output: Buffer.concat(chunks) };
    if (predicate(collected)) return collected;
    if (!snapshot.running) throw new Error('Process exited before producing the expected output');
  }
  throw new Error('Timed out waiting for process output or completion');
}

function delay(milliseconds: number): Promise<void> {
  return new Promise((resolveDelay) => setTimeout(resolveDelay, milliseconds));
}

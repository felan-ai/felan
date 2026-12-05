import { chmod, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { delimiter, dirname, join } from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import { agyVersion, findAgy, isSupportedAgyVersion, listAgyModels, runCommand } from '../src/cli.js';
import type { RunCommand } from '../src/cli.js';

const fakeAgy = join(tmpdir(), 'fake-agy');

describe('runCommand', () => {
  it('passes arguments literally and resolves with the nonzero exit code', async () => {
    const arg = 'spaces; $NOT_A_VARIABLE';
    const script = 'process.stdout.write(process.argv[1]); process.stderr.write("diagnostic"); process.exitCode = 7;';
    await expect(runCommand(process.execPath, ['-e', script, arg], { cwd: tmpdir(), timeoutMs: 10_000 }))
      .resolves.toEqual({ code: 7, stdout: arg, stderr: 'diagnostic' });
  });

  it('resolves with the spawn error for a missing executable', async () => {
    const result = await runCommand(join(process.execPath, 'missing-executable'), [], { cwd: tmpdir(), timeoutMs: 10_000 });
    expect(result).toMatchObject({ code: null, stdout: '' });
    expect(result.stderr).toMatch(/ENOENT|ENOTDIR/);
  });

  it('caps each stream at 1 MiB and retains valid UTF-8 at the cutoff', async () => {
    const maxBytes = 1024 * 1024;
    const script = 'process.stdout.write("€".repeat(400_000)); process.stderr.write("e".repeat(1_200_000));';
    const result = await runCommand(process.execPath, ['-e', script], { cwd: tmpdir(), timeoutMs: 10_000 });
    expect(result.code).toBe(0);
    expect(Buffer.byteLength(result.stdout)).toBe(maxBytes - maxBytes % 3);
    expect(result.stdout.at(-1)).toBe('€');
    expect(Buffer.byteLength(result.stderr)).toBe(maxBytes);
    expect(result.stderr.at(-1)).toBe('e');
  });

  it('stops a command at its timeout', async () => {
    const result = await runCommand(process.execPath, ['-e', 'setTimeout(() => {}, 5000)'], {
      cwd: tmpdir(),
      timeoutMs: 1_000,
    });
    expect(result).toEqual({ code: null, stdout: '', stderr: 'Command timed out' });
  });

  it('stops a command when its signal aborts', async () => {
    const controller = new AbortController();
    const result = runCommand(process.execPath, ['-e', 'setTimeout(() => {}, 5000)'], {
      cwd: tmpdir(),
      timeoutMs: 10_000,
      signal: controller.signal,
    });
    controller.abort();
    await expect(result).resolves.toEqual({ code: null, stdout: '', stderr: 'Command aborted' });
  });
});

describe('findAgy', () => {
  it.skipIf(process.platform === 'win32')('requires an absolute executable file and searches PATH in order', async () => {
    const directory = await mkdtemp(join(tmpdir(), 'felan-antigravity-cli-'));
    try {
      const agyPath = (name: string) => join(directory, name, 'agy');
      const folder = agyPath('folder');
      const nonExecutable = agyPath('non-executable');
      const first = agyPath('first');
      const second = agyPath('second');
      const directories = [folder, nonExecutable, first, second].map((path) => dirname(path));
      for (const dir of directories) await mkdir(dir);
      await mkdir(folder, { mode: 0o700 });
      await writeFile(nonExecutable, '', { mode: 0o600 });
      for (const executable of [first, second]) {
        await writeFile(executable, '');
        await chmod(executable, 0o700);
      }

      const env = { PATH: directories.join(delimiter) };
      expect(await findAgy(undefined, env)).toBe(first);
      expect(await findAgy(second, env)).toBe(second);
      expect(await findAgy('agy', env)).toBeUndefined();
      expect(await findAgy(nonExecutable, env)).toBeUndefined();
      expect(await findAgy(folder, env)).toBeUndefined();
      expect(await findAgy(undefined, {})).toBeUndefined();
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });
});

describe('agyVersion', () => {
  it('runs --version in the temp directory and extracts the leading version', async () => {
    const signal = new AbortController().signal;
    const run = vi.fn<RunCommand>().mockResolvedValue({ code: 0, stdout: ' 1.5.25 (arm64)\n', stderr: '' });
    await expect(agyVersion(fakeAgy, run, signal)).resolves.toBe('1.5.25');
    expect(run).toHaveBeenCalledWith(fakeAgy, ['--version'], { cwd: tmpdir(), timeoutMs: 10_000, signal });
  });

  it('ignores a version from a failed invocation or a version that is not leading', async () => {
    const run = vi.fn<RunCommand>()
      .mockResolvedValueOnce({ code: 1, stdout: '1.5.25', stderr: '' })
      .mockResolvedValueOnce({ code: 0, stdout: 'agy version 1.5.25', stderr: '' });
    await expect(agyVersion(fakeAgy, run)).resolves.toBeUndefined();
    await expect(agyVersion(fakeAgy, run)).resolves.toBeUndefined();
  });

  it('requires version 1.5.0 or newer', () => {
    for (const version of ['1.5.0', '1.5.25', '1.10.0', '2.0.0']) expect(isSupportedAgyVersion(version)).toBe(true);
    for (const version of ['0.99.0', '1.4.99', '1.5', 'not a version']) expect(isSupportedAgyVersion(version)).toBe(false);
  });
});

describe('listAgyModels', () => {
  it('passes the timeout and abort signal and parses each valid id once in order', async () => {
    const signal = new AbortController().signal;
    const run = vi.fn<RunCommand>().mockResolvedValue({
      code: 0,
      stdout: [
        '',
        'gemini-4-hydrogen-high\tGemini 4 (High)',
        '_invalid\tInvalid',
        'message without a separator',
        'gemini-4-hydrogen-high\tDuplicate',
        'bad/id\tInvalid',
        'model_2.1\tModel 2.1',
      ].join('\r\n'),
      stderr: '',
    });
    await expect(listAgyModels(fakeAgy, run, signal)).resolves.toEqual([
      { id: 'gemini-4-hydrogen-high', name: 'Gemini 4 (High)' },
      { id: 'model_2.1', name: 'Model 2.1' },
    ]);
    expect(run).toHaveBeenCalledWith(fakeAgy, ['models'], { cwd: tmpdir(), timeoutMs: 20_000, signal });
  });

  it('explains how to sign in without echoing authentication errors', async () => {
    const run = vi.fn<RunCommand>().mockResolvedValue({ code: 1, stdout: '', stderr: 'Authentication required' });
    await expect(listAgyModels(fakeAgy, run)).rejects.toThrow('Run `agy` and sign in.');
  });

  it('reports an empty model catalog and rejects model rows from a failed command', async () => {
    const run = vi.fn<RunCommand>()
      .mockResolvedValueOnce({ code: 0, stdout: 'header without a tab', stderr: '' })
      .mockResolvedValueOnce({ code: 1, stdout: 'model\tModel', stderr: 'x'.repeat(500) });
    await expect(listAgyModels(fakeAgy, run)).rejects.toThrow('agy models returned no valid model rows');
    await expect(listAgyModels(fakeAgy, run)).rejects.toThrow(new Error(`agy models failed: ${'x'.repeat(300)}`));
  });
});

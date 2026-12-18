import fs from 'node:fs/promises';
import { syncBuiltinESMExports } from 'node:module';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createLocalRuntimeStorage } from '../src/host-agent-runtime.js';

const roots: string[] = [];

afterEach(async () => {
  vi.restoreAllMocks();
  syncBuiltinESMExports();
  await Promise.all(roots.splice(0).map(root => fs.rm(root, { recursive: true, force: true })));
});

async function fixture() {
  const root = await fs.mkdtemp(join(tmpdir(), 'felan-storage-'));
  roots.push(root);
  return { root, storage: createLocalRuntimeStorage(root) };
}

describe('host storage replacement contract', () => {
  it.each(['Uint8Array', 'Buffer'])('creates and replaces exact bytes from a detached %s view', async kind => {
    const { root, storage } = await fixture();
    const bytes = [99, 0, 255, 128, 13, 10, 98];
    const source = kind === 'Buffer' ? Buffer.from(bytes) : new Uint8Array(bytes);
    const content = source.subarray(1, -1);
    const expected = new Uint8Array(content);
    const pending = storage.replaceFile!('state.bin', content);
    source.fill(7);
    await pending;
    await expect(storage.readFile('state.bin')).resolves.toEqual(expected);
    await storage.replaceFile!('state.bin', new Uint8Array());
    await expect(storage.readFile('state.bin')).resolves.toEqual(new Uint8Array());
    await expect(fs.readdir(root)).resolves.toEqual(['state.bin']);
  });

  it('keeps the previous file whole while overlapping writers stage partial replacements', async () => {
    const { root, storage } = await fixture();
    const original = new Uint8Array([4, 3, 2, 1]);
    await storage.writeFile('state.bin', original);
    const replacements = Array.from({ length: 16 }, (_, index) => new Uint8Array(4096 + index).fill(index));
    let staged = 0;
    let release!: () => void;
    let ready!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    const allStaged = new Promise<void>(resolve => { ready = resolve; });
    const open = fs.open;
    const paths = new Set<string>();
    vi.spyOn(fs, 'open').mockImplementation(async (path, flags, mode) => {
      expect(flags).toBe('wx');
      expect(String(path)).toMatch(/state\.bin\.[0-9a-f-]{36}\.tmp$/u);
      paths.add(String(path));
      const handle = await open(path, flags, mode);
      const write = handle.writeFile.bind(handle);
      vi.spyOn(handle, 'writeFile').mockImplementation(async content => {
        const bytes = content as Uint8Array;
        await write(bytes.subarray(0, 1));
        if (++staged === replacements.length) ready();
        await gate;
        await write(bytes.subarray(1));
      });
      return handle;
    });
    syncBuiltinESMExports();
    const writes = replacements.map(content => storage.replaceFile!('state.bin', content));
    try {
      await allStaged;
      await expect(storage.readFile('state.bin')).resolves.toEqual(original);
      expect(paths.size).toBe(replacements.length);
    } finally {
      release();
      await Promise.all(writes);
    }
    const result = await storage.readFile('state.bin');
    expect(replacements.some(content => Buffer.from(content).equals(result))).toBe(true);
    await expect(fs.readdir(root)).resolves.toEqual(['state.bin']);
  });

  it('renames only complete files while readers observe whole replacements', async () => {
    const { storage } = await fixture();
    const contents = Array.from({ length: 8 }, (_, index) => new Uint8Array(1024 + index).fill(index));
    await storage.writeFile('state.bin', contents[0]!);
    const rename = fs.rename;
    let queue = Promise.resolve();
    vi.spyOn(fs, 'rename').mockImplementation((source, target) => {
      const next = queue.then(async () => {
        const before = await storage.readFile('state.bin');
        expect(contents.some(content => Buffer.from(content).equals(before))).toBe(true);
        const staged = new Uint8Array(await fs.readFile(source));
        expect(contents.some(content => Buffer.from(content).equals(staged))).toBe(true);
        await rename(source, target);
        await expect(storage.readFile('state.bin')).resolves.toEqual(staged);
      });
      queue = next;
      return next;
    });
    syncBuiltinESMExports();
    await Promise.all(contents.map(content => storage.replaceFile!('state.bin', content)));
  });

  it.each(['write', 'rename'] as const)('cleans up after a %s failure without changing the target', async failure => {
    const { root, storage } = await fixture();
    const original = new Uint8Array([1, 0, 255]);
    await storage.writeFile('state.bin', original);
    const error = Object.assign(new Error('Injected storage failure'), { code: 'EIO' });
    if (failure === 'rename') {
      vi.spyOn(fs, 'rename').mockRejectedValue(error);
    } else {
      const open = fs.open;
      vi.spyOn(fs, 'open').mockImplementation(async (path, flags, mode) => {
        const handle = await open(path, flags, mode);
        const write = handle.writeFile.bind(handle);
        vi.spyOn(handle, 'writeFile').mockImplementation(async () => {
          await write(new Uint8Array([9]));
          throw error;
        });
        return handle;
      });
    }
    syncBuiltinESMExports();
    await expect(storage.replaceFile!('state.bin', new Uint8Array([5, 6]))).rejects.toBe(error);
    await expect(storage.readFile('state.bin')).resolves.toEqual(original);
    await expect(fs.readdir(root)).resolves.toEqual(['state.bin']);
  });

  it('does not remove a sibling it failed to create exclusively', async () => {
    const { root, storage } = await fixture();
    const open = fs.open;
    let temporaryPath = '';
    vi.spyOn(fs, 'open').mockImplementation(async (path, flags, mode) => {
      temporaryPath = String(path);
      await fs.writeFile(path, new Uint8Array([7]));
      return open(path, flags, mode);
    });
    syncBuiltinESMExports();
    await expect(storage.replaceFile!('state.bin', new Uint8Array([8]))).rejects.toMatchObject({ code: 'EEXIST' });
    expect(basename(temporaryPath)).toMatch(/^state\.bin\.[0-9a-f-]{36}\.tmp$/u);
    await expect(fs.readFile(temporaryPath)).resolves.toEqual(Buffer.from([7]));
    await expect(fs.readdir(root)).resolves.toEqual([basename(temporaryPath)]);
  });

  it('cleans up when the target is a directory', async () => {
    const { root, storage } = await fixture();
    await storage.mkdir('directory');
    await expect(storage.replaceFile!('directory', new Uint8Array([8]))).rejects.toThrow();
    await expect(fs.readdir(root)).resolves.toEqual(['directory']);
    expect((await fs.lstat(join(root, 'directory'))).isDirectory()).toBe(true);
  });
});

describe('host storage empty directory contract', () => {
  it('returns true for removal and false for a missing or nonempty directory', async () => {
    const { storage } = await fixture();
    await storage.mkdir('empty');
    await expect(storage.removeEmptyDirectory!('empty')).resolves.toBe(true);
    await expect(storage.removeEmptyDirectory!('empty')).resolves.toBe(false);
    await expect(storage.removeEmptyDirectory!('missing/child')).resolves.toBe(false);
    await storage.mkdir('writer');
    await storage.writeFile('writer/generation.bin', new Uint8Array([3]));
    await expect(storage.removeEmptyDirectory!('writer')).resolves.toBe(false);
    await expect(storage.readFile('writer/generation.bin')).resolves.toEqual(new Uint8Array([3]));
  });

  it('keeps a generation created after an empty listing and immediately before removal', async () => {
    const { storage } = await fixture();
    await storage.mkdir('writer');
    await expect(storage.listFiles('writer')).resolves.toEqual([]);
    const rmdir = fs.rmdir;
    vi.spyOn(fs, 'rmdir').mockImplementation(async path => {
      await fs.writeFile(join(String(path), 'generation.bin'), new Uint8Array([9]));
      return rmdir(path);
    });
    syncBuiltinESMExports();
    await expect(storage.removeEmptyDirectory!('writer')).resolves.toBe(false);
    await expect(storage.readFile('writer/generation.bin')).resolves.toEqual(new Uint8Array([9]));
  });

  it.each(['EACCES', 'EIO', 'ENOTDIR'])('propagates %s rather than reporting a missing or nonempty directory', async code => {
    const { storage } = await fixture();
    await storage.mkdir('directory');
    const error = Object.assign(new Error('Injected directory failure'), { code });
    vi.spyOn(fs, 'rmdir').mockRejectedValue(error);
    syncBuiltinESMExports();
    await expect(storage.removeEmptyDirectory!('directory')).rejects.toBe(error);
  });

  it.each(['ENOENT', 'ENOTEMPTY', 'EEXIST'])('returns false for %s without trying recursive removal', async code => {
    const { storage } = await fixture();
    await storage.mkdir('directory');
    vi.spyOn(fs, 'rmdir').mockRejectedValue(Object.assign(new Error('Directory was not removed'), { code }));
    const remove = vi.spyOn(fs, 'rm');
    syncBuiltinESMExports();
    await expect(storage.removeEmptyDirectory!('directory')).resolves.toBe(false);
    expect(remove).not.toHaveBeenCalled();
  });

  it('throws for regular files and does not remove them', async () => {
    const { storage } = await fixture();
    await storage.writeFile('file.bin', new Uint8Array([6]));
    await expect(storage.removeEmptyDirectory!('file.bin')).rejects.toThrow();
    await expect(storage.readFile('file.bin')).resolves.toEqual(new Uint8Array([6]));
  });

  it('throws for a regular file when rmdir reports it as missing, as Windows does', async () => {
    const { storage } = await fixture();
    await storage.writeFile('file.bin', new Uint8Array([6]));
    vi.spyOn(fs, 'rmdir').mockRejectedValue(Object.assign(new Error('no such file or directory'), { code: 'ENOENT' }));
    syncBuiltinESMExports();
    await expect(storage.removeEmptyDirectory!('file.bin')).rejects.toMatchObject({ code: 'ENOTDIR' });
    await expect(storage.readFile('file.bin')).resolves.toEqual(new Uint8Array([6]));
  });

  it.each([false, true])('never removes a directory through the final symlink, outside storage: %s', async outside => {
    const { root, storage } = await fixture();
    const target = outside ? (await fixture()).root : join(root, 'directory');
    if (!outside) await storage.mkdir('directory');
    const alias = join(root, 'alias');
    await fs.symlink(target, alias, process.platform === 'win32' ? 'junction' : 'dir');
    const rmdir = vi.spyOn(fs, 'rmdir');
    syncBuiltinESMExports();
    const result = await storage.removeEmptyDirectory!('alias').catch(error => error as NodeJS.ErrnoException);
    if (typeof result === 'boolean') {
      expect(result).toBe(true);
      await expect(fs.lstat(alias)).rejects.toMatchObject({ code: 'ENOENT' });
    } else {
      expect(result).toMatchObject({ code: 'ENOTDIR' });
      expect((await fs.lstat(alias)).isSymbolicLink()).toBe(true);
    }
    expect(rmdir).toHaveBeenCalledExactlyOnceWith(alias);
    expect((await fs.lstat(target)).isDirectory()).toBe(true);
  });
});

describe('optional host storage capability confinement', () => {
  it.each(['replaceFile', 'removeEmptyDirectory'] as const)('%s rejects escapes and the storage root', async method => {
    const { root, storage } = await fixture();
    const { root: outside } = await fixture();
    await fs.symlink(outside, join(root, 'escape'), process.platform === 'win32' ? 'junction' : 'dir');
    const operation = (path: string) => method === 'replaceFile'
      ? storage.replaceFile!(path, new Uint8Array([8]))
      : storage.removeEmptyDirectory!(path);
    for (const path of ['../outside', outside, 'escape/child']) {
      await expect(operation(path)).rejects.toThrow('escapes runtime root');
    }
    for (const path of ['.', root]) await expect(operation(path)).rejects.toThrow('runtime root cannot be removed');
    await expect(operation('invalid\0path')).rejects.toThrow('NUL');
    await expect(fs.readdir(outside)).resolves.toEqual([]);
    await expect(fs.readdir(root)).resolves.toEqual(['escape']);
  });
});

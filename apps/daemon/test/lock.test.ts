import { lstat, mkdtemp, rename, rm, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { acquireLocalFileLock, withLocalFileLock } from '../src/lock.js';

const temporaryPaths: string[] = [];
const windowsStats = vi.hoisted(() => ({ enabled: false, inodes: new Map<bigint, bigint>() }));

// NTFS puts a reuse counter above a 48-bit record number, so inode numbers of neighbours differ only beyond double precision.
vi.mock('node:fs/promises', async importOriginal => {
  const fs = await importOriginal<typeof import('node:fs/promises')>();
  const read = (name: 'stat' | 'lstat') => async (path: string, options?: { bigint?: boolean }) => {
    if (!windowsStats.enabled) return fs[name](path, options);
    const { ino } = await fs[name](path, { bigint: true });
    const windowsInode = windowsStats.inodes.get(ino) ?? (300n << 48n) + 80_000n + BigInt(windowsStats.inodes.size);
    windowsStats.inodes.set(ino, windowsInode);
    const stats = await fs[name](path, options);
    return Object.assign(stats, options?.bigint ? { ino: windowsInode, birthtimeNs: 0n }
      : { ino: Number(windowsInode), birthtimeMs: 0 });
  };
  return { ...fs, stat: read('stat'), lstat: read('lstat') };
});

afterEach(async () => {
  vi.useRealTimers();
  windowsStats.enabled = false; windowsStats.inodes.clear();
  await Promise.all(temporaryPaths.splice(0).map((path) => rm(path, { recursive: true, force: true })));
});

describe('local file locks', () => {
  it('contains an asynchronous heartbeat compromise and exposes it to the caller', async () => {
    const root = await temporaryDirectory();
    const target = join(root, 'target');
    await writeFile(target, '');
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const lock = await acquireLocalFileLock(target, {
      realpath: false,
      stale: 2_000,
      update: 1_000,
    });

    await utimes(`${target}.lock`, new Date(Date.now() + 5_000), new Date(Date.now() + 5_000));
    await heartbeatCompromise(lock.compromised);

    expect(lock.compromised.aborted).toBe(true);
    expect(() => lock.throwIfCompromised('lock was lost')).toThrow('lock was lost');
    await expect(lock.release()).resolves.toBeUndefined();
  });

  it('turns a heartbeat compromise into an awaited operation failure', async () => {
    const root = await temporaryDirectory();
    const target = join(root, 'target');
    await writeFile(target, '');
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });

    await expect(withLocalFileLock(target, {
      realpath: false,
      stale: 2_000,
      update: 1_000,
    }, async (lock) => {
      await utimes(`${target}.lock`, new Date(Date.now() + 5_000), new Date(Date.now() + 5_000));
      await heartbeatCompromise(lock.compromised);
      return 'unreachable';
    })).rejects.toThrow('Unable to update lock within the stale threshold');
  });

  it('keeps a lock through heartbeats at any millisecond', async () => {
    const root = await temporaryDirectory();
    const target = join(root, 'target');
    await writeFile(target, '');
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    const lock = await acquireLocalFileLock(target, { realpath: false, stale: 2_000, update: 1_000 });
    for (let beat = 0; beat < 25; beat += 1) {
      await vi.advanceTimersByTimeAsync(1_001);
      while (vi.getTimerCount() === 0 && !lock.compromised.aborted) await new Promise(resolve => setImmediate(resolve));
      lock.throwIfCompromised();
    }
    expect(await lock.isCurrent()).toBe(true);
    await lock.release();
  });

  it('does not mistake a replacement with a neighbouring Windows inode for its own lock', async () => {
    windowsStats.enabled = true;
    const root = await temporaryDirectory();
    const target = join(root, 'target');
    const options = { realpath: false, stale: 2_000, update: 1_000, preservePathOnRelease: true };
    await writeFile(target, '');
    const first = await acquireLocalFileLock(target, options);
    await rename(`${target}.lock`, join(root, 'previous.lock'));
    const replacement = await acquireLocalFileLock(target, options);
    expect(await replacement.isCurrent()).toBe(true);
    expect(await first.isCurrent()).toBe(false);
    await first.release();
    await replacement.release();
  });

  it('fences a heartbeat after a replacement lock is released', async () => {
    const root = await temporaryDirectory();
    const target = join(root, 'target');
    const lockPath = `${target}.lock`;
    await writeFile(target, '');
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const first = await acquireLocalFileLock(target, {
      realpath: false,
      stale: 2_000,
      update: 1_000,
      preservePathOnRelease: true,
    });
    const firstMtime = (await lstat(lockPath)).mtime;

    // Keep the old inode allocated so rapid replacement cannot reuse its filesystem identity.
    await rename(lockPath, join(root, 'previous.lock'));
    const replacement = await acquireLocalFileLock(target, {
      realpath: false,
      stale: 2_000,
      update: 1_000,
      preservePathOnRelease: true,
    });
    await replacement.release();
    await utimes(lockPath, firstMtime, firstMtime);

    await heartbeatCompromise(first.compromised);

    expect(await replacement.isCurrent()).toBe(true);
    expect((await lstat(lockPath)).mtime.getTime()).toBe(firstMtime.getTime());
    await expect(first.release()).resolves.toBeUndefined();
  });

});

async function temporaryDirectory(): Promise<string> {
  const path = await mkdtemp(join(tmpdir(), 'felan-lock-'));
  temporaryPaths.push(path);
  return path;
}

async function heartbeatCompromise(signal: AbortSignal): Promise<void> {
  await vi.advanceTimersByTimeAsync(1_000);
  // A heartbeat tries again after a passing file error, and waitFor advances the fake clock for it.
  await vi.waitFor(() => {
    if (!signal.aborted) throw new Error('The heartbeat never reported that the lock was replaced or changed.');
  }, { timeout: 20_000, interval: 50 });
}

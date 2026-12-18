import { resolve } from 'node:path';
import { tmpdir } from 'node:os';
import { HostAgentRuntime, type RuntimeFileInfo } from '@felan-ai/agent-core';
import { describe, expect, it, vi } from 'vitest';
import type { MemoryContext } from '../../src/local/context.js';
import { acquireLocalFileLock } from '../../src/local/lock.js';

describe('local file lock', () => {
  it('leaves one current owner when concurrent tasks take over a released directory', async () => {
    const target = resolve('memory-writer');
    const lockPath = `${target}.lock`;
    const runtime = new HostAgentRuntime(resolve('.'), {
      pathAccess: 'host', sessionStorageRoot: tmpdir(), agentStorageRoot: tmpdir(),
    });
    const environment: MemoryContext = { runtime, sessions: {
      current: { id: 'test', root: 'test' },
      list: vi.fn(), history: vi.fn(), checkpoint: vi.fn(),
    } };
    const directories = new Map<string, RuntimeFileInfo>();
    let identity = 0;
    let reclaimMoves = 0;
    let racing = false;
    let secondClaimPath: string | undefined;
    let replacementCreated!: () => void;
    let replacementMoved!: () => void;
    let initializationChecked!: () => void;
    const created = new Promise<void>((resolve) => { replacementCreated = resolve; });
    const moved = new Promise<void>((resolve) => { replacementMoved = resolve; });
    const checked = new Promise<void>((resolve) => { initializationChecked = resolve; });
    const info = (): RuntimeFileInfo => ({
      kind: 'directory', identity: String(++identity), size: 0, modifiedAt: Date.now(),
    });
    const missing = () => Object.assign(new Error('Missing directory'), { code: 'ENOENT' });
    vi.spyOn(runtime.files!, 'inspect').mockImplementation(async (path) => {
      if (path === secondClaimPath) await checked;
      const entry = directories.get(path);
      if (!entry) {
        if (path === lockPath) initializationChecked();
        throw missing();
      }
      return entry;
    });
    vi.spyOn(runtime.files!, 'ensurePrivateDirectory').mockImplementation(async (path) => {
      if (directories.has(path)) throw Object.assign(new Error('Directory exists'), { code: 'EEXIST' });
      directories.set(path, info());
      if (racing && reclaimMoves === 2) {
        replacementCreated();
        await moved;
      }
    });
    vi.spyOn(runtime.files!, 'move').mockImplementation(async (source, destination) => {
      const secondReclaim = racing && destination.includes('.reclaim-') && ++reclaimMoves === 2;
      if (secondReclaim) {
        // Move the replacement aside until its creator checks ownership, then restore it.
        secondClaimPath = destination;
        await created;
      }
      const entry = directories.get(source);
      if (!entry) throw missing();
      directories.delete(source);
      directories.set(destination, entry);
      if (secondReclaim) replacementMoved();
    });
    vi.spyOn(runtime.files!, 'removeEmptyDirectory').mockImplementation(async (path) => {
      if (!directories.delete(path)) throw missing();
    });
    vi.spyOn(runtime.files!, 'touch').mockImplementation(async (path, modifiedAt) => {
      const entry = directories.get(path);
      if (!entry) throw missing();
      directories.set(path, { ...entry, modifiedAt });
    });

    const options = { realpath: false, preservePathOnRelease: true };
    const previous = await acquireLocalFileLock(environment, target, options);
    await previous.release();
    await previous.retire(10_000);

    racing = true;
    const results = await Promise.allSettled([
      acquireLocalFileLock(environment, target, options),
      acquireLocalFileLock(environment, target, options),
    ]);
    racing = false;
    const owners = results.flatMap((result) => result.status === 'fulfilled' ? [result.value] : []);
    try {
      expect(results.filter((result) => result.status === 'rejected').map((result) => result.reason.code))
        .toEqual(['ELOCKED']);
      expect(owners).toHaveLength(1);
      expect(await owners[0]!.isCurrent()).toBe(true);
      expect([...directories.keys()]).toEqual([lockPath]);
    } finally {
      await Promise.all(owners.map((owner) => owner.release()));
    }
    await owners[0]!.retire(10_000);
    const next = await acquireLocalFileLock(environment, target, options);
    try {
      expect(await next.isCurrent()).toBe(true);
    } finally {
      await next.release();
    }
  });
});

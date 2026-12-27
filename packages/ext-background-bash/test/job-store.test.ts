import { createLocalRuntimeStorage, type AgentRuntime, type AgentRuntimeListFilesOptions, type AgentRuntimeStorage } from '@felan-ai/agent-core';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, sep } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { BackgroundBashJobStore, getBackgroundBashJobsDir, serializeJobRecord } from '../src/job-store.js';

const encoder = new TextEncoder();
const decoder = new TextDecoder();

afterEach(() => vi.restoreAllMocks());

describe('BackgroundBashJobStore metadata compatibility', () => {
  it('keeps job JSON readable throughout overlapping host storage rewrites', async () => {
    const root = await mkdtemp(join(tmpdir(), 'felan-job-records-'));
    try {
      const storage = createLocalRuntimeStorage(root);
      const store = new BackgroundBashJobStore(runtime(root), storage);
      const job = await store.createJob('printf done');
      await store.markStatus(job.meta.id, { status: 'running' });
      const invalid: unknown[] = [];
      let reads = 0;
      let finished = false;
      const reader = (async () => {
        do {
          for (const path of [job.meta.infoPath, job.meta.completionPath]) {
            try {
              const record = JSON.parse(decoder.decode(await storage.readFile(path)));
              if (record.id !== job.meta.id) invalid.push(record);
            } catch (error) { invalid.push(error); }
            reads++;
          }
        } while (!finished);
      })();
      try {
        for (let pid = 1; pid <= 200; pid++) await store.markStatus(job.meta.id, { status: 'running', pid });
        await store.markStatus(job.meta.id, { status: 'completed', exitCode: 0 });
      } finally {
        finished = true;
        await reader;
      }
      expect(reads).toBeGreaterThan(0);
      expect(invalid).toEqual([]);
      expect((await storage.listFiles(job.meta.jobDir)).filter(path => path.endsWith('.tmp'))).toEqual([]);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  }, 30_000);

  it('publishes whole records to readers during status rewrites without changing their bytes', async () => {
    const storage = Object.assign(new MemoryStorage(), {
      async replaceFile(path: string, content: Uint8Array) { storage.files.set(path, content); },
    });
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const job = await store.createJob('printf done');
    const legacy = new MemoryStorage(new Map(storage.files));
    const legacyStore = new BackgroundBashJobStore(runtime('/workspace/project'), legacy);
    const now = vi.spyOn(Date, 'now');
    const incomplete: string[] = [];
    const write = storage.writeFile.bind(storage);
    vi.spyOn(storage, 'writeFile').mockImplementation(async (path, content) => {
      if (path === job.meta.infoPath || path === job.meta.completionPath) {
        storage.files.set(path, new Uint8Array());
        try { JSON.parse(decoder.decode(await storage.readFile(path))); }
        catch { incomplete.push(path); }
      }
      await write(path, content);
    });

    for (let index = 0; index < 50; index++) {
      now.mockReturnValue(job.meta.startedAt + index + 1);
      const updated = await store.markStatus(job.meta.id, { status: 'running' });
      await legacyStore.markStatus(job.meta.id, { status: 'running' });
      expect(decoder.decode(await storage.readFile(job.meta.infoPath))).toBe(serializeJobRecord(updated!.info));
      expect(decoder.decode(await storage.readFile(job.meta.completionPath))).toBe(serializeJobRecord(updated!.status));
      expect(await storage.readFile(job.meta.infoPath)).toEqual(await legacy.readFile(job.meta.infoPath));
      expect(await storage.readFile(job.meta.completionPath)).toEqual(await legacy.readFile(job.meta.completionPath));
    }
    expect(incomplete).toEqual([]);
    expect([...storage.files.keys()].filter(path => path.endsWith('.tmp'))).toEqual([]);
  });

  it('defaults legacy records to detached execution', async () => {
    const storage = new MemoryStorage();
    const cwd = '/workspace/project';
    const jobsDir = getBackgroundBashJobsDir(storage.root, cwd);
    const jobDir = join(jobsDir, 'bash-20260101000000-abcdef');
    storage.files.set(join(jobDir, 'meta.json'), encoder.encode(JSON.stringify({
      id: 'bash-20260101000000-abcdef',
      command: 'printf legacy',
      cwd,
      startedAt: 1,
      creatorPid: 2,
    })));

    const job = await new BackgroundBashJobStore(runtime(cwd), storage)
      .readJob('bash-20260101000000-abcdef');

    expect(job?.meta.executionMode).toBe('detached');
    expect(job?.info.executionMode).toBe('detached');
  });

  it.each(['pty', 'attached'] as const)('normalizes and preserves promoted %s metadata', async (executionMode) => {
    const storage = new MemoryStorage();
    const cwd = '/workspace/project';
    const jobsDir = getBackgroundBashJobsDir(storage.root, cwd);
    const id = 'bash-20260101000000-abcdef';
    const jobDir = join(jobsDir, id);
    storage.files.set(join(jobDir, 'info.json'), encoder.encode(JSON.stringify({
      id,
      command: 'printf pty',
      cwd,
      startedAt: 1,
      updatedAt: 2,
      status: 'running',
      executionMode,
      promotedAt: 3,
      outputTruncated: true,
    })));

    const job = await new BackgroundBashJobStore(runtime(cwd), storage).readJob(id);

    expect(job?.meta).toMatchObject({ executionMode, promotedAt: 3, outputTruncated: true });
    expect(job?.status).toMatchObject({ executionMode, promotedAt: 3, outputTruncated: true });
  });

  it('records whether a job owes its session a finish notice and finds pending notices through its index', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const owed = await store.createJob('sleep 30', 'detached', { noticeSession: 'session-a' });
    const other = await store.createJob('sleep 30', 'detached', { noticeSession: 'session-b' });
    const silent = await store.createJob('sleep 30');

    expect(owed.info).toMatchObject({ notice: 'pending', noticeSession: 'session-a' });
    expect(silent.info).not.toHaveProperty('notice');
    expect((await store.pendingNotices('session-a')).map(job => job.meta.id)).toEqual([owed.meta.id]);
    await store.markStatus(owed.meta.id, { status: 'completed', exitCode: 0 });
    expect((await store.pendingNotices('session-a')).map(job => job.status.status)).toEqual(['completed']);

    expect(await store.settleNotice(owed.meta.id, 'session-b')).toBe(false);
    expect(await store.settleNotice(owed.meta.id, 'session-a')).toBe(true);
    expect(await store.settleNotice(owed.meta.id, 'session-a')).toBe(false);
    expect((await store.readJob(owed.meta.id))?.info).toMatchObject({ notice: 'delivered', noticeSession: 'session-a', status: 'completed' });
    expect(await store.pendingNotices('session-a')).toEqual([]);
    expect((await store.pendingNotices('session-b')).map(job => job.meta.id)).toEqual([other.meta.id]);

    await store.watchNotice(silent.meta.id, 'session-a');
    expect((await store.pendingNotices('session-a')).map(job => job.meta.id)).toEqual([silent.meta.id]);
  });

  it('keeps a foreground job unlisted until it is promoted', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const job = await store.createJob('sleep 30', 'detached', { foreground: 'process-a', noticeSession: 'session-a' });

    expect(job.meta.foreground).toBe('process-a');
    expect(await store.listJobs()).toEqual([]);
    expect((await store.query()).jobs).toEqual([]);
    const promoted = await store.markRunning(job.meta.id, 'detached', 50);
    expect(promoted?.meta).toMatchObject({ executionMode: 'detached', promotedAt: 50, notice: 'pending' });
    expect(promoted?.meta).not.toHaveProperty('foreground');
    expect((await store.listJobs()).map(item => item.meta.id)).toEqual([job.meta.id]);

    const finished = await store.createJob('true', 'detached', { foreground: 'process-a' });
    await store.markStatus(finished.meta.id, { status: 'completed', exitCode: 0 });
    const listed = await store.markRunning(finished.meta.id, 'detached', 60);
    expect(listed?.status).toMatchObject({ status: 'completed', exitCode: 0 });
    expect(listed?.meta).not.toHaveProperty('foreground');
    expect(listed?.meta).not.toHaveProperty('promotedAt');
  });

  it('keeps a notice marker while its record is unreadable and drops it once the job is gone', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const job = await store.createJob('sleep 30', 'detached', { noticeSession: 'session-a' });
    const marker = [...storage.files.keys()].find(path => path.endsWith(`notices${sep}${job.meta.id}`))!;
    const info = storage.files.get(job.meta.infoPath)!;

    storage.files.set(job.meta.infoPath, new TextEncoder().encode('{'));
    expect(await store.pendingNotices('session-a')).toEqual([]);
    expect(storage.files.has(marker)).toBe(true);
    storage.files.set(job.meta.infoPath, info);
    expect((await store.pendingNotices('session-a')).map(item => item.meta.id)).toEqual([job.meta.id]);

    for (const path of [...storage.files.keys()]) if (path.startsWith(job.meta.jobDir)) storage.files.delete(path);
    expect(await store.pendingNotices('session-a')).toEqual([]);
    expect(storage.files.has(marker)).toBe(false);
  });

  it('removes a job together with its notice marker', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const job = await store.createJob('true', 'detached', { foreground: 'process-a', noticeSession: 'session-a' });

    await store.removeJob(job.meta.id);
    expect([...storage.files.keys()]).toEqual([]);
    await expect(store.readJob(job.meta.id)).resolves.toBeUndefined();
    expect(await store.pendingNotices('session-a')).toEqual([]);
  });

  it('only lets an explicitly root-scoped caller find a sibling job without a session identity', async () => {
    const storage = new MemoryStorage();
    const original = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const movedRuntime = runtime('/workspace/moved');
    const job = await original.createJob('true');

    await expect(new BackgroundBashJobStore(movedRuntime, storage).readJob(job.meta.id)).resolves.toBeUndefined();
    await expect(new BackgroundBashJobStore(movedRuntime, storage, { rootScopedStorage: true }).readJob(job.meta.id)).resolves.toEqual(job);
  });

  it('does not rewrite a terminal outcome or its timestamps on repeated observations', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const job = await store.createJob('exit 7');
    const now = vi.spyOn(Date, 'now').mockReturnValue(job.meta.startedAt + 100);
    const completed = await store.markStatus(job.meta.id, { status: 'failed', exitCode: 7 });
    const completionBytes = await storage.readFile(job.meta.completionPath);
    const infoBytes = await storage.readFile(job.meta.infoPath);

    now.mockReturnValue(job.meta.startedAt + 10_000);
    await expect(store.markStatus(job.meta.id, { status: 'failed', exitCode: 7 })).resolves.toEqual(completed);
    await expect(store.markStatus(job.meta.id, { status: 'failed', exitCode: 9 })).resolves.toEqual(completed);
    await expect(store.markStatus(job.meta.id, { status: 'killed', signal: 'SIGTERM' })).resolves.toEqual(completed);
    expect(await storage.readFile(job.meta.completionPath)).toEqual(completionBytes);
    expect(await storage.readFile(job.meta.infoPath)).toEqual(infoBytes);
  });

  it.each(['completed', 'failed', 'killed', 'unknown'] as const)(
    'preserves the first %s outcome across concurrent store instances',
    async (status) => {
      const storage = new MemoryStorage();
      const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
      const otherStore = new BackgroundBashJobStore(
        runtime('/workspace/project'),
        new MemoryStorage(storage.files),
      );
      const job = await store.createJob('exit 7', 'pty');
      vi.spyOn(Date, 'now')
        .mockReturnValueOnce(job.meta.startedAt + 100)
        .mockReturnValue(job.meta.startedAt + 200);

      const [first, second] = await Promise.all([
        store.markStatus(job.meta.id, { status }),
        otherStore.markStatus(job.meta.id, { status: 'failed', exitCode: 9 }),
      ]);

      expect(first?.status).toMatchObject({
        status,
        updatedAt: job.meta.startedAt + 100,
        completedAt: job.meta.startedAt + 100,
      });
      expect(second).toEqual(first);
      expect(await store.readJob(job.meta.id)).toEqual(first);
      expect(JSON.parse(decoder.decode(await storage.readFile(job.meta.completionPath))))
        .toEqual(first?.status);
    },
  );

  it.each(['completed', 'failed', 'killed', 'unknown'] as const)(
    'enriches %s PID metadata without changing terminal timestamps',
    async (status) => {
      const storage = new MemoryStorage();
      const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
      const job = await store.createJob('exit 0', 'pty');
      const now = vi.spyOn(Date, 'now').mockReturnValue(job.meta.startedAt + 100);
      const completed = await store.markStatus(job.meta.id, { status });
      const completionBytes = await storage.readFile(job.meta.completionPath);

      now.mockReturnValue(job.meta.startedAt + 10_000);
      const updated = await store.updatePid(job.meta.id, 1234, 1234, {
        executionMode: 'pty',
        promotedAt: job.meta.startedAt + 50,
      });

      expect(updated?.info).toMatchObject({
        pid: 1234,
        processGroupId: 1234,
        executionMode: 'pty',
        promotedAt: job.meta.startedAt + 50,
        status,
        updatedAt: completed?.status.updatedAt,
        completedAt: completed?.status.completedAt,
      });
      expect(JSON.parse(decoder.decode(await storage.readFile(job.meta.infoPath))))
        .toEqual(updated?.info);
      expect(await storage.readFile(job.meta.completionPath)).toEqual(completionBytes);
      expect(await store.readJob(job.meta.id)).toEqual(updated);
    },
  );
});

describe('BackgroundBashJobStore operation ordering', () => {
  it('preserves PID and promotion metadata when completion is queued behind them', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const otherStore = new BackgroundBashJobStore(runtime('/workspace/project'), new MemoryStorage(storage.files));
    const job = await store.createJob('exit 0');
    const promotedAt = job.meta.startedAt + 50;

    const [, , completed] = await Promise.all([
      store.markRunning(job.meta.id, 'detached', promotedAt),
      otherStore.updatePid(job.meta.id, 1234, 1234),
      store.markStatus(job.meta.id, { status: 'completed', exitCode: 0 }),
    ]);

    expect(completed?.info).toMatchObject({
      status: 'completed', exitCode: 0, pid: 1234, processGroupId: 1234, promotedAt,
    });
    expect(await otherStore.readJob(job.meta.id)).toEqual(completed);
  });

  it('does not revive completion when PID enrichment and promotion are queued behind it', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const otherStore = new BackgroundBashJobStore(runtime('/workspace/project'), new MemoryStorage(storage.files));
    const job = await store.createJob('exit 0', 'pty');
    const now = vi.spyOn(Date, 'now').mockReturnValue(job.meta.startedAt + 100);

    const [completed, enriched, promoted] = await Promise.all([
      store.markStatus(job.meta.id, { status: 'completed', exitCode: 0 }),
      otherStore.updatePid(job.meta.id, 1234),
      store.markRunning(job.meta.id, 'pty', job.meta.startedAt + 50),
    ]);

    expect(enriched?.status).toEqual({ ...completed?.status, pid: 1234 });
    expect(promoted).toEqual(enriched);
    expect(promoted?.meta.promotedAt).toBeUndefined();
    expect(now).toHaveBeenCalledTimes(1);
    expect(JSON.parse(decoder.decode(await storage.readFile(job.meta.infoPath)))).toEqual(enriched?.info);
  });

  it('queues reads and listings behind a write without blocking other jobs', async () => {
    const storage = new MemoryStorage();
    const otherStorage = new MemoryStorage(storage.files);
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const otherStore = new BackgroundBashJobStore(runtime('/workspace/project'), otherStorage);
    const job = await store.createJob('sleep 1');
    const otherJob = await store.createJob('exit 0');
    const entered = deferred();
    const release = deferred();
    const writeFile = storage.writeFile.bind(storage);
    vi.spyOn(storage, 'writeFile').mockImplementation(async (path, content) => {
      if (path === job.meta.infoPath) {
        entered.resolve();
        await release.promise;
      }
      await writeFile(path, content);
    });
    const write = store.updatePid(job.meta.id, 1234);
    await entered.promise;
    const readFile = vi.spyOn(otherStorage, 'readFile');
    const read = otherStore.readJob(job.meta.id);
    const list = otherStore.listJobs();

    try {
      await expect(otherStore.updatePid(otherJob.meta.id, 5678)).resolves.toMatchObject({ meta: { pid: 5678 } });
      expect(readFile).not.toHaveBeenCalledWith(job.meta.infoPath);
    } finally {
      release.resolve();
      await Promise.all([write, read, list]);
    }

    expect(await read).toMatchObject({ meta: { pid: 1234 } });
    expect(await list).toEqual(expect.arrayContaining([
      expect.objectContaining({ meta: expect.objectContaining({ id: job.meta.id, pid: 1234 }) }),
    ]));
  });

  it('continues queued writes after a rejected write', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const otherStore = new BackgroundBashJobStore(runtime('/workspace/project'), new MemoryStorage(storage.files));
    const job = await store.createJob('exit 0');
    vi.spyOn(storage, 'writeFile').mockRejectedValueOnce(new Error('storage write failed'));

    const [rejected, fulfilled] = await Promise.allSettled([
      store.markStatus(job.meta.id, { status: 'failed', exitCode: 1 }),
      otherStore.markStatus(job.meta.id, { status: 'completed', exitCode: 0 }),
    ]);

    expect(rejected).toMatchObject({ status: 'rejected', reason: new Error('storage write failed') });
    expect(fulfilled).toMatchObject({ status: 'fulfilled', value: { status: { status: 'completed', exitCode: 0 } } });
    expect(await store.readJob(job.meta.id)).toMatchObject({ status: { status: 'completed', exitCode: 0 } });
  });

  it('discovers detached completion and preserves its timestamps during PID enrichment', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const job = await store.createJob('exit 0');
    const completion = {
      id: job.meta.id,
      status: 'completed',
      startedAt: job.meta.startedAt,
      updatedAt: job.meta.startedAt + 100,
      completedAt: job.meta.startedAt + 100,
      exitCode: 0,
      pid: 1234,
    };
    const completionBytes = encoder.encode(JSON.stringify(completion));
    storage.files.set(job.meta.completionPath, completionBytes);
    vi.spyOn(Date, 'now').mockReturnValue(job.meta.startedAt + 10_000);

    const observed = await store.readJob(job.meta.id);
    const enriched = await store.updatePid(job.meta.id, 1234, 1234);

    expect(observed?.status).toEqual({ ...completion, executionMode: 'detached' });
    expect(enriched?.status).toEqual(observed?.status);
    expect(enriched?.meta.processGroupId).toBe(1234);
    expect(JSON.parse(decoder.decode(await storage.readFile(job.meta.infoPath)))).toEqual(enriched?.info);
    expect(await storage.readFile(job.meta.completionPath)).toEqual(completionBytes);
  });

  it('recovers completion when its info write failed', async () => {
    const storage = new MemoryStorage();
    const store = new BackgroundBashJobStore(runtime('/workspace/project'), storage);
    const otherStore = new BackgroundBashJobStore(runtime('/workspace/project'), new MemoryStorage(storage.files));
    const job = await store.createJob('exit 0');
    const writeFile = storage.writeFile.bind(storage);
    vi.spyOn(storage, 'writeFile').mockImplementation(async (path, content) => {
      if (path === job.meta.infoPath) throw new Error('info write failed');
      await writeFile(path, content);
    });

    await expect(store.markStatus(job.meta.id, { status: 'completed', exitCode: 0 }))
      .rejects.toThrow('info write failed');
    const recovered = await otherStore.readJob(job.meta.id);

    expect(recovered?.status).toMatchObject({ status: 'completed', exitCode: 0 });
    expect(JSON.parse(decoder.decode(await storage.readFile(job.meta.infoPath)))).toEqual(recovered?.info);
  });
});

class MemoryStorage implements AgentRuntimeStorage {
  readonly root = '/state';

  constructor(readonly files = new Map<string, Uint8Array>()) {}

  async readFile(path: string): Promise<Uint8Array> {
    const value = this.files.get(path);
    if (!value) throw Object.assign(new Error('missing'), { code: 'ENOENT' });
    return value;
  }

  async writeFile(path: string, content: Uint8Array): Promise<void> {
    this.files.set(path, content);
  }

  async appendFile(path: string, content: Uint8Array): Promise<void> {
    const existing = this.files.get(path);
    if (!existing) {
      this.files.set(path, content);
      return;
    }
    const combined = new Uint8Array(existing.byteLength + content.byteLength);
    combined.set(existing, 0);
    combined.set(content, existing.byteLength);
    this.files.set(path, combined);
  }

  async listFiles(path: string, options?: AgentRuntimeListFilesOptions): Promise<string[]> {
    const paths = [...this.files.keys()]
      .filter((file) => file.startsWith(`${path}${sep}`))
      .map((file) => file.slice(path.length + 1));
    return options?.recursive === false
      ? [...new Set(paths.map(file => file.split(sep)[0]!))]
      : paths;
  }
  async mkdir(): Promise<void> {}
  async remove(path: string): Promise<void> {
    for (const file of [...this.files.keys()]) if (file === path || file.startsWith(`${path}${sep}`)) this.files.delete(file);
  }
}

function deferred(): { promise: Promise<void>; resolve: () => void } {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => { resolve = done; });
  return { promise, resolve };
}

function runtime(cwd: string): AgentRuntime {
  return { cwd } as AgentRuntime;
}

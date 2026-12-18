import { mkdir, mkdtemp, readdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { HostAgentRuntime, USAGE_SERVICE, createSilentLogger, type AgentRuntimeStorage, type UsageService } from '@felan-ai/agent-core';
import type { ProviderSessionContext } from '@felan-ai/daemon/provider';
import { afterEach, describe, expect, it, vi } from 'vitest';
import savings, { SavingsService, SavingsUsageCache, compactSavings, type SavingsBucket } from '../../src/providers/savings.js';
import { TestAgentRuntime } from '../../../../packages/agent-core/test/test-agent-runtime.js';

const encoder = new TextEncoder();
const NOW = new Date('2026-03-31T12:00:00Z');
const OLD = '2026-03-01T00:00:00.000Z';
const writer = (digit: number) => `${String(digit).repeat(8)}-${String(digit).repeat(4)}-4${String(digit).repeat(3)}-8${String(digit).repeat(3)}-${String(digit).repeat(12)}`;
const A = writer(1); const B = writer(2); const C = writer(3); const D = writer(4);
const ARCHIVE_ID = '99999999-9999-4999-8999-999999999999';

function bucket(day: string, costUsd: number, producerId = 'optimizer'): SavingsBucket {
  return { day, sessionId: 's', projectKey: 'p', producerId, category: 'other', basis: { kind: 'observed-comparison', method: 'test' },
    calls: 1, baseline: { costUsd, priceSource: 'producer-reported' }, actual: { costUsd: 0, priceSource: 'producer-reported' } };
}

async function writeSnapshot(storage: AgentRuntimeStorage, writerId: string, sequence: number, buckets: readonly SavingsBucket[], updatedAt = OLD): Promise<void> {
  await storage.mkdir(`savings/v1/writers/${writerId}`, { recursive: true });
  await storage.writeFile(`savings/v1/writers/${writerId}/${sequence}.json`, encoder.encode(JSON.stringify({ version: 1, writerId, sequence, updatedAt, buckets })));
}

async function writeArchive(storage: AgentRuntimeStorage, name: string, writers: ReadonlyArray<{ writerId: string; sequence: number; buckets: readonly SavingsBucket[] }>): Promise<void> {
  await storage.mkdir('savings/v1/archive', { recursive: true });
  await storage.writeFile(`savings/v1/archive/${name}`, encoder.encode(JSON.stringify({ version: 1, kind: 'archive', createdAt: OLD,
    writers: writers.map((entry) => ({ ...entry, updatedAt: OLD })) })));
}

function counting(storage: AgentRuntimeStorage, gate?: Promise<void>) {
  const listed: Array<AbortSignal | undefined> = []; const read: string[] = [];
  const wrapped: AgentRuntimeStorage = { ...storage,
    async listFiles(path, options) { listed.push(options?.signal); await gate; return storage.listFiles(path, options); },
    async readFile(path, options) { read.push(path); return storage.readFile(path, options); } };
  return { storage: wrapped, listed, read };
}

const roots: string[] = [];
afterEach(async () => { await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true }))); });

async function hostRuntime(): Promise<{ runtime: HostAgentRuntime; agentRoot: string }> {
  const root = await mkdtemp(join(tmpdir(), 'felan-savings-archive-'));
  roots.push(root);
  const sessionStorageRoot = join(root, 'session'); const agentStorageRoot = join(root, 'agent');
  await Promise.all([mkdir(sessionStorageRoot, { recursive: true }), mkdir(agentStorageRoot, { recursive: true })]);
  return { runtime: new HostAgentRuntime(root, { sessionStorageRoot, agentStorageRoot, agentDir: root, pathAccess: 'host' }), agentRoot: agentStorageRoot };
}

const reader = (runtime: TestAgentRuntime | HostAgentRuntime) => new SavingsService({ runtime, rootSessionId: 's', projectKey: 'p', writerId: writer(8) });
const totals = async (runtime: TestAgentRuntime | HostAgentRuntime, from?: Date, to?: Date) => {
  const report = await reader(runtime).query({ scope: 'all', ...(from ? { from } : {}), ...(to ? { to } : {}) });
  return { calls: report.calls, savedCostUsd: report.savedCostUsd, diagnostics: report.diagnostics };
};
const march = [new Date('2026-03-01T00:00:00Z'), new Date('2026-03-31T23:59:59Z')] as const;

describe('SavingsUsageCache', () => {
  it('reuses a shared result within the TTL and rescans after it', async () => {
    const runtime = new TestAgentRuntime();
    await writeSnapshot(runtime.storage('agent'), A, 1, [bucket('2026-03-10', 2)]);
    let now = 0;
    const cache = new SavingsUsageCache({ ttlMs: 30_000, now: () => now });
    const { storage, listed } = counting(runtime.storage('agent'));
    await expect(cache.query(storage, ...march)).resolves.toEqual({ savedCostUsd: 2, hasUnpricedMeasurements: false });
    await writeSnapshot(runtime.storage('agent'), A, 2, [bucket('2026-03-10', 5)]);
    now = 29_999;
    await expect(cache.query(storage, ...march)).resolves.toMatchObject({ savedCostUsd: 2 });
    expect(listed).toHaveLength(1);
    now = 30_000;
    await expect(cache.query(storage, ...march)).resolves.toMatchObject({ savedCostUsd: 5 });
    expect(listed).toHaveLength(2);
  });

  it('coalesces concurrent callers into one scan', async () => {
    const runtime = new TestAgentRuntime();
    await writeSnapshot(runtime.storage('agent'), A, 1, [bucket('2026-03-10', 2)]);
    const { storage, listed } = counting(runtime.storage('agent'));
    const cache = new SavingsUsageCache();
    const results = await Promise.all([cache.query(storage, ...march), cache.query(storage, ...march), cache.query(storage, ...march)]);
    expect(results.map(({ savedCostUsd }) => savedCostUsd)).toEqual([2, 2, 2]);
    expect(listed).toHaveLength(1);
  });

  it('keeps the scan for remaining waiters when one aborts', async () => {
    const runtime = new TestAgentRuntime();
    await writeSnapshot(runtime.storage('agent'), A, 1, [bucket('2026-03-10', 2)]);
    let release!: () => void;
    const { storage, listed } = counting(runtime.storage('agent'), new Promise<void>((resolve) => { release = resolve; }));
    const cache = new SavingsUsageCache();
    const first = new AbortController();
    const aborted = cache.query(storage, ...march, first.signal);
    const kept = cache.query(storage, ...march, new AbortController().signal);
    await Promise.resolve();
    first.abort(new Error('caller left'));
    await expect(aborted).rejects.toThrow('caller left');
    expect(listed[0]?.aborted).toBe(false);
    release();
    await expect(kept).resolves.toMatchObject({ savedCostUsd: 2 });
    expect(listed).toHaveLength(1);
  });

  it('cancels the scan without caching when every waiter aborts', async () => {
    const runtime = new TestAgentRuntime();
    await writeSnapshot(runtime.storage('agent'), A, 1, [bucket('2026-03-10', 2)]);
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });
    const { storage, listed } = counting(runtime.storage('agent'), gate);
    const cache = new SavingsUsageCache();
    const callers = [new AbortController(), new AbortController()];
    const queries = callers.map((caller) => cache.query(storage, ...march, caller.signal));
    await Promise.resolve();
    for (const caller of callers) caller.abort(new Error('caller left'));
    await Promise.all(queries.map((query) => expect(query).rejects.toThrow('caller left')));
    expect(listed[0]?.aborted).toBe(true);
    release();
    await new Promise((resolve) => setTimeout(resolve, 0));
    await expect(cache.query(storage, ...march)).resolves.toMatchObject({ savedCostUsd: 2 });
    expect(listed).toHaveLength(2);
  });
});

describe('savings archives', () => {
  it('counts each writer once at its highest sequence across live generations and archives', async () => {
    const runtime = new TestAgentRuntime();
    const storage = runtime.storage('agent');
    await writeArchive(storage, `2026-03-01_2026-03-02_${ARCHIVE_ID}.json`, [
      { writerId: A, sequence: 3, buckets: [bucket('2026-03-01', 1)] },
      { writerId: B, sequence: 2, buckets: [bucket('2026-03-01', 10, 'other')] },
      { writerId: C, sequence: 4, buckets: [bucket('2026-03-02', 100, 'third')] },
    ]);
    await writeArchive(storage, `2026-03-01_2026-03-02_${writer(7)}.json`, [{ writerId: C, sequence: 4, buckets: [bucket('2026-03-02', 100, 'third')] }]);
    await writeSnapshot(storage, B, 2, [bucket('2026-03-01', 10, 'other')]);
    await writeSnapshot(storage, A, 5, [bucket('2026-03-01', 1), bucket('2026-03-03', 4)]);
    const report = await totals(runtime);
    expect(report).toEqual({ calls: 4, savedCostUsd: 115, diagnostics: [] });
  });

  it('rejects an invalid archive, and skips only the entries of an archive whose bucket days fall outside its filename range', async () => {
    const runtime = new TestAgentRuntime();
    const storage = runtime.storage('agent');
    await storage.mkdir('savings/v1/archive', { recursive: true });
    await storage.writeFile(`savings/v1/archive/2026-03-01_2026-03-01_${ARCHIVE_ID}.json`, encoder.encode('{broken'));
    await writeArchive(storage, `2026-03-01_2026-03-01_${writer(7)}.json`, [
      { writerId: A, sequence: 1, buckets: [bucket('2026-03-20', 1)] },
      { writerId: C, sequence: 1, buckets: [bucket('2026-03-01', 3, 'third')] },
    ]);
    await writeSnapshot(storage, B, 1, [bucket('2026-03-01', 2)]);
    const report = await totals(runtime);
    expect(report.savedCostUsd).toBe(5);
    expect([...report.diagnostics].sort()).toEqual([
      `Savings archive archive/2026-03-01_2026-03-01_${writer(7)}.json had 1 invalid writer entry, skipped`,
      `Savings archive archive/2026-03-01_2026-03-01_${ARCHIVE_ID}.json was invalid and was skipped`,
    ]);
  });

  it('skips archive files outside the queried day range without reading them', async () => {
    const runtime = new TestAgentRuntime();
    await writeArchive(runtime.storage('agent'), `2026-01-01_2026-01-31_${ARCHIVE_ID}.json`, [{ writerId: A, sequence: 1, buckets: [bucket('2026-01-05', 1)] }]);
    await writeArchive(runtime.storage('agent'), `2026-03-01_2026-03-31_${writer(7)}.json`, [{ writerId: B, sequence: 1, buckets: [bucket('2026-03-05', 2)] }]);
    const { storage, read } = counting(runtime.storage('agent'));
    await expect(new SavingsUsageCache().query(storage, ...march)).resolves.toMatchObject({ savedCostUsd: 2 });
    expect(read).toEqual([`savings/v1/archive/2026-03-01_2026-03-31_${writer(7)}.json`]);
  });
});

describe('compactSavings', () => {
  it('keeps a generation published between an empty directory listing and removal', async () => {
    const { runtime, agentRoot } = await hostRuntime();
    const raw = runtime.storage('agent');
    const directory = `savings/v1/writers/${A}`;
    await writeSnapshot(raw, A, 1, []);
    let published = false;
    const storage: AgentRuntimeStorage = { ...raw,
      async listFiles(path, options) {
        const files = await raw.listFiles(path, options);
        if (path === directory && files.length === 0) {
          await writeSnapshot(raw, A, 2, [bucket('2026-03-30', 2)], NOW.toISOString());
          published = true;
        }
        return files;
      } };

    const result = await compactSavings(storage, { now: NOW });
    expect(published).toBe(true);
    expect(await readdir(join(agentRoot, directory))).toEqual(['2.json']);
    expect(result.removedWriters).toBe(0);
    expect(await totals(runtime)).toEqual({ calls: 1, savedCostUsd: 2, diagnostics: [] });
  });

  it('folds inactive writers into archives without changing totals and is idempotent', async () => {
    const { runtime, agentRoot } = await hostRuntime();
    const storage = runtime.storage('agent');
    await writeSnapshot(storage, A, 1, [bucket('2026-02-01', 1)]);
    await writeSnapshot(storage, A, 2, [bucket('2026-02-01', 1), bucket('2026-02-03', 2)]);
    await writeSnapshot(storage, B, 1, []);
    await writeSnapshot(storage, C, 7, [bucket('2026-03-30', 4)], '2026-03-30T00:00:00.000Z');
    await storage.mkdir(`savings/v1/writers/${D}`, { recursive: true });
    await storage.writeFile(`savings/v1/writers/${D}/1.json`, encoder.encode('{broken'));
    const before = await totals(runtime);
    const beforeMarch = await totals(runtime, ...march);
    expect(before).toMatchObject({ calls: 3, savedCostUsd: 7 });

    await expect(compactSavings(storage, { now: NOW })).resolves.toEqual({ archivedWriters: 2, archiveFiles: 1, removedWriters: 2 });
    expect((await readdir(join(agentRoot, 'savings/v1/writers'))).sort()).toEqual([C, D]);
    const archives = await readdir(join(agentRoot, 'savings/v1/archive'));
    expect(archives).toEqual([expect.stringMatching(/^2026-02-01_2026-02-03_[a-f0-9-]{36}\.json$/u)]);
    expect(await totals(runtime)).toEqual(before);
    expect(await totals(runtime, ...march)).toEqual(beforeMarch);

    await expect(compactSavings(storage, { now: NOW })).resolves.toEqual({ archivedWriters: 0, archiveFiles: 0, removedWriters: 0 });
    expect(await readdir(join(agentRoot, 'savings/v1/archive'))).toEqual(archives);
    expect(await totals(runtime)).toEqual(before);
  });

  it('lets a writer that resumes after archiving supersede its archived entry', async () => {
    const { runtime } = await hostRuntime();
    const storage = runtime.storage('agent');
    await writeSnapshot(storage, A, 1, [bucket('2026-02-01', 1)]);
    await compactSavings(storage, { now: NOW });
    await writeSnapshot(storage, A, 2, [bucket('2026-02-01', 1), bucket('2026-03-30', 2)], NOW.toISOString());
    expect(await totals(runtime)).toEqual({ calls: 2, savedCostUsd: 3, diagnostics: [] });
  });

  it('compacts with legacy storage that has no empty-directory operation', async () => {
    const { runtime, agentRoot } = await hostRuntime();
    const storage = { ...runtime.storage('agent') };
    delete storage.removeEmptyDirectory;
    await writeSnapshot(storage, A, 1, []);
    await expect(compactSavings(storage, { now: NOW })).resolves.toEqual({ archivedWriters: 1, archiveFiles: 0, removedWriters: 1 });
    expect(await readdir(join(agentRoot, 'savings/v1/writers'))).toEqual([]);
  });

  it('starts a shared scan only after an in-flight compaction of the same storage ends', async () => {
    const { runtime } = await hostRuntime();
    const raw = runtime.storage('agent');
    await writeSnapshot(raw, A, 1, [bucket('2026-02-01', 1)]);
    let release!: () => void; const gate = new Promise<void>((resolve) => { release = resolve; });
    let removing = false; const listed: string[] = [];
    const storage: AgentRuntimeStorage = { ...raw,
      async listFiles(path, options) { listed.push(path); return raw.listFiles(path, options); },
      async remove(path, options) { removing = true; await gate; return raw.remove(path, options); } };
    const cache = new SavingsUsageCache({ now: () => NOW.getTime() });
    const compaction = cache.compactInBackground(storage, new AbortController().signal)!;
    await vi.waitFor(() => expect(removing).toBe(true));
    const scans = listed.length;
    const query = cache.query(storage, new Date('2026-02-01'), new Date('2026-02-28'));
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(listed).toHaveLength(scans);
    release(); await compaction;
    await expect(query).resolves.toEqual({ savedCostUsd: 1, hasUnpricedMeasurements: false });
  });

  it('runs from the provider in the background after a query', async () => {
    const { runtime, agentRoot } = await hostRuntime();
    await writeSnapshot(runtime.storage('agent'), A, 1, [bucket('2025-01-01', 1)]);
    const instance = await savings.create({ runtime, rootSessionId: 'root', signal: new AbortController().signal } as unknown as ProviderSessionContext);
    const service = instance.implementations.find((row) => row.contract === USAGE_SERVICE)!.value as UsageService;
    await instance.activate!();
    await expect(service.querySavings({ from: new Date('2025-01-01'), to: new Date('2025-01-02') })).resolves.toEqual({ savedCostUsd: 1, hasUnpricedMeasurements: false });
    await vi.waitFor(async () => expect(await readdir(join(agentRoot, 'savings/v1/writers'))).toEqual([]));
    expect(await readdir(join(agentRoot, 'savings/v1/archive'))).toHaveLength(1);
    await instance.settle!('drain');
    await expect(service.querySavings({ from: new Date('2025-01-01'), to: new Date('2025-01-02') })).rejects.toThrow('inactive');
    await instance.dispose();
  });

  it('stops a provider compaction on settle without changing totals', async () => {
    const { runtime, agentRoot } = await hostRuntime();
    const raw = runtime.storage('agent');
    await writeSnapshot(raw, A, 1, [bucket('2025-01-01', 1)]);
    await writeSnapshot(raw, B, 1, [bucket('2025-01-02', 2)]);
    const before = await totals(runtime);
    let release!: () => void; const gate = new Promise<void>((resolve) => { release = resolve; });
    let removals = 0;
    const storage: AgentRuntimeStorage = { ...raw, async remove(path, options) { removals++; await gate; return raw.remove(path, options); } };
    const instance = await savings.create({ runtime: { storage: () => storage, logger: createSilentLogger() }, rootSessionId: 'root',
      signal: new AbortController().signal } as unknown as ProviderSessionContext);
    const service = instance.implementations.find((row) => row.contract === USAGE_SERVICE)!.value as UsageService;
    await instance.activate!();
    await service.querySavings({ from: new Date('2025-01-01'), to: new Date('2025-01-02') });
    await vi.waitFor(() => expect(removals).toBe(1));
    const settling = instance.settle!('drain');
    release(); await settling;
    expect(await readdir(join(agentRoot, 'savings/v1/writers'))).toHaveLength(1);
    expect(await totals(runtime)).toEqual(before);
    await instance.dispose();
  });
});

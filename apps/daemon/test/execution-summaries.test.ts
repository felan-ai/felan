import * as fs from 'node:fs';
import * as fsPromises from 'node:fs/promises';
import { readFile, stat, truncate, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { deferred, fixtures, requestId } from './fixtures/registry.js';
import { summaryFixture } from './fixtures/execution-summaries.js';
import { ExecutionSummaryCache } from '../src/daemon/execution-summary-cache.js';

vi.mock('node:fs', async original => {
  const actual = await original<typeof fs>();
  return { ...actual, readFileSync: vi.fn(actual.readFileSync) };
});
vi.mock('node:fs/promises', async original => {
  const actual = await original<typeof fsPromises>();
  return { ...actual, open: vi.fn(actual.open) };
});

afterEach(async () => { vi.restoreAllMocks(); for (const cleanup of fixtures.splice(0)) await cleanup(); });

describe('retained execution summaries', () => {
  it('loads lazily and lists after a restart without reading the child transcripts', async () => {
    const f = await summaryFixture(3);
    const reads = vi.spyOn(fs, 'readFileSync');
    const first = f.host.listExecutions(); await f.host.settle(); reads.mockClear();
    const restarted = f.restart();
    expect(reads).not.toHaveBeenCalled();
    expect(await readFile(f.cachePath, 'utf8')).not.toContain('"piPath"');
    expect(restarted.listExecutions()).toEqual(first);
    expect(reads.mock.calls.filter(([path]) => typeof path === 'string' && path.endsWith('.jsonl'))).toHaveLength(0);
    await restarted.settle();
  });

  it('batches a listing into one private atomic cache file without rewriting a warm listing', async () => {
    const f = await summaryFixture(10);
    f.host.listExecutions();
    expect(fs.existsSync(f.cachePath)).toBe(false);
    await f.host.settle();
    const first = await stat(f.cachePath);
    expect(JSON.parse(await readFile(f.cachePath, 'utf8')).entries).toHaveLength(10);
    if (process.platform !== 'win32') expect(first.mode & 0o777).toBe(0o600);
    f.host.listExecutions(); await f.host.settle();
    expect((await stat(f.cachePath)).mtimeMs).toBe(first.mtimeMs);
  });

  it('re-reads a changed transcript and invalidates a changed execution version', async () => {
    const f = await summaryFixture(); const first = f.host.listExecutions()[0]!; await f.host.settle();
    const row = f.store.sessionMetadata(first.sessionId);
    await writeFile(row.piPath, (await readFile(row.piPath, 'utf8')).replace('last', 'changed result'));
    const reads = vi.spyOn(fs, 'readFileSync'); const restarted = f.restart();
    expect(restarted.listExecutions()[0]?.result).toBe('changed result');
    expect(reads.mock.calls.some(([path]) => path === row.piPath)).toBe(true);
    reads.mockClear();
    f.store.updateSession(row.id, { execution: { ...row.execution!, outcome: 'failed' } });
    expect(restarted.listExecutions()[0]?.result).toBeUndefined();
    expect(reads.mock.calls.some(([path]) => path === row.piPath)).toBe(true);
    await restarted.settle();
  });

  it.each(['corrupt', 'namespace', 'agentDir', 'format', 'oversized'])('ignores a %s cache', async kind => {
    const f = await summaryFixture(); const expected = f.host.listExecutions(); await f.host.settle();
    const cache = JSON.parse(await readFile(f.cachePath, 'utf8'));
    if (kind === 'namespace') cache.namespace = 'foreign';
    if (kind === 'agentDir') cache.agentDir = '/foreign';
    if (kind === 'format') cache.format = 99;
    await writeFile(f.cachePath, kind === 'corrupt' ? '{broken' : kind === 'oversized' ? ' '.repeat(4 * 1024 * 1024 + 1) : JSON.stringify(cache));
    const reads = vi.spyOn(fs, 'readFileSync'); const restarted = f.restart();
    expect(restarted.listExecutions()).toEqual(expected);
    expect(reads.mock.calls.some(([path]) => path === f.store.sessionMetadata(expected[0]!.sessionId).piPath)).toBe(true);
    await restarted.settle();
  });

  it('matches full parsing for mixed entries and a tool string that quotes an assistant role', async () => {
    const f = await summaryFixture(); const row = f.host.listExecutions()[0]!;
    const entries = (await readFile(f.store.sessionMetadata(row.sessionId).piPath, 'utf8')).trim().split('\n').map(line => JSON.parse(line)).slice(1);
    const messages = entries.filter(entry => entry.type === 'message' && entry.message.role === 'assistant');
    const last = messages.filter(entry => entry.timestamp <= row.completedAt!).at(-1).message;
    expect(row.result).toBe(last.content.filter((part: { type: string }) => part.type === 'text').map((part: { text: string }) => part.text).join('\n'));
    expect(row.usage).toEqual(messages.reduce((usage, entry) => {
      for (const key of ['input', 'output', 'cacheRead', 'cacheWrite', 'cacheWrite1h']) usage[key] += entry.message.usage[key] ?? 0;
      usage.cost += entry.message.usage.cost.total; return usage;
    }, { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, cacheWrite1h: 0, cost: 0 }));
    await f.host.settle();
  });

  it('preserves escaped assistant roles and names', async () => {
    const f = await summaryFixture(); const row = f.store.sessionMetadatas(f.root).find(row => row.execution)!;
    await writeFile(row.piPath, (await readFile(row.piPath, 'utf8')).replaceAll('"role":"assistant"', '"r\\u006fle":"ass\\u0069stant"'));
    expect(f.host.listExecutions()[0]).toMatchObject({ result: 'last', usage: { input: 5 } });
    await f.host.settle();
  });

  it.each(['null', '5', '"text"', '{"type":"message",broken}', '{"x":[1,]}', '{"x":truefalse}', '{"x":"bad\tstring"}', '{"x":01}', '{"x":1} {}', '{}\u00a0',
    '{"type":"message","message":{"role":"assistant","content":[],"usage":null}}',
    '{"type":"message","message":{"role":"assistant","content":[{"type":"text","text":4}],"usage":{}}}'])('rejects invalid retained entry %s', async entry => {
    const f = await summaryFixture(); const row = f.store.sessionMetadatas(f.root).find(row => row.execution)!;
    await writeFile(row.piPath, await readFile(row.piPath, 'utf8') + entry + '\n');
    expect(f.host.listExecutions()[0]).not.toHaveProperty('usage');
    expect(f.host.listExecutions()[0]).not.toHaveProperty('result');
    await f.host.settle();
  });

  it('enforces the 64 MiB bound before reading or using a summary', async () => {
    const f = await summaryFixture(); const row = f.host.listExecutions()[0]!; await f.host.settle();
    const path = f.store.sessionMetadata(row.sessionId).piPath;
    await truncate(path, 64 * 1024 * 1024 + 1);
    const reads = vi.spyOn(fs, 'readFileSync'); reads.mockClear();
    expect(f.restart().listExecutions()[0]).not.toHaveProperty('usage');
    expect(reads.mock.calls.some(([file]) => file === path)).toBe(false);
  });

  it('never truncates a result too large for a cache entry', async () => {
    const f = await summaryFixture(); const row = f.store.sessionMetadatas(f.root).find(row => row.execution)!;
    const result = 'complete result '.repeat(30_000);
    await writeFile(row.piPath, (await readFile(row.piPath, 'utf8')).replace('last', result));
    expect(f.host.listExecutions()[0]?.result).toBe(result); await f.host.settle();
    const reads = vi.spyOn(fs, 'readFileSync'); reads.mockClear(); const restarted = f.restart();
    expect(restarted.listExecutions()[0]?.result).toBe(result);
    expect(reads.mock.calls.some(([path]) => path === row.piPath)).toBe(true);
    await restarted.settle();
  });

  it('bounds cache entries and bytes by evicting whole summaries', async () => {
    const f = await summaryFixture(); const base = f.store.sessionMetadatas(f.root).find(row => row.execution)!;
    const rows = new Map(Array.from({ length: 2050 }, (_, index) => {
      const id = `child-${index}`; return [id, { ...base, id, piPath: join(f.owner.target.agentDir, `${id}.jsonl`) }] as const;
    }));
    vi.spyOn(f.store, 'findSessionMetadata').mockImplementation(id => rows.get(id));
    const cache = new ExecutionSummaryCache(f.registry);
    for (const row of rows.values()) cache.set(row.piPath, '1:2:completed:date', row.id, { result: 'small' });
    await cache.settle();
    let data = JSON.parse(await readFile(f.cachePath, 'utf8'));
    expect(data.entries).toHaveLength(2048);
    expect(cache.get(rows.get('child-0')!.piPath, '1:2:completed:date', 'child-0')).toBeUndefined();
    for (const row of [...rows.values()].slice(0, 32)) cache.set(row.piPath, '1:2:completed:date', row.id, { result: 'x'.repeat(200 * 1024) });
    await cache.settle();
    data = JSON.parse(await readFile(f.cachePath, 'utf8'));
    expect((await stat(f.cachePath)).size).toBeLessThanOrEqual(4 * 1024 * 1024);
    expect(data.entries.length).toBeLessThan(32);
    expect(data.entries.every((entry: { summary: { result: string } }) => entry.summary.result.length === 200 * 1024)).toBe(true);
    const restarted = new ExecutionSummaryCache(f.registry);
    expect(restarted.get(rows.get('child-31')!.piPath, '1:2:completed:date', 'child-31')?.result).toHaveLength(200 * 1024);
  });

  it('drops deleted sessions and their children on canonical deletion without another listing', async () => {
    const f = await summaryFixture(3); f.host.listExecutions(); await f.host.settle();
    const id = requestId();
    f.store.admit({ v: 1, id, op: 'session.delete', session: f.root, params: {} }, 'client');
    await f.registry.deleteAdmitted(id, f.root); await f.host.settle();
    expect(JSON.parse(await readFile(f.cachePath, 'utf8')).entries).toEqual([]);
  });

  it('prunes deleted entries when first loaded after a restart', async () => {
    const f = await summaryFixture(3); f.host.listExecutions(); await f.host.settle();
    const stale = await readFile(f.cachePath, 'utf8');
    const id = requestId(); f.store.admit({ v: 1, id, op: 'session.delete', session: f.root, params: {} }, 'client');
    await f.registry.deleteAdmitted(id, f.root); await f.host.settle();
    await writeFile(f.cachePath, stale);
    const cache = new ExecutionSummaryCache(f.createRegistry());
    expect(cache.get('/missing', '1', 'missing')).toBeUndefined(); await cache.settle();
    expect(JSON.parse(await readFile(f.cachePath, 'utf8')).entries).toEqual([]);
  });

  it('drops cached results when a restarted registry deletes an unloaded root without listing it', async () => {
    const f = await summaryFixture(3); f.host.listExecutions(); await f.host.settle();
    const restarted = f.createRegistry();
    const id = requestId(); f.store.admit({ v: 1, id, op: 'session.delete', session: f.root, params: {} }, 'client');
    await restarted.deleteAdmitted(id, f.root); await restarted.shutdown();
    expect(JSON.parse(await readFile(f.cachePath, 'utf8')).entries).toEqual([]);
  });

  it('reschedules a deletion that races an in-flight batch write', async () => {
    const f = await summaryFixture(3); const entered = deferred(); const release = deferred(); const replacement = deferred();
    f.releases.add(release.resolve);
    const actual = await vi.importActual<typeof fsPromises>('node:fs/promises');
    const opens = vi.mocked(fsPromises.open);
    opens.mockImplementationOnce(async (...args) => {
      const file = await actual.open(...args); const close = file.close.bind(file);
      vi.spyOn(file, 'close').mockImplementationOnce(async () => { entered.resolve(); await release.promise; await close(); });
      return file;
    }).mockImplementationOnce(async (...args) => { replacement.resolve(); return actual.open(...args); });
    f.host.listExecutions(); await entered.promise;
    const id = requestId(); f.store.admit({ v: 1, id, op: 'session.delete', session: f.root, params: {} }, 'client');
    await f.registry.deleteAdmitted(id, f.root); release.resolve();
    await replacement.promise; await f.host.settle();
    expect(JSON.parse(await readFile(f.cachePath, 'utf8')).entries).toEqual([]);
  });
});

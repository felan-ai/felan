import { createHash, randomUUID } from 'node:crypto';
import { closeSync, constants, fstatSync, openSync, readSync } from 'node:fs';
import { open, unlink } from 'node:fs/promises';
import { join } from 'node:path';
import type { ExecutionRecord } from './executions.js';
import type { SessionRegistry } from './registry.js';
import { replaceFile } from './durability.js';
import { assertPrivatePath } from './native-ownership.js';
import { assertPathIdentity, pinPathAncestry } from './target.js';

export interface ExecutionSummary { readonly usage?: NonNullable<ExecutionRecord['usage']>; readonly result?: string }
interface Entry { key: string; version: string; id: string; summary: ExecutionSummary }
interface StoredEntry { entry: Entry; json: string; bytes: number }
const MAX_ENTRIES = 2048;
const MAX_BYTES = 4 * 1024 * 1024;
const MAX_ENTRY_BYTES = 256 * 1024;
const keyOf = (path: string): string => createHash('sha256').update(path).digest('hex');
const caches = new WeakMap<SessionRegistry, ExecutionSummaryCache>();

export function executionSummaryCache(registry: SessionRegistry): ExecutionSummaryCache {
  let cache = caches.get(registry);
  if (!cache) { cache = new ExecutionSummaryCache(registry); caches.set(registry, cache); }
  return cache;
}

export class ExecutionSummaryCache {
  private readonly entries = new Map<string, StoredEntry>();
  private loaded = false;
  private generation = 0;
  private saved = 0;
  private bytes = 0;
  private pending: Promise<void> | undefined;
  private readonly path: string;
  private readonly prefix: string;

  constructor(private readonly registry: SessionRegistry) {
    const { owner } = registry.options;
    this.path = join(owner.target.agentDir, 'execution-summaries.json');
    this.prefix = JSON.stringify({ format: 1, namespace: owner.target.namespaceId, agentDir: owner.target.agentDir, entries: [] }).slice(0, -2);
    registry.observe(() => {}, id => {
      if (registry.options.store.findSessionMetadata(id)?.deletedAt === undefined) return;
      this.load(); this.prune(); this.schedule();
    });
  }

  get(path: string, version: string, id: string): ExecutionSummary | undefined {
    this.load();
    const stored = this.entries.get(keyOf(path));
    return stored?.entry.version === version && stored.entry.id === id ? stored.entry.summary : undefined;
  }
  set(path: string, version: string, id: string, summary: ExecutionSummary): void {
    this.load();
    const key = keyOf(path);
    this.drop(key);
    if (summary.result !== undefined && Buffer.byteLength(summary.result) > MAX_ENTRY_BYTES) return;
    const entry = { key, version, id, summary }; const json = JSON.stringify(entry); const bytes = Buffer.byteLength(json) + 1;
    if (bytes > MAX_ENTRY_BYTES) return;
    this.entries.set(key, { entry, json, bytes }); this.bytes += bytes; this.generation++;
    while (this.entries.size > MAX_ENTRIES || this.bytes + Buffer.byteLength(this.prefix) + 2 > MAX_BYTES) this.drop(this.entries.keys().next().value!);
  }
  schedule(): void {
    if (this.pending || this.generation === this.saved) return;
    this.pending = new Promise<void>(resolve => setImmediate(resolve)).then(() => this.save()).finally(() => { this.pending = undefined; this.schedule(); });
  }
  async settle(): Promise<void> {
    this.schedule();
    while (this.pending) { await this.pending; this.schedule(); }
  }
  private drop(key: string): void {
    const stored = this.entries.get(key);
    if (stored) { this.bytes -= stored.bytes; this.entries.delete(key); this.generation++; }
  }
  private prune(): void {
    for (const [key, { entry }] of this.entries) {
      const row = this.registry.options.store.findSessionMetadata(entry.id);
      if (!row || row.deletedAt !== undefined || keyOf(row.piPath) !== key || !row.execution) this.drop(key);
    }
  }
  private guard(): () => void {
    const { owner } = this.registry.options;
    owner.assertCurrent();
    if (owner.assertOwnsPath(this.path) !== this.path) throw new Error('Redirected execution summary cache');
    const pins = pinPathAncestry(owner.target.agentDir);
    return () => {
      owner.assertCurrent();
      for (const pin of pins) assertPathIdentity(pin);
      if (owner.assertOwnsPath(this.path) !== this.path) throw new Error('Redirected execution summary cache');
    };
  }
  private load(): void {
    if (this.loaded) return;
    this.loaded = true;
    try {
      const check = this.guard();
      const fd = openSync(this.path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
      let value: unknown;
      try {
        const info = fstatSync(fd, { bigint: true });
        assertPrivatePath(this.path, info, this.registry.options.owner.target.principal, 'file');
        if (info.size > BigInt(MAX_BYTES)) return;
        const data = Buffer.alloc(Number(info.size) + 1); let length = 0;
        while (length < data.length) {
          const count = readSync(fd, data, length, data.length - length, length);
          if (!count) break;
          length += count;
        }
        check();
        if (length > MAX_BYTES) return;
        value = JSON.parse(data.toString('utf8', 0, length));
      } finally { closeSync(fd); }
      if (!value || typeof value !== 'object') return;
      const cache = value as Record<string, unknown>; const { target } = this.registry.options.owner;
      if (cache.format !== 1 || cache.namespace !== target.namespaceId || cache.agentDir !== target.agentDir || !Array.isArray(cache.entries)
        || cache.entries.length > MAX_ENTRIES || !cache.entries.every(validEntry)) return;
      const entries = cache.entries.map(entry => { const json = JSON.stringify(entry); return { entry, json, bytes: Buffer.byteLength(json) + 1 }; });
      if (entries.some(stored => stored.bytes > MAX_ENTRY_BYTES)) return;
      for (const stored of entries) { this.drop(stored.entry.key); this.entries.set(stored.entry.key, stored); this.bytes += stored.bytes; }
      this.prune();
    } catch { this.entries.clear(); this.bytes = 0; }
  }
  private async save(): Promise<void> {
    let temporary: string | undefined;
    let generation = this.generation;
    try {
      const check = this.guard(); this.prune();
      generation = this.generation;
      const data = this.prefix + [...this.entries.values()].map(stored => stored.json).join(',') + ']}';
      if (Buffer.byteLength(data) > MAX_BYTES) { this.saved = generation; return; }
      temporary = `${this.path}.${randomUUID()}.tmp`;
      check();
      const file = await open(temporary, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o600);
      try {
        check();
        if (process.platform === 'win32') assertPrivatePath(temporary, await file.stat({ bigint: true }), this.registry.options.owner.target.principal, 'file');
        await file.writeFile(data);
      } finally { await file.close(); }
      check();
      if (generation !== this.generation) return;
      replaceFile(temporary, this.path); temporary = undefined; this.saved = generation;
    } catch { this.saved = generation; }
    finally {
      if (temporary) { try { const check = this.guard(); check(); await unlink(temporary); } catch {} }
    }
  }
}

function validEntry(value: unknown): value is Entry {
  if (!value || typeof value !== 'object') return false;
  const entry = value as Entry;
  if (typeof entry.key !== 'string' || !/^[a-f0-9]{64}$/u.test(entry.key) || typeof entry.version !== 'string' || entry.version.length > 512
    || typeof entry.id !== 'string' || entry.id.length > 128 || !entry.summary || typeof entry.summary !== 'object'
    || entry.summary.result !== undefined && typeof entry.summary.result !== 'string') return false;
  const usage = entry.summary.usage;
  return usage === undefined || !!usage && typeof usage === 'object' && [usage.input, usage.output, usage.cacheRead, usage.cacheWrite, usage.cacheWrite1h, usage.cost]
    .every(value => typeof value === 'number' && Number.isFinite(value));
}

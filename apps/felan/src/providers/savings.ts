import { randomUUID } from 'node:crypto';
import { USAGE_SERVICE, type UsageService } from '@felan-ai/agent-core';
import { defineServiceProvider } from '@felan-ai/daemon/provider';
import type {
  AgentRuntime,
  AgentRuntimeStorage,
  SavingsMeasurement,
  SavingsModelReference,
  SavingsOutcome,
  SavingsReporter,
  SavingsReporterProvider,
  SavingsTokenUsage,
} from '@felan-ai/agent-core';

export default defineServiceProvider({
  scope: 'session',
  provides: [USAGE_SERVICE],
  async create(provider) {
    const storage = provider.runtime.storage('agent');
    const lifetime = new AbortController();
    const background = AbortSignal.any([provider.signal, lifetime.signal]);
    let active = false;
    const pending = new Set<Promise<unknown>>();
    const track = <T>(work: Promise<T>): Promise<T> => {
      pending.add(work);
      void work.then(() => pending.delete(work), () => pending.delete(work));
      return work;
    };
    const drain = async () => { active = false; while (pending.size) await Promise.allSettled([...pending]); };
    const value: UsageService = {
      querySavings({ from, to, signal }) {
        return track((async () => {
          if (!active || provider.signal.aborted) throw new Error('Usage service is inactive.');
          signal?.throwIfAborted();
          if (!(from instanceof Date) || !(to instanceof Date) || !Number.isFinite(from.getTime()) || !Number.isFinite(to.getTime()) || from > to) throw new Error('Invalid savings date range.');
          const totals = await sharedSavingsUsage.query(storage, from, to, signal ? AbortSignal.any([provider.signal, signal]) : provider.signal);
          provider.signal.throwIfAborted(); signal?.throwIfAborted();
          const compaction = active ? sharedSavingsUsage.compactInBackground(storage, background, error =>
            provider.runtime.logger.warn({ component: 'savings', error: errorMessage(error) }, 'Savings compaction failed.')) : undefined;
          if (compaction) track(compaction);
          return { ...totals };
        })());
      },
    };
    return { implementations: [{ contract: USAGE_SERVICE, value }],
      async activate() { provider.signal.throwIfAborted(); active = true; },
      // Compaction is safe to stop at any step and the next query restarts it, so it never delays a settle.
      async settle() { lifetime.abort(); await drain(); },
      async dispose() { lifetime.abort(); await drain(); } };
  },
});

export type {
  SavingsCategory,
  SavingsMeasurement,
  SavingsModelReference,
  SavingsOutcome,
  SavingsReporter,
  SavingsReporterProvider,
  SavingsTokenUsage,
} from '@felan-ai/agent-core';

export interface SavingsPrice {
  readonly model: SavingsModelReference;
  readonly input: number;
  readonly output: number;
  readonly cacheRead: number;
  readonly cacheWrite: number;
  readonly tiers?: readonly SavingsPriceTier[] | undefined;
  readonly fingerprint: string;
}

export interface SavingsPriceTier {
  readonly input: number;
  readonly output: number;
  readonly cacheRead: number;
  readonly cacheWrite: number;
  readonly inputTokensAbove: number;
}

export interface SavingsPriceSource {
  resolveModel(model: SavingsModelReference): SavingsPrice | undefined | Promise<SavingsPrice | undefined>;
}

export interface SavingsServiceOptions {
  readonly runtime: AgentRuntime;
  readonly rootSessionId: string;
  readonly projectKey: string;
  readonly priceSource?: SavingsPriceSource;
  readonly now?: () => Date;
  readonly writerId?: string;
}

export type SavingsScope = 'session' | 'project' | 'all';

export interface SavingsQuery {
  readonly scope?: SavingsScope;
  readonly sessionId?: string;
  readonly projectKey?: string;
  readonly producerId?: string;
  readonly from?: Date;
  readonly to?: Date;
}

export interface SavingsTokenTotals {
  readonly input: number;
  readonly output: number;
  readonly cacheRead: number;
  readonly cacheWrite: number;
  readonly cacheWrite1h: number;
}

export interface SavingsOutcomeTotals {
  readonly costUsd?: number;
  readonly model?: SavingsModelReference;
  readonly tokens?: SavingsTokenTotals;
  readonly priceSource: 'producer-reported' | 'model-catalog' | 'unavailable';
  readonly priceFingerprint?: string;
}

export interface SavingsBucket {
  readonly day: string;
  readonly sessionId: string;
  readonly projectKey: string;
  readonly producerId: string;
  readonly category: SavingsMeasurement['category'];
  readonly operation?: string;
  readonly basis: SavingsMeasurement['basis'];
  readonly tool?: string;
  readonly techniques?: readonly string[];
  readonly calls: number;
  readonly baseline: SavingsOutcomeTotals;
  readonly actual: SavingsOutcomeTotals;
}

export interface SavingsReport {
  readonly scope: SavingsScope;
  readonly bucketCount: number;
  readonly calls: number;
  readonly baselineCostUsd: number;
  readonly actualCostUsd: number;
  readonly savedCostUsd: number;
  readonly hasUnpricedMeasurements: boolean;
  readonly buckets: readonly SavingsBucket[];
  readonly diagnostics: readonly string[];
}

export interface SavingsUsageTotals {
  readonly savedCostUsd: number;
  readonly hasUnpricedMeasurements: boolean;
}

export interface SavingsUsageCacheOptions {
  readonly ttlMs?: number;
  readonly now?: () => number;
}

export interface SavingsCompactionOptions {
  readonly now?: Date;
  readonly inactiveMs?: number;
  readonly signal?: AbortSignal;
}

export interface SavingsCompactionResult {
  readonly archivedWriters: number;
  readonly archiveFiles: number;
  readonly removedWriters: number;
}

interface Snapshot {
  readonly version: 1;
  readonly writerId: string;
  readonly sequence: number;
  readonly updatedAt: string;
  readonly buckets: readonly SavingsBucket[];
}

interface Archive {
  readonly version: 1;
  readonly kind: 'archive';
  readonly createdAt: string;
  readonly writers: readonly unknown[];
}

interface DayRange { readonly from?: string; readonly to?: string }
interface UsageScan { readonly controller: AbortController; readonly promise: Promise<SavingsUsageTotals>; waiters: number }

const ROOT = 'savings/v1';
const WRITER_PATTERN = /^(?:savings\/v1\/)?writers\/([a-f0-9-]{36})\/(\d+)\.json$/u;
const ARCHIVE_PATTERN = /^(?:savings\/v1\/)?archive\/(\d{4}-\d{2}-\d{2})_(\d{4}-\d{2}-\d{2})_[a-f0-9-]{36}\.json$/u;
const DAY_PATTERN = /^\d{4}-\d{2}-\d{2}$/u;
const MAX_BUCKETS = 2_000;
const MAX_SNAPSHOT_BYTES = 2 * 1024 * 1024;
const MAX_ARCHIVE_BYTES = 4 * 1024 * 1024;
const MAX_GENERATIONS = 4;
const MAX_SNAPSHOT_FILES = 10_000;
const DAY_MS = 24 * 60 * 60 * 1000;
const ARCHIVE_AFTER_MS = 7 * DAY_MS;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

export class SavingsUsageCache {
  readonly #ttlMs: number;
  readonly #now: () => number;
  readonly #results = new Map<string, { readonly root: string; readonly at: number; readonly value: SavingsUsageTotals }>();
  readonly #scans = new Map<string, UsageScan>();
  readonly #epochs = new Map<string, number>();
  readonly #compactedAt = new Map<string, number>();
  readonly #compactions = new Map<string, Promise<void>>();

  constructor(options: SavingsUsageCacheOptions = {}) {
    this.#ttlMs = options.ttlMs ?? 30_000;
    this.#now = options.now ?? Date.now;
  }

  query(storage: AgentRuntimeStorage, from: Date, to: Date, signal?: AbortSignal): Promise<SavingsUsageTotals> {
    if (signal?.aborted) return Promise.reject(signal.reason);
    const key = JSON.stringify([storage.root, day(from), day(to)]);
    const cached = this.#results.get(key);
    if (cached && this.#now() - cached.at < this.#ttlMs) return Promise.resolve(cached.value);
    return this.#wait(key, this.#scans.get(key) ?? this.#scan(key, storage, from, to), signal);
  }

  compactInBackground(storage: AgentRuntimeStorage, signal: AbortSignal, onError?: (error: unknown) => void): Promise<void> | undefined {
    const { root } = storage;
    const last = this.#compactedAt.get(root);
    if (signal.aborted || this.#compactions.has(root) || (last !== undefined && this.#now() - last < DAY_MS)) return undefined;
    this.#compactedAt.set(root, this.#now());
    const compaction = compactSavings(storage, { now: new Date(this.#now()), signal })
      .then(() => {}, (error: unknown) => { if (signal.aborted) this.#compactedAt.delete(root); else onError?.(error); })
      .finally(() => { this.#compactions.delete(root); this.#invalidate(root); });
    this.#compactions.set(root, compaction);
    return compaction;
  }

  #scan(key: string, storage: AgentRuntimeStorage, from: Date, to: Date): UsageScan {
    const controller = new AbortController();
    const promise = (async () => {
      // Files move while a compaction runs, so a scan overlapping one could miss writers.
      await this.#compactions.get(storage.root);
      controller.signal.throwIfAborted();
      const epoch = this.#epochs.get(storage.root) ?? 0;
      const { snapshots, diagnostics } = await readSnapshots(storage, { from: day(from), to: day(to) }, controller.signal);
      controller.signal.throwIfAborted();
      const report = buildReport(snapshots.flatMap(({ buckets }) => buckets), { scope: 'all', from, to }, '', '', diagnostics);
      const value = { savedCostUsd: report.savedCostUsd, hasUnpricedMeasurements: report.hasUnpricedMeasurements };
      // A compaction that started during the scan may have hidden writers from it; such a result is returned once but never cached.
      if ((this.#epochs.get(storage.root) ?? 0) === epoch) {
        const now = this.#now();
        for (const [cachedKey, entry] of this.#results) if (now - entry.at >= this.#ttlMs) this.#results.delete(cachedKey);
        this.#results.set(key, { root: storage.root, at: now, value });
      }
      return value;
    })();
    const scan: UsageScan = { controller, promise, waiters: 0 };
    const release = () => { if (this.#scans.get(key) === scan) this.#scans.delete(key); };
    void promise.then(release, release);
    this.#scans.set(key, scan);
    return scan;
  }

  #wait(key: string, scan: UsageScan, signal: AbortSignal | undefined): Promise<SavingsUsageTotals> {
    scan.waiters++;
    return new Promise((resolve, reject) => {
      let done = false;
      const finish = () => {
        if (done) return false;
        done = true; scan.waiters--;
        signal?.removeEventListener('abort', abort);
        return true;
      };
      const abort = () => {
        if (!finish()) return;
        if (scan.waiters === 0) {
          if (this.#scans.get(key) === scan) this.#scans.delete(key);
          scan.controller.abort(signal!.reason);
        }
        reject(signal!.reason);
      };
      signal?.addEventListener('abort', abort, { once: true });
      scan.promise.then((value) => { if (finish()) resolve(value); }, (error: unknown) => { if (finish()) reject(error); });
    });
  }

  #invalidate(root: string): void {
    this.#epochs.set(root, (this.#epochs.get(root) ?? 0) + 1);
    for (const [key, entry] of this.#results) if (entry.root === root) this.#results.delete(key);
  }
}

const sharedSavingsUsage = new SavingsUsageCache();

export async function compactSavings(storage: AgentRuntimeStorage, options: SavingsCompactionOptions = {}): Promise<SavingsCompactionResult> {
  const { signal } = options;
  const now = options.now ?? new Date();
  const cutoff = now.getTime() - (options.inactiveMs ?? ARCHIVE_AFTER_MS);
  let files: string[];
  try { files = await storage.listFiles(ROOT, { recursive: true, pattern: '**/*.json', limit: MAX_SNAPSHOT_FILES + 1, ...(signal ? { signal } : {}) }); } catch (error) {
    signal?.throwIfAborted();
    if (isMissing(error)) return { archivedWriters: 0, archiveFiles: 0, removedWriters: 0 };
    throw error;
  }
  const inactive: Array<{ readonly snapshot: Snapshot; readonly paths: readonly string[] }> = [];
  for (const [writerId, generations] of indexSavingsFiles(files).writers) {
    signal?.throwIfAborted();
    let value: unknown;
    try { value = JSON.parse(decoder.decode(await storage.readFile(generations[0]!.path, { maxBytes: MAX_SNAPSHOT_BYTES }))); } catch { continue; }
    // Only a valid newest generation proves inactivity; an unreadable one may be a write in progress.
    if (!isSnapshot(value) || value.writerId !== writerId || !(Date.parse(value.updatedAt) < cutoff) || !value.buckets.every((bucket) => DAY_PATTERN.test(bucket.day))) continue;
    inactive.push({ snapshot: value, paths: generations.map(({ path }) => path) });
  }
  const archives = archiveFiles(inactive.map(({ snapshot }) => snapshot).filter(({ buckets }) => buckets.length > 0), now.toISOString());
  if (archives.length > 0) await storage.mkdir(`${ROOT}/archive`, { recursive: true });
  for (const { path, bytes } of archives) {
    signal?.throwIfAborted();
    await storage.writeFile(path, bytes);
  }
  let removedWriters = 0;
  for (const { snapshot, paths } of inactive) {
    signal?.throwIfAborted();
    for (const path of paths) await removeIfPresent(storage, path);
    const directory = `${ROOT}/writers/${snapshot.writerId}`;
    let remaining: string[];
    try { remaining = await storage.listFiles(directory, { includeDirectories: true, includeOther: true, limit: 1 }); } catch (error) {
      if (isMissing(error)) continue;
      throw error;
    }
    if (remaining.length === 0) {
      if (storage.removeEmptyDirectory) {
        if (await storage.removeEmptyDirectory(directory)) removedWriters++;
      } else {
        await removeIfPresent(storage, directory, true);
        removedWriters++;
      }
    }
  }
  return { archivedWriters: inactive.length, archiveFiles: archives.length, removedWriters };
}

export class SavingsService implements SavingsReporterProvider {
  readonly #storage: AgentRuntimeStorage;
  readonly #options: SavingsServiceOptions;
  readonly #writerId: string;
  readonly #buckets = new Map<string, SavingsBucket>();
  #sequence = 0;
  #queue = Promise.resolve();
  #pending = 0;
  #persistenceErrors = 0;

  constructor(options: SavingsServiceOptions) {
    this.#options = options;
    this.#storage = options.runtime.storage('agent');
    this.#writerId = options.writerId ?? randomUUID();
    if (!/^[a-f0-9-]{36}$/u.test(this.#writerId)) throw new Error('writerId must be a UUID');
  }

  get rootSessionId(): string { return this.#options.rootSessionId; }
  get projectKey(): string { return this.#options.projectKey; }

  createReporter(producerId: string): SavingsReporter {
    if (!isProducerId(producerId)) throw new Error('producerId must be a bounded identifier');
    return {
      report: (measurement) => this.report(producerId, measurement),
    };
  }

  async report(producerId: string, measurement: SavingsMeasurement): Promise<void> {
    await this.#enqueue(async () => {
      const bucket = await this.#normalize(producerId, measurement);
      const key = bucketKey(bucket);
      const previous = this.#buckets.get(key);
      this.#buckets.set(key, previous ? mergeBuckets(previous, bucket) : bucket);
      while (this.#buckets.size > MAX_BUCKETS) this.#buckets.delete(this.#buckets.keys().next().value!);
      try {
        await this.#persist();
      } catch {
        this.#persistenceErrors += 1;
      }
    });
  }

  async settle(): Promise<void> {
    let queued: Promise<void>;
    do { queued = this.#queue; await queued; } while (queued !== this.#queue);
  }

  hasPendingWork(): boolean { return this.#pending > 0; }

  async query(query: SavingsQuery = {}): Promise<SavingsReport> {
    const { snapshots, diagnostics } = await readSnapshots(this.#storage, {
      ...(query.from === undefined ? {} : { from: day(query.from) }),
      ...(query.to === undefined ? {} : { to: day(query.to) }),
    });
    const all = [
      ...snapshots.filter((snapshot) => snapshot.writerId !== this.#writerId).flatMap((snapshot) => snapshot.buckets),
      ...this.#buckets.values(),
    ];
    if (this.#persistenceErrors > 0) diagnostics.push(`${this.#persistenceErrors} savings writes failed`);
    return buildReport(all, query, this.#options.rootSessionId, this.#options.projectKey, diagnostics);
  }

  async #normalize(producerId: string, measurement: SavingsMeasurement): Promise<SavingsBucket> {
    validateMeasurement(producerId, measurement);
    const baseline = await resolveOutcome(measurement.baseline, this.#options.priceSource);
    const actual = await resolveOutcome(measurement.actual, this.#options.priceSource);
    const now = (this.#options.now ?? (() => new Date()))();
    return {
      day: now.toISOString().slice(0, 10),
      sessionId: this.#options.rootSessionId,
      projectKey: this.#options.projectKey,
      producerId,
      category: measurement.category,
      ...(measurement.operation === undefined ? {} : { operation: measurement.operation }),
      basis: measurement.basis,
      ...(measurement.dimensions?.tool === undefined ? {} : { tool: measurement.dimensions.tool }),
      ...(measurement.dimensions?.techniques === undefined ? {} : { techniques: measurement.dimensions.techniques }),
      calls: measurement.calls ?? 1,
      baseline,
      actual,
    };
  }

  async #persist(): Promise<void> {
    const snapshot: Snapshot = {
      version: 1,
      writerId: this.#writerId,
      sequence: ++this.#sequence,
      updatedAt: new Date().toISOString(),
      buckets: [...this.#buckets.values()],
    };
    const bytes = encoder.encode(JSON.stringify(snapshot));
    if (bytes.byteLength > MAX_SNAPSHOT_BYTES) throw new Error('Savings snapshot exceeds size limit');
    const directory = `${ROOT}/writers/${this.#writerId}`;
    await this.#storage.mkdir(directory, { recursive: true });
    await this.#storage.writeFile(`${directory}/${snapshot.sequence}.json`, bytes);
    const files = await this.#storage.listFiles(directory, { pattern: '*.json' });
    for (const file of files.sort((a, b) => Number.parseInt(a) - Number.parseInt(b)).slice(0, -MAX_GENERATIONS)) {
      await this.#storage.remove(`${directory}/${file}`);
    }
  }

  #enqueue<T>(operation: () => Promise<T>): Promise<T> {
    const previous = this.#queue;
    this.#pending++;
    const current = previous.then(operation).finally(() => { this.#pending--; });
    this.#queue = current.then(() => {}, () => {});
    return current;
  }
}

export function createModelPriceSource(
  resolveModel: (model: SavingsModelReference) => SavingsPrice | undefined,
): SavingsPriceSource {
  return { resolveModel };
}

export function formatSavingsReport(report: SavingsReport, detailed = false): string {
  const lines = [
    `Felan Code estimated savings — ${report.scope}`,
    `Estimated API-equivalent cost avoided: ${formatUsd(report.savedCostUsd)}`,
    `Measured optimization decisions: ${report.calls}`,
  ];
  if (report.hasUnpricedMeasurements) lines.push('Some measurements have unavailable pricing and are excluded from the USD total.');
  if (detailed && report.buckets.length > 0) lines.push('', ...formatSavingsTable(report.buckets));
  lines.push(...report.diagnostics.map((diagnostic) => `Warning: ${diagnostic}`));
  return lines.join('\n');
}

function formatSavingsTable(buckets: readonly SavingsBucket[]): string[] {
  const grouped = new Map<string, {
    category: SavingsMeasurement['category'];
    producerId: string;
    calls: number;
    savedCostUsd: number;
  }>();
  for (const bucket of buckets) {
    const key = JSON.stringify([bucket.category, bucket.producerId]);
    const previous = grouped.get(key);
    const savedCostUsd = cost(bucket.baseline) - cost(bucket.actual);
    grouped.set(key, previous
      ? { ...previous, calls: previous.calls + bucket.calls, savedCostUsd: previous.savedCostUsd + savedCostUsd }
      : { category: bucket.category, producerId: bucket.producerId, calls: bucket.calls, savedCostUsd });
  }

  const categoryOrder: readonly SavingsMeasurement['category'][] = [
    'output-optimization',
    'model-routing',
    'context-management',
    'other',
  ];
  const rows = [...grouped.values()]
    .sort((left, right) => categoryOrder.indexOf(left.category) - categoryOrder.indexOf(right.category)
      || left.producerId.localeCompare(right.producerId))
    .map((row) => [formatCategory(row.category), row.producerId, String(row.calls), formatUsd(row.savedCostUsd)]);
  const headers = ['Category', 'Extension', 'Decisions', 'Savings'];
  const widths = headers.map((header, index) => Math.max(header.length, ...rows.map((row) => row[index]!.length)));
  const renderRow = (row: readonly string[]): string => row
    .map((value, index) => index < 2 ? value.padEnd(widths[index]!) : value.padStart(widths[index]!))
    .join('  ')
    .trimEnd();
  return [
    renderRow(headers),
    widths.map((width) => '-'.repeat(width)).join('  '),
    ...rows.map(renderRow),
  ];
}

function formatCategory(category: SavingsMeasurement['category']): string {
  return category.split('-').map((word, index) => index === 0 ? `${word[0]!.toUpperCase()}${word.slice(1)}` : word).join(' ');
}

function validateMeasurement(producerId: string, measurement: SavingsMeasurement): void {
  if (!isProducerId(producerId) || !['output-optimization', 'model-routing', 'context-management', 'other'].includes(measurement.category)) throw new Error('Invalid savings category or producer');
  if (measurement.operation !== undefined && !isSlug(measurement.operation, 64)) throw new Error('Invalid savings operation');
  if (!measurement.basis || !['observed-comparison', 'estimated-baseline'].includes(measurement.basis.kind) || !isSlug(measurement.basis.method, 128)) throw new Error('Invalid savings basis');
  if (measurement.calls !== undefined && (!Number.isSafeInteger(measurement.calls) || measurement.calls < 1 || measurement.calls > 10_000)) throw new Error('Invalid savings call count');
  for (const outcome of [measurement.baseline, measurement.actual]) validateOutcome(outcome);
  for (const value of [measurement.dimensions?.tool, ...(measurement.dimensions?.techniques ?? [])]) {
    if (value !== undefined && !isSlug(value, 64)) throw new Error('Invalid savings dimension');
  }
  if ((measurement.dimensions?.techniques?.length ?? 0) > 16) throw new Error('Too many savings techniques');
}

function validateOutcome(outcome: SavingsOutcome): void {
  if (outcome.costUsd === undefined && outcome.tokens === undefined) throw new Error('Savings outcome needs cost or tokens');
  if (outcome.costUsd !== undefined && (!Number.isFinite(outcome.costUsd) || outcome.costUsd < 0)) throw new Error('Invalid savings cost');
  if (outcome.model && (!isSlug(outcome.model.provider, 64) || !isSlug(outcome.model.id, 128))) throw new Error('Invalid savings model');
  if (outcome.tokens) for (const value of Object.values(outcome.tokens)) if (value !== undefined && (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0)) throw new Error('Invalid savings tokens');
}

async function resolveOutcome(outcome: SavingsOutcome, source: SavingsPriceSource | undefined): Promise<SavingsOutcomeTotals> {
  const tokens = outcome.tokens === undefined ? undefined : totals(outcome.tokens);
  if (outcome.costUsd !== undefined) return { costUsd: outcome.costUsd, ...(outcome.model ? { model: outcome.model } : {}), ...(tokens === undefined ? {} : { tokens }), priceSource: 'producer-reported' };
  if (!source || !outcome.model || tokens === undefined) return { ...(outcome.model ? { model: outcome.model } : {}), ...(tokens === undefined ? {} : { tokens }), priceSource: 'unavailable' };
  const price = await source.resolveModel(outcome.model);
  if (!price) return { model: outcome.model, tokens, priceSource: 'unavailable' };
  return { costUsd: calculateCost(price, tokens), model: outcome.model, tokens, priceSource: 'model-catalog', priceFingerprint: price.fingerprint };
}

function calculateCost(price: SavingsPrice, tokens: SavingsTokenTotals): number {
  const inputTokens = tokens.input + tokens.cacheRead + tokens.cacheWrite;
  let rates: SavingsPrice | SavingsPriceTier = price;
  let threshold = -1;
  for (const tier of price.tiers ?? []) if (inputTokens > tier.inputTokensAbove && tier.inputTokensAbove > threshold) {
    rates = tier;
    threshold = tier.inputTokensAbove;
  }
  const shortWrite = tokens.cacheWrite - tokens.cacheWrite1h;
  return rates.input * tokens.input / 1e6 + rates.output * tokens.output / 1e6 + rates.cacheRead * tokens.cacheRead / 1e6 + (rates.cacheWrite * shortWrite + rates.input * 2 * tokens.cacheWrite1h) / 1e6;
}

function totals(tokens: SavingsTokenUsage): SavingsTokenTotals {
  return { input: tokens.input, output: tokens.output, cacheRead: tokens.cacheRead ?? 0, cacheWrite: tokens.cacheWrite ?? 0, cacheWrite1h: tokens.cacheWrite1h ?? 0 };
}

function mergeBuckets(left: SavingsBucket, right: SavingsBucket): SavingsBucket {
  return { ...left, calls: left.calls + right.calls, baseline: mergeOutcome(left.baseline, right.baseline), actual: mergeOutcome(left.actual, right.actual) };
}

function mergeOutcome(left: SavingsOutcomeTotals, right: SavingsOutcomeTotals): SavingsOutcomeTotals {
  const tokens = left.tokens && right.tokens ? Object.fromEntries(Object.keys(left.tokens).map((key) => [key, (left.tokens as unknown as Record<string, number>)[key]! + (right.tokens as unknown as Record<string, number>)[key]!])) as unknown as SavingsTokenTotals : undefined;
  return { ...(left.costUsd === undefined || right.costUsd === undefined ? {} : { costUsd: left.costUsd + right.costUsd }), ...(left.model ? { model: left.model } : {}), ...(tokens ? { tokens } : {}), priceSource: left.priceSource, ...(left.priceFingerprint ? { priceFingerprint: left.priceFingerprint } : {}) };
}

function bucketKey(bucket: SavingsBucket): string {
  return JSON.stringify([bucket.day, bucket.sessionId, bucket.projectKey, bucket.producerId, bucket.category, bucket.operation, bucket.basis, bucket.tool, bucket.techniques, bucket.baseline.model, bucket.baseline.priceSource, bucket.baseline.priceFingerprint, bucket.actual.model, bucket.actual.priceSource, bucket.actual.priceFingerprint]);
}

function buildReport(buckets: readonly SavingsBucket[], query: SavingsQuery, sessionId: string, projectKey: string, diagnostics: string[]): SavingsReport {
  const deduped = dedupeSnapshots(filterBuckets(buckets, query, sessionId, projectKey));
  const baseline = sumCost(deduped, 'baseline');
  const actual = sumCost(deduped, 'actual');
  return {
    scope: query.scope ?? (query.sessionId ? 'session' : query.projectKey ? 'project' : 'all'),
    bucketCount: deduped.length,
    calls: deduped.reduce((total, bucket) => total + bucket.calls, 0),
    baselineCostUsd: baseline.value,
    actualCostUsd: actual.value,
    savedCostUsd: baseline.value - actual.value,
    hasUnpricedMeasurements: baseline.unpriced || actual.unpriced,
    buckets: deduped,
    diagnostics,
  };
}

function filterBuckets(buckets: readonly SavingsBucket[], query: SavingsQuery, sessionId: string, projectKey: string): SavingsBucket[] {
  const scope = query.scope ?? (query.sessionId ? 'session' : query.projectKey ? 'project' : 'all');
  return buckets.filter((bucket) => (scope !== 'session' || bucket.sessionId === (query.sessionId ?? sessionId)) && (scope !== 'project' || bucket.projectKey === (query.projectKey ?? projectKey)) && (query.producerId === undefined || bucket.producerId === query.producerId) && (query.from === undefined || bucket.day >= query.from.toISOString().slice(0, 10)) && (query.to === undefined || bucket.day <= query.to.toISOString().slice(0, 10)));
}

function dedupeSnapshots(buckets: readonly SavingsBucket[]): SavingsBucket[] {
  const result = new Map<string, SavingsBucket>();
  for (const bucket of buckets) result.set(bucketKey(bucket), result.has(bucketKey(bucket)) ? mergeBuckets(result.get(bucketKey(bucket))!, bucket) : bucket);
  return [...result.values()];
}

function sumCost(buckets: readonly SavingsBucket[], side: 'baseline' | 'actual'): { value: number; unpriced: boolean } {
  let value = 0; let unpriced = false;
  for (const bucket of buckets) { const outcome = bucket[side]; if (outcome.costUsd === undefined) unpriced = true; else value += outcome.costUsd; }
  return { value, unpriced };
}

function cost(outcome: SavingsOutcomeTotals): number { return outcome.costUsd ?? 0; }
function formatUsd(value: number): string { return `${value < 0 ? '-' : ''}$${Math.abs(value).toFixed(2)}`; }
function isSlug(value: string, max: number): boolean { return value.length > 0 && value.length <= max && /^[a-z0-9][a-z0-9._/-]*$/u.test(value); }
function isProducerId(value: string): boolean { return value.length > 0 && value.length <= 128 && /^[A-Za-z0-9@][A-Za-z0-9@._/-]*$/u.test(value); }

async function readSnapshots(storage: AgentRuntimeStorage, range: DayRange = {}, signal?: AbortSignal): Promise<{ snapshots: Snapshot[]; diagnostics: string[] }> {
  let files: string[];
  try { files = await storage.listFiles(ROOT, { recursive: true, pattern: '**/*.json', limit: MAX_SNAPSHOT_FILES + 1, ...(signal ? { signal } : {}) }); } catch (error) {
    signal?.throwIfAborted();
    if (isMissing(error)) return { snapshots: [], diagnostics: [] };
    return { snapshots: [], diagnostics: [`Unable to read savings storage: ${errorMessage(error)}`] };
  }
  const truncated = files.length > MAX_SNAPSHOT_FILES;
  if (truncated) files = files.slice(0, MAX_SNAPSHOT_FILES);
  const { writers, archives } = indexSavingsFiles(files);
  const newest = new Map<string, Snapshot>();
  const diagnostics: string[] = [];
  // Snapshots are cumulative per writer, so its highest sequence, live or archived, supersedes all lower ones and an equal sequence is the same data.
  const offer = (snapshot: Snapshot) => {
    const current = newest.get(snapshot.writerId);
    if (!current || snapshot.sequence > current.sequence) newest.set(snapshot.writerId, snapshot);
  };
  for (const generations of writers.values()) {
    let invalid = false; let found = false;
    for (const { path } of generations) {
      signal?.throwIfAborted();
      try {
        const value: unknown = JSON.parse(decoder.decode(await storage.readFile(path, { maxBytes: MAX_SNAPSHOT_BYTES })));
        if (!isSnapshot(value)) throw new Error('invalid snapshot');
        offer(value); found = true;
        break;
      } catch {
        invalid = true;
      }
    }
    if (invalid) diagnostics.push(found ? 'Latest savings snapshot was invalid; used a fallback generation' : 'All savings snapshot generations were invalid');
  }
  for (const archive of archives) {
    if ((range.from !== undefined && archive.maxDay < range.from) || (range.to !== undefined && archive.minDay > range.to)) continue;
    signal?.throwIfAborted();
    const name = archive.path.slice(ROOT.length + 1);
    let value: unknown;
    try { value = JSON.parse(decoder.decode(await storage.readFile(archive.path, { maxBytes: MAX_ARCHIVE_BYTES }))); } catch { value = undefined; }
    if (!isArchive(value)) { diagnostics.push(`Savings archive ${name} was invalid and was skipped`); continue; }
    // An archive holds many writers whose directories are gone, so one bad entry must not hide the rest.
    let skipped = 0;
    for (const entry of value.writers) {
      const snapshot = { ...(entry as object), version: 1 };
      if (isSnapshot(snapshot) && snapshot.buckets.every((bucket) => bucket.day >= archive.minDay && bucket.day <= archive.maxDay)) offer(snapshot);
      else skipped++;
    }
    if (skipped > 0) diagnostics.push(`Savings archive ${name} had ${skipped} invalid writer ${skipped === 1 ? 'entry' : 'entries'}, skipped`);
  }
  if (truncated) diagnostics.push(`Savings storage holds more than ${MAX_SNAPSHOT_FILES} snapshot files; totals may be incomplete`);
  return { snapshots: [...newest.values()], diagnostics };
}

function indexSavingsFiles(files: readonly string[]): {
  writers: Map<string, Array<{ path: string; sequence: number }>>;
  archives: Array<{ path: string; minDay: string; maxDay: string }>;
} {
  const writers = new Map<string, Array<{ path: string; sequence: number }>>();
  const archives: Array<{ path: string; minDay: string; maxDay: string }> = [];
  for (const file of files) {
    const relative = file.replaceAll('\\', '/');
    const path = relative.startsWith(`${ROOT}/`) ? relative : `${ROOT}/${relative}`;
    const writer = WRITER_PATTERN.exec(relative);
    if (writer) {
      const generations = writers.get(writer[1]!) ?? [];
      generations.push({ path, sequence: Number(writer[2]) });
      writers.set(writer[1]!, generations);
      continue;
    }
    const archive = ARCHIVE_PATTERN.exec(relative);
    if (archive && archive[1]! <= archive[2]!) archives.push({ path, minDay: archive[1]!, maxDay: archive[2]! });
  }
  for (const generations of writers.values()) generations.sort((a, b) => b.sequence - a.sequence);
  return { writers, archives };
}

function archiveFiles(snapshots: readonly Snapshot[], createdAt: string): Array<{ path: string; bytes: Uint8Array }> {
  const entries = snapshots.map(({ writerId, sequence, updatedAt, buckets }) => {
    const days = buckets.map((bucket) => bucket.day).sort();
    const json = JSON.stringify({ writerId, sequence, updatedAt, buckets });
    return { minDay: days[0]!, maxDay: days.at(-1)!, json, size: encoder.encode(json).byteLength };
  }).sort((a, b) => a.maxDay.localeCompare(b.maxDay) || a.minDay.localeCompare(b.minDay));
  const head = `{"version":1,"kind":"archive","createdAt":${JSON.stringify(createdAt)},"writers":[`;
  const files: Array<{ path: string; bytes: Uint8Array }> = [];
  let group: typeof entries = []; let size = head.length + 2;
  const flush = () => {
    if (group.length === 0) return;
    const minDay = group.reduce((min, entry) => entry.minDay < min ? entry.minDay : min, group[0]!.minDay);
    const maxDay = group.reduce((max, entry) => entry.maxDay > max ? entry.maxDay : max, group[0]!.maxDay);
    files.push({ path: `${ROOT}/archive/${minDay}_${maxDay}_${randomUUID()}.json`, bytes: encoder.encode(`${head}${group.map(({ json }) => json).join(',')}]}`) });
    group = []; size = head.length + 2;
  };
  for (const entry of entries) {
    if (group.length > 0 && size + entry.size + 1 > MAX_ARCHIVE_BYTES) flush();
    group.push(entry); size += entry.size + 1;
  }
  flush();
  return files;
}

async function removeIfPresent(storage: AgentRuntimeStorage, path: string, recursive = false): Promise<void> {
  try { await storage.remove(path, { recursive }); } catch (error) { if (!isMissing(error)) throw error; }
}

function isArchive(value: unknown): value is Archive {
  if (!value || typeof value !== 'object') return false;
  const archive = value as Archive;
  return archive.version === 1 && archive.kind === 'archive' && typeof archive.createdAt === 'string' && Array.isArray(archive.writers);
}

function isSnapshot(value: unknown): value is Snapshot {
  if (!value || typeof value !== 'object') return false;
  const snapshot = value as Snapshot;
  return snapshot.version === 1
    && typeof snapshot.writerId === 'string'
    && /^[a-f0-9-]{36}$/u.test(snapshot.writerId)
    && Number.isSafeInteger(snapshot.sequence)
    && snapshot.sequence >= 1
    && typeof snapshot.updatedAt === 'string'
    && Array.isArray(snapshot.buckets)
    && snapshot.buckets.length <= MAX_BUCKETS
    && snapshot.buckets.every(isPersistedBucket);
}

function isPersistedBucket(value: unknown): value is SavingsBucket {
  if (!value || typeof value !== 'object') return false;
  const bucket = value as SavingsBucket;
  if (typeof bucket.day !== 'string' || typeof bucket.sessionId !== 'string' || typeof bucket.projectKey !== 'string') return false;
  try {
    validateMeasurement(bucket.producerId, {
      category: bucket.category,
      ...(bucket.operation === undefined ? {} : { operation: bucket.operation }),
      baseline: bucket.baseline,
      actual: bucket.actual,
      basis: bucket.basis,
      calls: bucket.calls,
      dimensions: {
        ...(bucket.tool === undefined ? {} : { tool: bucket.tool }),
        ...(bucket.techniques === undefined ? {} : { techniques: bucket.techniques }),
      },
    });
  } catch { return false; }
  return isSlug(bucket.day, 10) && isSlug(bucket.sessionId, 128) && isSlug(bucket.projectKey, 128);
}
function day(date: Date): string { return date.toISOString().slice(0, 10); }
function isMissing(error: unknown): boolean { return (error as { code?: string } | undefined)?.code === 'ENOENT'; }
function errorMessage(error: unknown): string { return error instanceof Error ? error.message : String(error); }

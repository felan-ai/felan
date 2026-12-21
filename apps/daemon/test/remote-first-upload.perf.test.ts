import { execFileSync } from 'node:child_process';
import { statSync } from 'node:fs';
import { cpus, platform, release, totalmem } from 'node:os';
import { monitorEventLoopDelay } from 'node:perf_hooks';
import { setTimeout as sleep } from 'node:timers/promises';
import { afterEach, expect, it } from 'vitest';
import { RemoteConnector } from '../src/remote/connector.js';
import { systemClock, type RemoteClock } from '../src/remote/backoff.js';
import { durableWrites } from '../src/daemon/durability.js';
import { assistant, fixture, fixtures, now, offlineModel } from './fixtures/registry.js';
import { firstUploadPlatform, requestLatencyMs } from './remote-first-upload-platform.js';

const seed = 0x56d810;
const children = 8;
const timeoutMs = 15 * 60_000;
afterEach(async () => { for (const dispose of fixtures.splice(0).reverse()) await dispose(); }, 180_000);

function generator() {
  let state = seed;
  return (minimum: number, maximum: number) => {
    state ^= state << 13; state ^= state >>> 17; state ^= state << 5;
    return minimum + (state >>> 0) % (maximum - minimum + 1);
  };
}

async function populatedStore(roots: number) {
  const f = await fixture();
  const random = generator();
  const ids: string[] = [];
  const messageCounts = new Map<string, number>();
  let messages = 0;
  for (let index = 0; index < roots + children; index++) {
    const parent = index < roots ? undefined : ids[(index - roots) % Math.min(roots, children)]!;
    const binding = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: offlineModel,
      ...(parent ? { parentSessionId: parent, rootSessionId: parent } : {}) });
    ids.push(binding.sessionId);
    const manager = binding.runtime.session.sessionManager;
    const turns = random(2, 4);
    messageCounts.set(binding.sessionId, turns * 4);
    for (let turn = 0; turn < turns; turn++) {
      const timestamp = now + index * 100 + turn * 4;
      const text = (prefix: string, minimum: number, maximum: number) => {
        const size = random(minimum, maximum);
        return `${prefix} ${index}/${turn}\n${'Check the parser, update the tests, and preserve the existing request format. '.repeat(Math.ceil(size / 75)).slice(0, size)}`;
      };
      manager.appendMessage({ role: 'user', content: [{ type: 'text', text: text('Investigate this change.', 80, 768) }], timestamp });
      const toolCallId = `call-${index}-${turn}`;
      manager.appendMessage({ ...assistant(), timestamp: timestamp + 1, stopReason: 'toolUse', content: [
        { type: 'text', text: text('I will inspect the failing test.', 128, 512) },
        { type: 'toolCall', id: toolCallId, name: 'bash', arguments: { command: 'pnpm test -- parser.test.ts' } },
      ] });
      manager.appendMessage({ role: 'toolResult', toolCallId, toolName: 'bash', isError: false,
        content: [{ type: 'text', text: text('PASS parser.test.ts\n', 512, 12_288) }], timestamp: timestamp + 2 });
      manager.appendMessage({ ...assistant(text('The parser tests pass after the change.', 256, 2048)), timestamp: timestamp + 3 });
      messages += 4;
    }
    f.store.updateSession(binding.sessionId, { title: `Parser maintenance ${index}` });
    f.registry.projection(binding.sessionId).refresh();
  }
  const transcriptBytes = f.store.sessionMetadatas().reduce((sum, row) => sum + statSync(row.piPath).size, 0);
  return { ...f, ids, messages, messageCounts, transcriptBytes };
}

async function waitUntil(check: () => boolean, description: () => unknown, timeout = timeoutMs) {
  const deadline = performance.now() + timeout;
  while (!check()) {
    if (performance.now() > deadline) throw new Error(`Benchmark did not settle: ${JSON.stringify(description())}`);
    await sleep(25);
  }
}

function machine() {
  return { node: process.version, os: `${platform()} ${release()}`, arch: process.arch, cpu: cpus()[0]?.model,
    logicalCpus: cpus().length, memoryBytes: totalmem(), commit: execFileSync('git', ['rev-parse', 'HEAD'], { encoding: 'utf8' }).trim(),
    durableWrites: durableWrites(), seed, requestLatencyMs };
}

it.each([1000, 5000])('measures first upload for %i root sessions', async roots => {
  const setupStart = performance.now();
  const f = await populatedStore(roots);
  const setupMs = performance.now() - setupStart;
  let peakRss = 0, peakHeap = 0, sampling = false, sampledAt = 0;
  const sample = () => {
    if (!sampling) return;
    const time = performance.now();
    if (time - sampledAt < 10) return;
    sampledAt = time;
    const memory = process.memoryUsage();
    peakRss = Math.max(peakRss, memory.rss); peakHeap = Math.max(peakHeap, memory.heapUsed);
  };
  const remote = firstUploadPlatform(sample);
  let backfillCommits = 0, backfillContinuationMaxMs = 0;
  const clock: RemoteClock = { ...systemClock, setTimeout: (callback, ms) => systemClock.setTimeout(() => {
    const before = backfillCommits;
    const start = performance.now();
    callback();
    if (backfillCommits > before) backfillContinuationMaxMs = Math.max(backfillContinuationMaxMs, performance.now() - start);
  }, ms) };
  const connector = new RemoteConnector({ database: f.store.database, registry: f.registry, owner: f.owner,
    server: { submitRemote: async () => { throw new Error('No commands in benchmark'); }, hasRemoteRequest: () => false },
    secretStorage: { read: async () => 'synthetic-benchmark-credential', write: async () => {}, remove: async () => {} },
    tokenSource: () => remote.token, connect: remote.connect, clock, requestTimeoutMs: 120_000, shutdownTimeoutMs: 5000 });
  const initialize = connector.outbox.initialize.bind(connector.outbox);
  connector.outbox.initialize = (id, items) => { initialize(id, items); backfillCommits++; sample(); };
  const delay = monitorEventLoopDelay({ resolution: 10 });
  const afterInitialDelay = monitorEventLoopDelay({ resolution: 10 });
  let sampler: ReturnType<typeof setInterval> | undefined;
  let initialTimer: ReturnType<typeof setTimeout> | undefined;
  try {
    connector.start();
    await waitUntil(() => connector.status().state === 'connected' && remote.stats().inFlight === 0, () => connector.status());
    expect(connector.status().share).toBe('on-request');
    remote.reset();
    delay.enable();
    await sleep(25);
    const baseline = process.memoryUsage();
    peakRss = baseline.rss; peakHeap = baseline.heapUsed; sampling = true;
    sampler = setInterval(sample, 10);
    const cpu = process.cpuUsage();
    const start = performance.now();
    let initialTurnDelayMs = 0;
    initialTimer = setTimeout(() => { initialTurnDelayMs = performance.now() - start; afterInitialDelay.enable(); }, 0);
    await connector.configure({ action: 'share', share: 'all' });
    const configureMs = performance.now() - start;
    await waitUntil(() => remote.acknowledged.size === f.ids.length && remote.stats().inFlight === 0 && connector.outbox.pendingCount() === 0,
      () => ({ acknowledged: remote.acknowledged.size, expected: f.ids.length, remote: remote.stats(), connector: connector.status() }));
    const elapsedMs = performance.now() - start;
    const cpuUsed = process.cpuUsage(cpu);
    sampledAt = 0; sample(); sampling = false;
    clearInterval(sampler); delay.disable(); afterInitialDelay.disable();
    const stats = remote.stats();
    const result = { benchmark: 'remote-first-upload', ...machine(), roots, children, sessions: f.ids.length,
      messages: f.messages, transcriptBytes: f.transcriptBytes, setupMs, configureMs, initialTurnDelayMs, elapsedMs,
      firstPublicationMs: stats.firstPublicationAt - start, lastPlatformAckMs: stats.lastAcknowledgedAt - start,
      cpuUserMs: cpuUsed.user / 1000, cpuSystemMs: cpuUsed.system / 1000,
      baselineRss: baseline.rss, baselineHeap: baseline.heapUsed, peakRss, peakHeap,
      processLifetimeMaxRss: process.resourceUsage().maxRSS * 1024,
      eventLoopP50Ms: delay.percentile(50) / 1e6, eventLoopP99Ms: delay.percentile(99) / 1e6, eventLoopMaxMs: delay.max / 1e6,
      eventLoopAfterInitialMaxMs: afterInitialDelay.max / 1e6, backfillContinuationMaxMs,
      ...stats, firstPublicationAt: undefined, lastAcknowledgedAt: undefined, acknowledgedSessions: remote.acknowledged.size,
      acknowledgedMessages: [...remote.messageCounts.values()].reduce((sum, count) => sum + count, 0) };
    expect(remote.acknowledged.size).toBe(roots + children);
    expect(result.acknowledgedMessages).toBe(f.messages);
    expect(stats.failed).toBe(0); expect(stats.retried).toBe(0);
    expect(connector.status().message).toBeUndefined();
    for (const id of f.ids) {
      expect(remote.messageCounts.get(id)).toBe(f.messageCounts.get(id));
      expect(connector.store.session(id)).toMatchObject({ backfilled: true, indexedHostId: remote.token.current()!.host.id });
      expect(connector.outbox.acked(id)).toBe(remote.acknowledged.get(id));
      expect(connector.outbox.nextSeq(id)).toBe(connector.outbox.acked(id) + 1);
    }
    console.log(JSON.stringify(result));
  } finally {
    sampling = false; clearInterval(sampler); clearTimeout(initialTimer); delay.disable(); afterInitialDelay.disable();
    await connector.stop();
  }
}, timeoutMs + 60_000);

it('records that evicted histories wait for residency before first upload', async () => {
  const f = await populatedStore(4);
  await f.registry.evictIdle(); await f.registry.evictIdle();
  expect(f.ids.every(id => !f.registry.binding(id))).toBe(true);
  const remote = firstUploadPlatform(() => {});
  const connector = new RemoteConnector({ database: f.store.database, registry: f.registry, owner: f.owner,
    server: { submitRemote: async () => { throw new Error('No commands in benchmark'); }, hasRemoteRequest: () => false },
    secretStorage: { read: async () => 'synthetic-benchmark-credential', write: async () => {}, remove: async () => {} },
    tokenSource: () => remote.token, connect: remote.connect });
  try {
    connector.start();
    await waitUntil(() => connector.status().state === 'connected' && remote.stats().inFlight === 0, () => connector.status());
    remote.reset();
    await connector.configure({ action: 'share', share: 'all' });
    await sleep(1000);
    expect(connector.status().sessions).toBe(f.ids.length);
    expect(remote.acknowledged.size).toBe(0); expect(connector.outbox.pendingCount()).toBe(0);
    await f.registry.restore(f.ids[0]!);
    await waitUntil(() => remote.acknowledged.has(f.ids[0]!) && connector.outbox.pendingCount() === 0, () => connector.status());
    expect(remote.acknowledged.size).toBe(1);
    console.log(JSON.stringify({ benchmark: 'remote-first-upload-evicted', storedSessions: f.ids.length,
      acknowledgedBeforeRestore: 0, acknowledgedAfterRestoringOne: remote.acknowledged.size }));
  } finally { await connector.stop(); }
}, 60_000);

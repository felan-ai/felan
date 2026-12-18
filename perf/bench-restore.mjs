import { join } from 'node:path';
import { isolatedRuntime, now, sleep } from './lib.mjs';
import { connect, closeClient, accepted } from './setup-session.mjs';
import { daemonProbe, waitForDaemonExit } from './daemon-metrics.mjs';
import { restoreSizes } from './fixtures.mjs';
import { writeSizedCorpus } from './bench-history.mjs';

async function listAll(client) {
  const entries = []; let cursor;
  do {
    const page = accepted(await client.request('sessions.list', { cwd: process.env.PROBE_CWD, limit: 128, ...(cursor ? { cursor } : {}) }));
    entries.push(...page.entries); cursor = page.cursor;
  } while (cursor);
  return entries;
}

// Each session gets its own connection, as each reconnecting client has after a restart. One shared connection can exceed the
// daemon's unsent-byte limit, which closes it for resync and leaves these requests pending.
async function attachAndWalk(clients, row) {
  const client = await connect(1); clients.set(row.id, client);
  const { snapshot } = accepted(await client.attach(row.id));
  let cursor = snapshot.history.cursor;
  let entries = snapshot.history.entries.length; let pages = 1;
  const seen = new Set();
  while (cursor) {
    if (seen.has(cursor)) throw new Error(`Repeated history cursor for ${row.id}`);
    seen.add(cursor);
    const page = accepted(await client.request('session.history', { revision: snapshot.history.revision, branch: snapshot.history.branch, cursor, limit: 128 }, { session: row.id }));
    entries += page.entries.length; pages++; cursor = page.cursor;
  }
  if (entries !== row.entries) throw new Error(`${row.id}: expected ${row.entries} messages, read ${entries}`);
  return { session: row.id, entries, pages };
}

export async function run(ctx) {
  const rows = writeSizedCorpus(join(isolatedRuntime(), 'agent'), process.env.PROBE_CWD, restoreSizes(ctx.quick));
  const details = { sessions: rows.length, bytes: rows.reduce((sum, row) => sum + row.bytes, 0), sizes: rows.map(row => row.bytes) };
  let seeded = false; let client;
  await ctx.case('seed-and-register', async () => {
    try {
      ctx.step = 'seed.connect'; client = await connect(1);
      ctx.step = 'seed.list'; const listed = await listAll(client);
      for (const row of rows) {
        if (!listed.some(item => item.session === row.id && item.revision === 0)) throw new Error(`Unregistered session ${row.id} was not listed`);
        ctx.step = `seed.attach ${row.id} (${row.bytes} bytes)`; accepted(await client.attach(row.id));
        ctx.step = `seed.detach ${row.id}`; accepted(await client.detach(row.id));
      }
      ctx.step = 'seed.stop'; accepted(await client.control('host.stop', 'drain')); client.close(); client = undefined;
      ctx.step = 'seed.wait-exit'; await waitForDaemonExit(); seeded = true;
      ctx.value('registered-sessions', rows.length, 'sessions', details);
    } finally { if (client) { await closeClient(client); client = undefined; await waitForDaemonExit(); } }
  });
  if (!seeded) return;
  const probe = daemonProbe('restore', { profile: Boolean(process.env.PERF_CPU), heap: Boolean(process.env.PERF_HEAP) });
  const clients = new Map();
  try {
    await ctx.case('relaunch', async () => {
      const start = now(); client = await connect(1); const connected = now();
      const ready = await probe.ready(); await probe.mark('hello', { connected });
      ctx.value('daemon-to-connected', connected - ready.timeOrigin, 'ms', details);
      ctx.value('client-to-connected', connected - start, 'ms', details);
    });
    if (!client) return;
    let finished;
    await ctx.case('attach-and-history', async () => {
      await probe.mark('window.start');
      const start = now();
      let timer;
      const deadline = new Promise((_, reject) => { timer = setTimeout(() => reject(new Error('Attach and history did not finish within 120 seconds')), 120000); });
      let outcomes;
      try { outcomes = await Promise.race([Promise.allSettled(rows.map(row => attachAndWalk(clients, row))), deadline]); }
      finally { clearTimeout(timer); }
      finished = now();
      const window = await probe.mark('window.end');
      if (process.env.PERF_HEAP) await ctx.case('heap-profile', async () => ctx.value('heap-profile', 1, 'profiles', await probe.mark('heap.stop')));
      const failed = outcomes.filter(item => item.status === 'rejected');
      if (failed.length) throw new AggregateError(failed.map(item => item.reason), failed.map(item => item.reason.message).join('; '));
      ctx.value('attach-and-history.wall', finished - start, 'ms', { ...details, histories: outcomes.map(item => item.value) });
      ctx.value('attach-and-history.cpu', window.cpuSeconds, 's', { daemonWindowMs: window.end - window.start });
      ctx.value('attach-and-history.peak-rss', window.peakRss / 1024 ** 2, 'MiB', { sampleIntervalMs: 25, samples: window.samples });
    });
    await ctx.case('settled-memory', async () => {
      if (!finished) throw new Error('Restore window did not finish');
      await sleep(Math.max(0, finished + 5000 - now()));
      const memory = await probe.mark('memory');
      const settled = { settleMs: memory.at - finished, heapProfileGcBeforeSample: Boolean(process.env.PERF_HEAP) };
      ctx.value('rss.after-5s', memory.rss / 1024 ** 2, 'MiB', settled);
      ctx.value('heap.after-5s', memory.heapUsed / 1024 ** 2, 'MiB', settled);
      const gc = await probe.mark('gc');
      ctx.value('heap.after-gc', gc.heapUsed / 1024 ** 2, 'MiB');
    });
    if (process.env.PERF_CPU) await ctx.case('cpu-profile', async () => ctx.value('cpu-profile', 1, 'profiles', await probe.mark('cpu.stop')));
    await ctx.case('detach', async () => {
      for (const row of rows) {
        const attached = clients.get(row.id);
        if (attached?.getAttachment(row.id)) accepted(await attached.detach(row.id));
        attached?.close(); clients.delete(row.id);
      }
    });
    if (!ctx.quick) await ctx.case('idle-eviction', async () => {
      const end = now() + 90000;
      let listed;
      do {
        await sleep(1000); listed = await listAll(client);
        if (now() > end) throw new Error(`Sessions did not evict within 90 seconds: ${JSON.stringify(listed.map(item => [item.session, item.residency]))}`);
      } while (rows.some(row => !listed.some(item => item.session === row.id && item.residency === 'evicted')));
      const gc = await probe.mark('gc');
      ctx.value('rss.after-eviction-gc', gc.rss / 1024 ** 2, 'MiB');
      ctx.value('heap.after-eviction-gc', gc.heapUsed / 1024 ** 2, 'MiB');
    });
  } finally { for (const attached of clients.values()) attached.close(); await closeClient(client); await waitForDaemonExit(); }
}

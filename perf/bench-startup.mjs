import { now, sleep } from './lib.mjs';
import { connect, closeClient } from './setup-session.mjs';
import { daemonProbe, waitForDaemonExit } from './daemon-metrics.mjs';
import { groupCensus } from './census.mjs';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';

async function launch({ label, census = false, profile = false }) {
  const probe = daemonProbe(label, { census, profile });
  let client;
  try {
    const start = now(); client = await connect(1); const connected = now();
    const ready = await probe.ready();
    const hello = await probe.mark('hello', { connected });
    if (census) return { census: groupCensus(hello.census, connected) };
    await sleep(Math.max(0, connected + 3000 - now()));
    const gc = await probe.mark('gc');
    const file = profile ? (await probe.mark('cpu.stop')).file : undefined;
    return { file, measurement: { daemon: connected - ready.timeOrigin, client: connected - start, rss: hello.memory.rss, heap: hello.memory.heapUsed,
      gc: gc.heapUsed, lagMs: hello.lagMs } };
  } finally { await closeClient(client); await waitForDaemonExit(); }
}

function freshLaunch(options) {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL(import.meta.url), { workerData: options });
    let result;
    worker.once('message', value => { result = value; });
    worker.once('error', reject);
    worker.once('exit', code => code || !result ? reject(new Error(`Startup launch worker exited ${code} without a result`)) : resolve(result));
  });
}

export async function run(ctx) {
  const launches = [];
  const profiles = [];
  for (let i = 0; i < (ctx.quick ? 3 : 10); i++) await ctx.case(`launch.${i + 1}`, async () => {
    const { measurement, file } = await freshLaunch({ label: `startup-${i + 1}`, profile: Boolean(process.env.PERF_CPU) });
    launches.push(measurement);
    if (file) profiles.push(file);
  });
  await ctx.case('launch.metrics', () => {
    const details = { launches: launches.length, helloSampleLagMs: launches.map(item => item.lagMs), samples: launches };
    for (const [name, key, unit, divisor] of [['daemon-to-connected', 'daemon', 'ms', 1], ['client-to-connected', 'client', 'ms', 1],
      ['rss.at-hello', 'rss', 'MiB', 1024 ** 2], ['heap.at-hello', 'heap', 'MiB', 1024 ** 2], ['heap.after-gc', 'gc', 'MiB', 1024 ** 2]]) {
      ctx.samples(name, launches.map(item => item[key] / divisor), unit, details);
    }
    if (process.env.PERF_CPU) ctx.value('cpu-profiles', profiles.length, 'profiles', { files: profiles });
  });
  await ctx.case('census', async () => {
    const { census } = await freshLaunch({ label: 'census', census: true });
    ctx.value('census.modules', census.modules, 'modules', { packages: census.packages.slice(0, 30), packageCount: census.packages.length });
    ctx.value('census.source', census.bytes / 1024, 'KiB');
    ctx.value('census.typebox-versions', census.typeboxVersions.length, 'versions', { versions: census.typeboxVersions });
  });
}

if (!isMainThread) {
  parentPort.postMessage(await launch(workerData));
  process.exit(0);
}

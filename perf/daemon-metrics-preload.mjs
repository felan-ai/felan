import { readFileSync, writeFileSync, renameSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { registerHooks } from 'node:module';
import { Session } from 'node:inspector';
import { isolatedRuntime, now, ROOT } from './lib.mjs';

if (process.env.PERF_DAEMON_PROBE && process.argv.some(arg => arg.endsWith('/daemon-host.js'))) {
  isolatedRuntime();
  const directory = process.env.PERF_DAEMON_PROBE;
  const write = (file, value) => {
    writeFileSync(`${file}.tmp`, JSON.stringify(value));
    renameSync(`${file}.tmp`, file);
  };
  const modules = [];
  if (process.env.PERF_MODULE_CENSUS === '1') registerHooks({ load(url, context, nextLoad) {
    const at = now(); const result = nextLoad(url, context);
    if (!url.startsWith('node:')) modules.push({ url, at, bytes: typeof result.source === 'string' ? Buffer.byteLength(result.source) : result.source?.byteLength ?? 0 });
    return result;
  } });
  const inspector = new Session(); inspector.connect();
  const post = (method, params = {}) => new Promise((resolve, reject) => inspector.post(method, params, (error, result) => error ? reject(error) : resolve(result)));
  const cleanProfile = profile => {
    const clean = node => { node.callFrame.url = node.callFrame.url.replaceAll(ROOT, '<repo>/').replaceAll(process.env.HOME, '<isolated>'); };
    if (profile.nodes) for (const node of profile.nodes) clean(node);
    else {
      const pending = [profile.head];
      while (pending.length) { const node = pending.pop(); clean(node); pending.push(...node.children ?? []); }
    }
    return profile;
  };
  let cpuActive = false;
  if (process.env.PERF_CPU_PROFILE) {
    await post('Profiler.enable'); await post('Profiler.setSamplingInterval', { interval: 200 }); await post('Profiler.start');
    cpuActive = true;
  }
  let helloSamples = [];
  let window;
  const sample = () => {
    const memory = { at: now(), ...process.memoryUsage() };
    helloSamples?.push(memory);
    if (window) { window.peakRss = Math.max(window.peakRss, memory.rss); window.samples++; }
    return memory;
  };
  sample();
  write(join(directory, 'ready.json'), { pid: process.pid, timeOrigin: performance.timeOrigin });
  let last = 0; let busy = false;
  const handle = async ({ op, connected }) => {
    if (op === 'hello') {
      sample();
      const memory = helloSamples.reduce((best, item) => Math.abs(item.at - connected) < Math.abs(best.at - connected) ? item : best);
      helloSamples = undefined;
      return { memory, lagMs: memory.at - connected, census: modules.filter(item => item.at <= connected) };
    }
    if (op === 'memory') return sample();
    if (op === 'gc') { await post('HeapProfiler.collectGarbage'); return sample(); }
    if (op === 'window.start') {
      if (window) throw new Error('Restore window already started');
      if (process.env.PERF_HEAP_PROFILE) {
        await post('HeapProfiler.enable'); await post('HeapProfiler.startSampling', { samplingInterval: 8192 });
      }
      window = { cpu: process.cpuUsage(), start: now(), peakRss: process.memoryUsage().rss, samples: 1 };
      return { start: window.start };
    }
    if (op === 'window.end') {
      if (!window) throw new Error('Restore window has not started');
      sample();
      const cpu = process.cpuUsage(window.cpu);
      const result = { cpuSeconds: (cpu.user + cpu.system) / 1e6, peakRss: window.peakRss, samples: window.samples, start: window.start, end: now() };
      window = undefined;
      return result;
    }
    if (op === 'heap.stop') {
      if (!process.env.PERF_HEAP_PROFILE) throw new Error('Heap sampling is not enabled');
      await post('HeapProfiler.collectGarbage');
      const { profile } = await post('HeapProfiler.getSamplingProfile');
      write(process.env.PERF_HEAP_PROFILE, cleanProfile(profile));
      await post('HeapProfiler.stopSampling');
      return { file: process.env.PERF_HEAP_PROFILE };
    }
    if (op === 'cpu.stop') {
      if (!cpuActive) throw new Error('CPU profiling is not enabled');
      const { profile } = await post('Profiler.stop'); cpuActive = false;
      write(process.env.PERF_CPU_PROFILE, cleanProfile(profile));
      return { file: process.env.PERF_CPU_PROFILE };
    }
    throw new Error(`Unknown daemon probe operation ${op}`);
  };
  setInterval(async () => {
    sample();
    if (busy) return;
    const path = join(directory, 'request.json');
    if (!existsSync(path)) return;
    const request = JSON.parse(readFileSync(path, 'utf8'));
    if (request.id <= last) return;
    busy = true; last = request.id;
    try { write(join(directory, `${request.id}.json`), { result: await handle(request) }); }
    catch (error) { write(join(directory, `${request.id}.json`), { error: error.message }); }
    finally { busy = false; }
  }, 25).unref();
}

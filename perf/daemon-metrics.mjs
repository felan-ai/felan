import { mkdirSync, existsSync, readFileSync, writeFileSync, renameSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { HERE, isolatedRuntime, sleep } from './lib.mjs';
import { ownedProcesses } from './isolation.mjs';

export function daemonProbe(label, { census = false, profile = false, heap = false } = {}) {
  isolatedRuntime();
  const directory = join(process.env.HOME, `probe-${label}`);
  mkdirSync(directory);
  process.env.NODE_OPTIONS = `--import=${pathToFileURL(join(HERE, 'daemon-metrics-preload.mjs')).href}`;
  process.env.PERF_DAEMON_PROBE = directory;
  process.env.PERF_MODULE_CENSUS = census ? '1' : '0';
  for (const [name, enabled, suffix] of [['PERF_CPU_PROFILE', profile, 'cpuprofile'], ['PERF_HEAP_PROFILE', heap, 'heapprofile']]) {
    delete process.env[name];
    if (enabled) process.env[name] = `${process.env.PERF_ARTIFACT_PREFIX}-${label}.${suffix}`;
  }
  let id = 0;
  const read = async file => {
    const end = performance.now() + 15000;
    while (!existsSync(file)) {
      if (performance.now() > end) throw new Error(`Daemon probe timed out waiting for ${file}`);
      await sleep(10);
    }
    return JSON.parse(readFileSync(file, 'utf8'));
  };
  return {
    ready: () => read(join(directory, 'ready.json')),
    async mark(op, params = {}) {
      const request = { id: ++id, op, ...params };
      const path = join(directory, 'request.json');
      writeFileSync(`${path}.tmp`, JSON.stringify(request)); renameSync(`${path}.tmp`, path);
      const response = await read(join(directory, `${id}.json`));
      if (response.error) throw new Error(response.error);
      return response.result;
    },
  };
}

export async function waitForDaemonExit() {
  const runtime = isolatedRuntime();
  const end = performance.now() + 15000;
  while (ownedProcesses(runtime).some(item => item.command.includes('/daemon-host.js'))) {
    if (performance.now() > end) throw new Error('Isolated daemon did not exit within 15 seconds');
    await sleep(25);
  }
}

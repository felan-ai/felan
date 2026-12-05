#!/usr/bin/env node
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const [file, count = '9', ...extra] = process.argv.slice(2);
const trials = Number(count);
assert(file && !extra.length && Number.isInteger(trials) && trials > 0 && trials < 101,
  'Usage: startup.mjs <felan-binary> [trials]');
const binary = realpathSync(file);
const perf = process.platform === 'darwin' && {
  ...await import('../migration/tools/perf-compare/daemon.mjs'),
  ...await import('../migration/tools/perf-compare/isolation.mjs'),
};
assert(perf || process.platform === 'linux', 'The startup probe needs macOS or Linux.');

function versionFixture() {
  const root = mkdtempSync('/tmp/felan-version.');
  const directory = join(root, 'runtime');
  return { root, directory, work: root, env: {
    HOME: join(root, 'home'), FELAN_AGENT_DIR: join(directory, 'agent'), TMPDIR: join(root, 'tmp'),
    PATH: '/usr/bin:/bin', FELAN_DAEMON_FIXTURE_HOST_IO: '1', FELAN_SKIP_VERSION_CHECK: '1', PI_OFFLINE: '1',
  } };
}

const versionMs = [], helloMs = [];
for (let i = 0; i < trials; i++) {
  const fixture = perf ? perf.isolate('m1') : versionFixture();
  try {
    if (!perf) {
      for (const key of ['HOME', 'FELAN_AGENT_DIR', 'TMPDIR']) mkdirSync(fixture.env[key], { recursive: true, mode: 0o700 });
    }
    const start = performance.now();
    const version = spawnSync(binary, ['--daemon-runtime', fixture.directory, '--version'], {
      cwd: fixture.work, env: fixture.env, encoding: 'utf8', timeout: 10_000,
    });
    versionMs.push(performance.now() - start);
    assert.equal(version.status, 0, version.stderr || String(version.error));
    assert.match(version.stdout, /^\d+\.\d+\.\d+\n$/);
    if (perf) {
      fixture.env.FELAN_PACKAGING_BINARY = binary;
      const bridge = join(fixture.root, 'daemon');
      writeFileSync(bridge, '#!/bin/sh\nexec "$FELAN_PACKAGING_BINARY" --internal-daemon "$@"\n', { mode: 0o700 });
      const daemon = await perf.launch(fixture, bridge, 9, AbortSignal.timeout(30_000));
      helloMs.push(daemon.helloMs);
      daemon.client.close();
      await daemon.stop();
    }
  } finally {
    if (perf) await perf.cleanup(fixture);
    else rmSync(fixture.root, { recursive: true, force: true });
  }
}
const median = (data) => {
  const sorted = [...data].sort((a, b) => a - b);
  return (sorted[Math.floor((sorted.length - 1) / 2)] + sorted[Math.floor(sorted.length / 2)]) / 2;
};
console.log(JSON.stringify({ binary, trials, versionMedianMs: median(versionMs),
  helloMedianMs: helloMs.length ? median(helloMs) : null, versionMs, helloMs }));

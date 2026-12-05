import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { setMaxListeners } from 'node:events';
import { mkdirSync, readFileSync, realpathSync, renameSync, unlinkSync, writeFileSync } from 'node:fs';
import { cpus, loadavg, release, totalmem } from 'node:os';
import { basename, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';
import { gzipSync } from 'node:zlib';
import { launch, resources } from './daemon.mjs';
import { cleanup, isolate } from './isolation.mjs';
import { beginProfile } from './profile.mjs';
import { checkCases, markdown, summarize } from './report.mjs';
import { installSize } from './size.mjs';
import { caseNames, create, exercise, full, makeFixtureProvider, makeIdleProvider, smoke, streamWorkload } from './workloads.mjs';

const help = 'Usage: node migration/tools/perf-compare/run.mjs --rust /absolute/path/to/release/felan-daemon [--out label] [--smoke]';
const { values } = parseArgs({
  options: { rust: { type: 'string' }, out: { type: 'string' }, smoke: { type: 'boolean' }, help: { type: 'boolean' } },
});
if (values.help) {
  console.log(help);
  process.exit(0);
}
assert(process.platform === 'darwin', 'This runner requires macOS sandbox-exec, Apple ps, time -l, and sample');
assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
assert(values.rust?.startsWith('/'), help);
const rust = realpathSync(values.rust), node = process.version, policy = values.smoke ? smoke : full;
const label = values.out ?? new Date().toISOString().replaceAll(/[:.]/g, '-') + `-${process.pid}`;
assert.match(label, /^[a-zA-Z0-9][a-zA-Z0-9_-]*$/, 'Output label must be a single safe directory name');
const base = fileURLToPath(new URL('./results/', import.meta.url));
mkdirSync(base, { recursive: true, mode: 0o700 });
assert.equal(realpathSync(base), join(realpathSync(fileURLToPath(new URL('.', import.meta.url))), 'results'));
const out = join(base, label);
mkdirSync(out, { mode: 0o700 });

const repeats = values.smoke ? 1 : 10;
const idleMs = values.smoke ? 250 : 30_000;
const idleConcurrency = 4;
const controller = new AbortController(), { signal } = controller;
// The scripted provider uses one gate for a maximum of 16 simultaneous requests.
setMaxListeners(32);
setMaxListeners(32, signal);
for (const name of ['SIGINT', 'SIGTERM']) process.on(name, () => controller.abort(new Error(`Interrupted by ${name}`)));
const git = (args) =>
  execFileSync('/usr/bin/git', args, { cwd: fileURLToPath(new URL('../../../', import.meta.url)), encoding: 'utf8' }).trim();
const report = {
  format: 1,
  started: new Date().toISOString(),
  smoke: Boolean(values.smoke),
  repeats,
  idleMs,
  idleConcurrency,
  config: policy,
  sha: git(['rev-parse', 'HEAD']),
  loadStart: loadavg(),
  loadEnd: loadavg(),
  trials: [],
  profiles: [],
  machine: {
    platform: process.platform,
    arch: process.arch,
    release: release(),
    cpu: cpus()[0].model,
    cpus: cpus().length,
    memoryBytes: totalmem(),
    node,
  },
};
const hosts = ['m1', 'packaged'], engines = ['typescript', 'rust'];
const order = (round, list) => round % 2 ? [...list].reverse() : list;
const atomic = (name, content) => {
  const tmp = join(out, `${name}.tmp`);
  writeFileSync(tmp, content, { mode: 0o600 });
  renameSync(tmp, join(out, name));
};
function save() {
  report.loadEnd = loadavg();
  report.summary = summarize(report.trials);
  report.checks = checkCases(report.trials);
  atomic('report.json', JSON.stringify(report, null, 2) + '\n');
  atomic('report.md', markdown(report));
}
const scrub = (error, fixture) =>
  String(error instanceof Error ? error.message : error).replaceAll(fixture?.root ?? '\0', '<fixture>').trim();
const failure = (name, error, fixture) => ({ name, status: 'fail', reason: scrub(error, fixture) });
function makeRecord(row, fixture) {
  return async (name, fn) => {
    signal.throwIfAborted();
    try {
      const value = await fn();
      for (const { value: sample } of Object.values(value.metrics)) assert(Number.isFinite(sample), `Nonfinite metric: ${name}`);
      row.cases.push({ name, status: 'ok', ...value });
    } catch (error) {
      row.cases.push(failure(name, error, fixture));
      console.error(`${row.host}/${row.engine}/${name}: ${scrub(error, fixture)}`);
    }
  };
}

async function run(host, engine, trial) {
  const row = { host, engine, trial, warmup: trial === 0, cases: [] };
  report.trials.push(row);
  let fixture, fake, daemon;
  try {
    fixture = isolate(host);
    fake = await makeFixtureProvider(fixture, host, policy);
    daemon = await launch(fixture, engine === 'rust' ? rust : undefined, fake.port, signal);
    const record = makeRecord(row, fixture);
    await exercise({ fixture, fake, daemon, config: policy, signal }, record);
    daemon.client.close();
    await record('daemon.peak-rss', async () => ({ metrics: { peak: { value: await daemon.stop(), unit: 'bytes' } }, check: 'reaped' }));
  } catch (error) {
    for (const name of caseNames) if (!row.cases.some((item) => item.name === name)) row.cases.push(failure(name, error, fixture));
    console.error(`${host}/${engine}: ${scrub(error, fixture)}`);
  } finally {
    daemon?.client.close();
    fake?.close();
    if (fixture) {
      try {
        await cleanup(fixture);
        row.cleaned = true;
      } catch (error) {
        row.cases.push(failure('cleanup', error, fixture));
      }
    }
  }
  console.log(
    `${host}/${engine} ${trial ? `trial ${trial}` : 'warm-up'}: ${
      row.cases.filter((item) => item.status === 'ok').length
    }/${row.cases.length}`,
  );
}

async function idleRound(round) {
  const cohort = [];
  try {
    for (const host of order(round, hosts)) {
      for (const engine of order(round, engines)) {
        signal.throwIfAborted();
        const row = { host, engine, trial: round, warmup: round === 0, cases: [] };
        const member = { row };
        report.trials.push(row);
        cohort.push(member);
        try {
          member.fixture = isolate(host);
          member.fake = await makeIdleProvider(member.fixture, host);
          member.daemon = await launch(member.fixture, engine === 'rust' ? rust : undefined, member.fake.port, signal);
          await create(member.fixture, member.daemon.client);
          member.daemon.client.close();
        } catch (error) {
          row.cases.push(failure('idle', error, member.fixture));
        }
      }
    }
    const windows = cohort.filter((member) => !member.row.cases.length);
    if (!windows.length) return;
    await delay(values.smoke ? 100 : 3000, undefined, { signal });
    for (const member of windows) {
      try {
        member.start = { ...resources(member.daemon.pid), at: performance.now() };
      } catch (error) {
        member.row.cases.push(failure('idle', error, member.fixture));
      }
    }
    await delay(idleMs, undefined, { signal });
    for (const member of windows) {
      if (member.start) {
        await makeRecord(member.row, member.fixture)('idle', () => {
          const end = resources(member.daemon.pid), seconds = (performance.now() - member.start.at) / 1000;
          assert(seconds >= idleMs / 1000, 'Idle observation ended early');
          member.fake.verify();
          const used = end.cpu - member.start.cpu;
          return {
            metrics: {
              cpu: { value: used, unit: 's' },
              'cpu-percent': { value: used * 100 / seconds, unit: '% core' },
              rss: { value: end.rss, unit: 'bytes' },
              window: { value: seconds, unit: 's' },
            },
            check: 'detached and idle',
          };
        });
      }
    }
  } catch (error) {
    for (const member of cohort) if (!member.row.cases.length) member.row.cases.push(failure('idle', error, member.fixture));
  } finally {
    for (const { daemon, fixture, fake, row } of cohort) {
      daemon?.client.close();
      try {
        if (daemon) await daemon.stop();
      } catch (error) {
        row.cases.push(failure('idle.stop', error, fixture));
      }
      fake?.close();
      if (fixture) {
        try {
          await cleanup(fixture);
          row.cleaned = true;
        } catch (error) {
          row.cases.push(failure('cleanup', error, fixture));
        }
      }
    }
  }
  console.log(
    `idle ${round ? `trial ${round}` : 'warm-up'}: ${
      cohort.filter((member) => member.row.cases.every((row) => row.status === 'ok')).length
    }/${cohort.length}`,
  );
}

async function profile(host, name) {
  let fixture, fake, daemon;
  const path = join(out, `${host}-${name}.sample.txt`);
  try {
    fixture = isolate(host);
    fake = await makeFixtureProvider(fixture, host, policy, name);
    daemon = await launch(fixture, rust, fake.port, signal);
    let finish;
    const result = await streamWorkload({ fixture, fake, daemon, config: policy, signal }, name, async () => {
      finish = await beginProfile(fixture, daemon.checkedPid(), path);
    });
    const { start, ...summary } = await finish();
    fake.verify();
    const raw = `${basename(path)}.gz`;
    atomic(raw, gzipSync(readFileSync(path)));
    unlinkSync(path);
    report.profiles.push({ host, name, status: 'ok', raw, sampledStart: start, workloadMs: result.wallMs, ...summary });
  } catch (error) {
    report.profiles.push({ host, ...failure(name, error, fixture) });
  } finally {
    daemon?.client.close();
    try {
      if (daemon) await daemon.stop();
    } catch (error) {
      report.profiles.push({ host, ...failure(`${name}.stop`, error, fixture) });
    }
    fake?.close();
    if (fixture) {
      try {
        await cleanup(fixture);
      } catch (error) {
        report.profiles.push({ host, ...failure(`${name}.cleanup`, error, fixture) });
      }
    }
  }
}

try {
  try {
    report.size = installSize(rust);
  } catch (error) {
    report.sizeError = scrub(error);
  }
  for (let trial = 0; trial <= repeats; trial++) {
    for (const host of order(trial, hosts)) {
      for (const engine of order(trial, engines)) {
        signal.throwIfAborted();
        await run(host, engine, trial);
      }
    }
    save();
  }
  if (!values.smoke) {
    for (const host of hosts) {
      for (const name of ['long', 'concurrent-16']) {
        signal.throwIfAborted();
        await profile(host, name);
        save();
      }
    }
  }
  for (let round = 0; round <= repeats; round++) {
    signal.throwIfAborted();
    await idleRound(round);
    save();
  }
} catch (error) {
  report.runError = scrub(error);
} finally {
  report.finished = new Date().toISOString();
  save();
  console.log(`Results: ${out}`);
}
if (
  report.runError || report.sizeError || report.trials.some((trial) => trial.cases.some((row) => row.status !== 'ok')) ||
  report.checks.differences.length || report.profiles.some((row) => row.status !== 'ok')
) process.exitCode = 1;

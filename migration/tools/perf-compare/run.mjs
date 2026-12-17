import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { setMaxListeners } from 'node:events';
import { lstatSync, mkdirSync, readFileSync, realpathSync, renameSync, statSync, unlinkSync, writeFileSync } from 'node:fs';
import { cpus, loadavg, release, totalmem } from 'node:os';
import { basename, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { isDeepStrictEqual, parseArgs } from 'node:util';
import { gzipSync } from 'node:zlib';
import { launch, resources } from './daemon.mjs';
import { cleanup, isolate } from './isolation.mjs';
import { beginProfile } from './profile.mjs';
import { ownProcesses } from '../../session-cases/own-processes.mjs';
import { checkCases, markdown, summarize } from './report.mjs';
import { installSize } from './size.mjs';
import { caseNames, create, exercise, full, makeFixtureProvider, makeIdleProvider, measureStream, smoke, streamWorkload } from './workloads.mjs';

const help = 'Usage: node migration/tools/perf-compare/run.mjs --rust /absolute/path/to/release/felan-daemon [--out label] [--smoke]\n' +
  '  [--paced-only [--pace shared|process|bytes|busy ...]] [--budget-seconds N [--resume]]\n' +
  '  [--rust-baseline /absolute/path/to/unchanged/felan-daemon [--trials N]] [--max-load N]\n' +
  '  [--profiles-only --profile-threads 1|2|4|8] [--baseline-matrix]';
const { values } = parseArgs({
  options: {
    rust: { type: 'string' }, out: { type: 'string' }, smoke: { type: 'boolean' }, help: { type: 'boolean' },
    'paced-only': { type: 'boolean' }, pace: { type: 'string', multiple: true },
    'budget-seconds': { type: 'string' }, resume: { type: 'boolean' },
    'rust-baseline': { type: 'string' }, trials: { type: 'string' }, 'max-load': { type: 'string' },
    'profiles-only': { type: 'boolean' }, 'profile-threads': { type: 'string' },
    'baseline-matrix': { type: 'boolean' },
  },
});
if (values.help) {
  console.log(help);
  process.exit(0);
}
assert(process.platform === 'darwin', 'This runner requires macOS sandbox-exec, Apple ps, time -l, and sample');
assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
assert(values.rust?.startsWith('/'), help);
const rust = realpathSync(values.rust), node = process.version, policy = values.smoke ? smoke : full;
const pacedOnly = Boolean(values['paced-only']);
const profilesOnly = Boolean(values['profiles-only']);
const profileThreads = Number(values['profile-threads'] ?? 1);
assert([1, 2, 4, 8].includes(profileThreads), 'Expected 1, 2, 4 or 8 profile threads');
assert(!profilesOnly || (!pacedOnly && !values.smoke && !values['rust-baseline']), '--profiles-only requires full standalone profiles');
const paces = values.pace ?? ['shared'];
const baselinePath = values['rust-baseline'];
assert(baselinePath === undefined || (baselinePath.startsWith('/') && !pacedOnly), '--rust-baseline needs an absolute path and active trials');
const baseline = baselinePath === undefined ? undefined : realpathSync(baselinePath);
const matrix = baseline === undefined ? undefined : [1, 2, 4, 8];
const baselineMatrix = Boolean(values['baseline-matrix']);
assert(!baselineMatrix || matrix, '--baseline-matrix requires --rust-baseline');
assert(values.trials === undefined || (matrix && !values.smoke), '--trials requires a full Rust thread matrix');
const repeats = values.smoke ? 1 : Number(values.trials ?? 10);
assert(Number.isInteger(repeats) && repeats > 0, 'Expected a positive trial count');
const maxLoad = Number(values['max-load'] ?? 4);
assert(Number.isFinite(maxLoad) && maxLoad > 0, 'Expected a positive finite load limit');
assert(pacedOnly || !values.pace, '--pace requires --paced-only');
assert(paces.every((pace) => ['shared', 'process', 'bytes', 'busy'].includes(pace)), 'Unknown pacing mode');
assert.equal(new Set(paces).size, paces.length, 'Duplicate pacing mode');
assert(!values.resume || values.out, '--resume requires --out');
const budget = values['budget-seconds'] === undefined ? Infinity : Number(values['budget-seconds']);
assert(values['budget-seconds'] === undefined || (Number.isFinite(budget) && budget >= 45), '--budget-seconds requires at least 45 seconds');
const deadline = performance.now() + budget * 1000;
const label = values.out ?? new Date().toISOString().replaceAll(/[:.]/g, '-') + `-${process.pid}`;
assert.match(label, /^[a-zA-Z0-9][a-zA-Z0-9_-]*$/, 'Output label must be a single safe directory name');
const base = fileURLToPath(new URL('./results/', import.meta.url));
mkdirSync(base, { recursive: true, mode: 0o700 });
assert.equal(realpathSync(base), join(realpathSync(fileURLToPath(new URL('.', import.meta.url))), 'results'));
const out = join(base, label);
if (!values.resume) mkdirSync(out, { mode: 0o700 });
assert.equal(realpathSync(out), out, 'Result directory cannot be a symlink');

const idleMs = values.smoke ? 250 : 30_000;
const idleConcurrency = 4;
const controller = new AbortController(), { signal } = controller;
// The scripted provider uses one gate for a maximum of 16 simultaneous requests.
setMaxListeners(32);
setMaxListeners(32, signal);
for (const name of ['SIGINT', 'SIGTERM']) process.on(name, () => controller.abort(new Error(`Interrupted by ${name}`)));
const git = (args) =>
  execFileSync('/usr/bin/git', args, { cwd: fileURLToPath(new URL('../../../', import.meta.url)), encoding: 'utf8' }).trim();
const initial = {
  format: 1,
  started: new Date().toISOString(),
  smoke: Boolean(values.smoke),
  repeats,
  ...(matrix && { threadMatrix: matrix, rustBaseline: binaryStamp(baseline) }),
  ...(baselineMatrix && { baselineMatrix }),
  ...(values['max-load'] !== undefined && { maxLoad }),
  pacedOnly,
  ...(profilesOnly && { profilesOnly, profileThreads }),
  paces,
  nextStep: 0,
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
const reportFile = join(out, 'report.json');
if (values.resume) assert(lstatSync(reportFile).isFile(), 'Expected a regular report file');
const report = values.resume ? JSON.parse(readFileSync(reportFile, 'utf8')) : initial;
if (values.resume) {
  for (const key of ['format', 'sha', 'smoke', 'pacedOnly', 'profilesOnly', 'profileThreads', 'paces', 'config', 'machine', 'repeats', 'threadMatrix', 'baselineMatrix', 'rustBaseline', 'maxLoad']) {
    assert(isDeepStrictEqual(report[key], initial[key]), `Cannot resume with different ${key}`);
  }
  assert(!report.finished, 'Cannot resume a finished run');
  assert(isDeepStrictEqual(report.rustBinary, binaryStamp()), 'Cannot resume with a different Rust binary');
} else report.rustBinary = binaryStamp();
function binaryStamp(path = rust) {
  const { size, mtimeMs } = statSync(path);
  return { size, mtimeMs };
}
const hosts = ['m1', 'packaged'];
const engines = matrix ? ['typescript', 'baseline', ...(baselineMatrix ? matrix.slice(1).map((n) => `baseline-${n}`) : []), ...matrix.map((n) => `rust-${n}`)] : ['typescript', 'rust'];
const threadCounts = new Map(matrix?.flatMap((n) => [[`rust-${n}`, n], [`baseline-${n}`, n]]));
const order = (round, list) => round % 2 ? [...list].reverse() : list;
const atomic = (name, content) => {
  const tmp = join(out, `${name}.${process.pid}.tmp`);
  writeFileSync(tmp, content, { mode: 0o600, flag: 'wx' });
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

const pacedCases = ['stream.long', 'stream.fanout', 'provider.verify'];
async function run(host, engine, trial, pace, load) {
  const row = { host, engine, trial, ...(pacedOnly && { pace }), load, warmup: trial === 0, cases: [] };
  report.trials.push(row);
  let fixture, fake, daemon;
  try {
    fixture = isolate(host);
    fake = await makeFixtureProvider(fixture, host, policy, pacedOnly ? 'paced' : undefined, pace);
    if (threadCounts.has(engine)) fixture.env.FELAN_DAEMON_THREADS = String(threadCounts.get(engine));
    const binary = engine === 'typescript' ? undefined : engine.startsWith('baseline') ? baseline : rust;
    daemon = await launch(fixture, binary, fake.port, signal);
    const record = makeRecord(row, fixture);
    const context = { fixture, fake, daemon, config: policy, signal, pace };
    if (pacedOnly) {
      for (const label of ['long', 'fanout']) await record(`stream.${label}`, () => measureStream(context, label));
      await record('provider.verify', async () => {
        await fake.verify();
        return { metrics: {}, check: 'all scripted requests consumed' };
      });
    } else await exercise(context, record);
    daemon.client.close();
    if (pacedOnly) await daemon.stop();
    else await record('daemon.peak-rss', async () => ({ metrics: { peak: { value: await daemon.stop(), unit: 'bytes' } }, check: 'reaped' }));
  } catch (error) {
    for (const name of pacedOnly ? [...pacedCases, 'daemon.stop'] : caseNames) if (!row.cases.some((item) => item.name === name)) row.cases.push(failure(name, error, fixture));
    console.error(`${host}/${engine}: ${scrub(error, fixture)}`);
  } finally {
    daemon?.client.close();
    fake?.close?.();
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
    `${host}/${engine}${pacedOnly ? `/${pace}` : ''} load ${load[0].toFixed(2)} ${trial ? `trial ${trial}` : 'warm-up'}: ${
      row.cases.filter((item) => item.status === 'ok').length
    }/${row.cases.length}`,
  );
}

async function idleRound(round, load) {
  const cohort = [];
  try {
    for (const host of order(round, hosts)) {
      for (const engine of order(round, engines)) {
        signal.throwIfAborted();
        const row = { host, engine, trial: round, load, warmup: round === 0, cases: [] };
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
    `idle load ${load[0].toFixed(2)} ${round ? `trial ${round}` : 'warm-up'}: ${
      cohort.filter((member) => member.row.cases.every((row) => row.status === 'ok')).length
    }/${cohort.length}`,
  );
}

async function profile(host, name, load) {
  let fixture, fake, daemon;
  const path = join(out, `${host}-${name}.sample.txt`);
  try {
    fixture = isolate(host);
    fake = await makeFixtureProvider(fixture, host, policy, name);
    fixture.env.FELAN_DAEMON_THREADS = String(profileThreads);
    daemon = await launch(fixture, rust, fake.port, signal);
    const idleRss = resources(daemon.pid).rss;
    let finish;
    const result = await streamWorkload({ fixture, fake, daemon, config: policy, signal }, name, async () => {
      finish = await beginProfile(fixture, daemon.checkedPid(), path);
    });
    const { start, ...summary } = await finish();
    await fake.verify();
    const raw = `${basename(path)}.gz`;
    atomic(raw, gzipSync(readFileSync(path)));
    unlinkSync(path);
    report.profiles.push({ host, name, threads: profileThreads, status: 'ok', raw, load, idleRss, sampledStart: start, workloadMs: result.wallMs, cpuSeconds: result.cpuSeconds, timing: result.timing?.raw, ...summary });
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

function schedule() {
  const steps = [];
  if (profilesOnly) return hosts.flatMap((host) => ['burst', 'concurrent-16'].map((name) => ({ kind: 'profile', host, name })));
  for (let trial = 0; trial <= repeats; trial++) {
    for (const pace of order(trial, paces)) {
      for (const host of order(trial, hosts)) {
        const roundEngines = matrix ? engines.map((_, i) => engines[(i + trial) % engines.length]) : order(trial, engines);
        for (const engine of roundEngines) steps.push({ kind: 'active', pace, host, engine, trial });
      }
    }
  }
  if (!pacedOnly && !matrix) {
    if (!values.smoke) {
      for (const host of hosts) {
        for (const name of ['long', 'concurrent-16']) steps.push({ kind: 'profile', host, name });
      }
    }
    for (let round = 0; round <= repeats; round++) steps.push({ kind: 'idle', round });
  }
  return steps;
}

// The verification starts this runner, so the runner's own ancestors do not hold the slot.
const slotHeld = (own = ownProcesses()) => execFileSync('/bin/ps', ['-axww', '-o', 'pid=,command='], { encoding: 'utf8', timeout: 5000 })
  .split('\n').some((row) => !own.has(Number(row.trimStart().split(/\s+/, 1)[0])) &&
    /(?:^|\s)(?:[^\s]+\/)?(?:(?:session|cli|acp|tui)-compare\/run\.mjs|perf-compare\/(?:run|stress)\.mjs|verify\/run\.sh|linux-check\/run\.sh)(?:\s|$)/.test(row));
const readLoad = () => execFileSync('/usr/sbin/sysctl', ['-n', 'vm.loadavg'], { encoding: 'utf8', timeout: 5000 })
  .trim().slice(1, -1).trim().split(/\s+/).map(Number);
async function quietLoad(latestStart) {
  const waitUntil = performance.now() + 20 * 60_000;
  let announced = false;
  while (performance.now() < latestStart) {
    signal.throwIfAborted();
    const load = readLoad();
    const busy = slotHeld();
    if (!busy && load[0] <= maxLoad) return load;
    if (!announced) {
      console.log(`Waiting for ${busy ? 'the comparison slot' : `load ${load[0].toFixed(2)} to drop to ${maxLoad}`}`);
      announced = true;
    }
    assert(performance.now() < waitUntil, 'The machine did not become quiet within 20 minutes');
    await delay(Math.min(5000, Math.max(0, latestStart - performance.now())), undefined, { signal });
  }
}

try {
  if (!pacedOnly && !profilesOnly && !matrix && !report.size && !report.sizeError) {
    try {
      report.size = installSize(rust);
    } catch (error) {
      report.sizeError = scrub(error);
    }
  }
  const steps = schedule();
  while (report.nextStep < steps.length) {
    const step = steps[report.nextStep];
    const load = await quietLoad(deadline - (step.kind === 'idle' ? idleMs + 8000 : 10_000));
    if (!load) break;
    if (step.kind === 'active') await run(step.host, step.engine, step.trial, step.pace, load);
    else if (step.kind === 'profile') await profile(step.host, step.name, load);
    else await idleRound(step.round, load);
    report.nextStep++;
  }
  if (report.nextStep === steps.length) report.finished = new Date().toISOString();
  else console.log(`Paused after ${report.nextStep}/${steps.length} steps. Resume with the same options and --resume.`);
} catch (error) {
  report.runError = scrub(error);
  report.finished = new Date().toISOString();
} finally {
  save();
  console.log(`Results: ${out}`);
}
if (
  report.runError || report.sizeError || report.trials.some((trial) => trial.cases.some((row) => row.status !== 'ok')) ||
  (report.finished && report.checks.differences.length) || report.profiles.some((row) => row.status !== 'ok')
) process.exitCode = 1;

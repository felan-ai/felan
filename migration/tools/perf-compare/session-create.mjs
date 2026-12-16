import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { loadavg } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { ownProcesses } from '../../session-cases/own-processes.mjs';
import { launch } from './daemon.mjs';
import { cleanup, isolate, sandboxProfile } from './isolation.mjs';
import { statistics } from './report.mjs';
import { create, full, makeFixtureProvider } from './workloads.mjs';

const dependencies = new Set(['claude', 'agy']);
const now = () => performance.timeOrigin + performance.now();
const comparison = /(?:^|\s)(?:[^\s]+\/)?(?:(?:session|cli|acp|tui)-compare\/run\.mjs|perf-compare\/(?:run|stress|session-create)\.mjs|verify\/run\.sh|linux-check\/run\.sh)(?:\s|$)/;
const usage = `node migration/tools/perf-compare/session-create.mjs --rust /absolute/path/to/felan-daemon
  [--rust-baseline /absolute/path/to/unchanged/felan-daemon] [--trials N] [--max-load N]
  [--trace [--warm-probes] [--expect-no-repeat]] [--agy]
--trace logs fixture program starts, exits and repeats. It changes what is timed.
--warm-probes runs the tracing stubs once before daemon launch to separate cold executable launch from session work.
--agy removes PI_OFFLINE but leaves the network sandbox and failing agy stand-in in place.`;

function traceTools(fixture) {
  const log = join(fixture.root, 'probe-log');
  writeFileSync(log, '');
  const programs = [['bin', 'git', 128], ['offline-bin', 'claude', 127], ['offline-bin', 'agy', 127]];
  for (const [dir, name, code] of programs) {
    writeFileSync(join(fixture.root, dir, name), `#!/bin/zsh -f
zmodload zsh/datetime
printf 'start\t%d\t%s\t%s\t%s\n' "$$" '${name}' "$*" "$EPOCHREALTIME" >> '${log}'
printf 'end\t%d\t%d\t%s\n' "$$" '${code}' "$EPOCHREALTIME" >> '${log}'
exit ${code}
`);
  }
  return { log, programs };
}

export function probeCalls(text, since) {
  const calls = [], pending = new Map();
  for (const line of text.trimEnd().split('\n')) {
    if (!line) continue;
    const [event, pid, name, rest, start] = line.split('\t');
    if (event === 'start') {
      const at = Number(start) * 1000;
      if (at >= since) {
        const call = { name, args: rest, startMs: at - since };
        pending.set(pid, call);
        calls.push(call);
      }
    } else {
      assert.equal(event, 'end', `Unknown probe event: ${event}`);
      const call = pending.get(pid);
      if (call) {
        call.endMs = Number(rest) * 1000 - since;
        call.code = Number(name);
        pending.delete(pid);
      }
    }
  }
  return calls;
}

export function repeatedProbes(first, second) {
  return second.filter((next) => dependencies.has(next.name) && next.code !== undefined &&
    first.some((prior) => prior.name === next.name && prior.args === next.args && prior.code === next.code));
}

async function measure(host, binary, { trace, warmProbes, agy }, signal) {
  const fixture = isolate(host);
  let fake, daemon;
  try {
    if (agy) delete fixture.env.PI_OFFLINE;
    const tools = trace ? traceTools(fixture) : undefined;
    fake = await makeFixtureProvider(fixture, host, full);
    if (warmProbes) {
      const args = ['-p', sandboxProfile(fixture, fake.port)];
      for (const [dir, name, code] of tools.programs) {
        if (!dependencies.has(name)) continue;
        assert.throws(() => execFileSync('/usr/bin/sandbox-exec', [...args, join(fixture.root, dir, name), '--version'], {
          cwd: fixture.work, env: fixture.env, timeout: 5000,
        }), { status: code });
      }
    }
    const started = now();
    daemon = await launch(fixture, binary, fake.port, signal);
    const { client } = daemon;
    const calls = (since) => tools && probeCalls(readFileSync(tools.log, 'utf8'), since);
    const startup = calls(started);
    for (const op of ['host.status', 'sessions.list']) {
      for (let n = 0; n < 23; n++) await client.request(op, op === 'sessions.list' ? { cwd: fixture.work } : {});
    }
    const samples = [];
    for (let n = 0; n < 2; n++) {
      const start = now();
      const { result, ms } = await create(fixture, client);
      assert(result.sessionId, 'No created session ID');
      samples.push({ wallMs: ms, probes: calls(start) });
    }
    client.close();
    await daemon.stop();
    return { startup, samples, repeated: tools && repeatedProbes(samples[0].probes, samples[1].probes) };
  } finally {
    daemon?.client.close();
    fake?.close();
    await cleanup(fixture);
  }
}

async function quietLoad(max, signal) {
  const own = ownProcesses();
  const deadline = performance.now() + 20 * 60_000;
  let announced = false;
  for (;;) {
    signal.throwIfAborted();
    const load = loadavg()[0];
    const busy = execFileSync('/bin/ps', ['-axww', '-o', 'pid=,command='], { encoding: 'utf8', timeout: 5000 })
      .split('\n').some((row) => !own.has(Number(row.trimStart().split(/\s+/, 1)[0])) && comparison.test(row));
    if (!busy && load <= max) return load;
    if (!announced) {
      console.error(`Waiting for ${busy ? 'the comparison slot' : `load ${load.toFixed(2)} to drop to ${max}`}`);
      announced = true;
    }
    assert(performance.now() < deadline, 'The machine did not become quiet within 20 minutes');
    await delay(5000, undefined, { signal });
  }
}

async function main() {
  const { values } = parseArgs({ options: {
    rust: { type: 'string' }, 'rust-baseline': { type: 'string' }, trials: { type: 'string' }, 'max-load': { type: 'string' },
    trace: { type: 'boolean' }, 'warm-probes': { type: 'boolean' }, agy: { type: 'boolean' }, help: { type: 'boolean' },
    'expect-no-repeat': { type: 'boolean' },
  } });
  if (values.help) {
    console.log(usage);
    return;
  }
  assert.equal(process.platform, 'darwin', 'Use macOS');
  assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
  assert(values.rust?.startsWith('/'), usage);
  assert(!values['rust-baseline'] || values['rust-baseline'].startsWith('/'), usage);
  const repeats = Number(values.trials ?? 1), max = Number(values['max-load'] ?? 4);
  assert(Number.isInteger(repeats) && repeats > 0);
  assert(Number.isFinite(max) && max > 0);
  assert(values.trace || !(values['warm-probes'] || values['expect-no-repeat']), 'Probe checks need --trace');
  const engines = [['typescript', undefined], ['rust', realpathSync(values.rust)]];
  if (values['rust-baseline']) engines.push(['baseline', realpathSync(values['rust-baseline'])]);
  const controller = new AbortController(), { signal } = controller;
  for (const name of ['SIGINT', 'SIGTERM']) process.on(name, () => controller.abort(new Error(`Interrupted by ${name}`)));
  const rows = [];
  for (let trial = 0; trial <= repeats; trial++) {
    for (const host of ['packaged', 'm1']) {
      for (let i = 0; i < engines.length; i++) {
        const [engine, binary] = engines[(trial + i) % engines.length];
        const load = await quietLoad(max, signal);
        const result = await measure(host, binary, { trace: values.trace, warmProbes: values['warm-probes'], agy: values.agy }, signal);
        const row = { host, engine, load, trial, ...result };
        rows.push(row);
        console.log(JSON.stringify(row));
        if (engine === 'rust' && host === 'packaged' && values['expect-no-repeat']) {
          assert(result.samples[0].probes.some(({ name, code }) => dependencies.has(name) && code !== undefined), 'Fixture did not run a dependency probe');
          assert.deepEqual(result.repeated, [], 'Second sessions.create repeated a dependency probe');
        }
      }
    }
  }
  for (const host of ['packaged', 'm1']) {
    for (const [engine] of engines) {
      const selected = rows.filter((row) => row.trial && row.engine === engine && row.host === host);
      console.log(JSON.stringify({ host, engine, metric: 'sessions.create.wall', first: statistics(selected.map((row) => row.samples[0].wallMs)),
        second: statistics(selected.map((row) => row.samples[1].wallMs)), loads: selected.map((row) => row.load) }));
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main();

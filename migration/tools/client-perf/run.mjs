import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, realpathSync, renameSync, rmdirSync, statSync, writeFileSync } from 'node:fs';
import { cpus, loadavg, release, totalmem } from 'node:os';
import { isAbsolute, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { safe, tmp } from '../tui-compare/fixture.mjs';
import { diagnostic, dispose, makeFixture, prestart, stageClients } from './fixture.mjs';
import { cases, markdown, results } from './report.mjs';
import { Terminal } from './terminal.mjs';
import { full, idle, page, ready, reply, scenario, seedHistory, smoke, type } from './workloads.mjs';

const help = 'Usage: node migration/tools/client-perf/run.mjs --rust-client /absolute/felan --rust-daemon /absolute/felan-daemon --client-commit SHA --daemon-commit SHA [--smoke] [--out label]';
const { values } = parseArgs({ options: { help: { type: 'boolean' }, smoke: { type: 'boolean' }, out: { type: 'string' },
  'rust-client': { type: 'string' }, 'rust-daemon': { type: 'string' }, 'client-commit': { type: 'string' }, 'daemon-commit': { type: 'string' } } });
if (values.help) { console.log(help); process.exit(0); }
assert(process.platform === 'darwin' && process.version === 'v22.23.4', 'Use macOS and Node 22.23.4');
for (const name of ['rust-client', 'rust-daemon']) assert(values[name] && isAbsolute(values[name]), help);
for (const name of ['client-commit', 'daemon-commit']) assert.match(values[name] ?? '', /^[0-9a-f]{7,40}$/, help);
const binary = safe(realpathSync(values['rust-daemon'])), rustClient = safe(realpathSync(values['rust-client']));
const label = values.out ?? new Date().toISOString().replaceAll(/[:.]/g, '-') + `-${process.pid}`;
assert.match(label, /^[a-zA-Z0-9][a-zA-Z0-9_-]*$/);
const base = fileURLToPath(new URL('./results/', import.meta.url)).replace(/\/$/, '');
const out = join(base, label), config = values.smoke ? smoke : full, repeats = values.smoke ? 1 : 10;
const git = args => execFileSync('/usr/bin/git', args, { cwd: fileURLToPath(new URL('../../../', import.meta.url)), encoding: 'utf8' }).trim();
const hash = path => createHash('sha256').update(readFileSync(path)).digest('hex');
const { nodeBytes, packageBytes, packageCount } = JSON.parse(readFileSync(new URL('../perf-compare/after-pf2/report.json', import.meta.url), 'utf8')).size;
const report = { format: 1, started: new Date().toISOString(), smoke: Boolean(values.smoke), repeats, config,
  sha: git(['rev-parse', 'HEAD']), rustBuild: { client: values['client-commit'], daemon: values['daemon-commit'], clientHash: hash(rustClient), daemonHash: hash(binary) },
  size: { nodeBytes, packageBytes, packageCount, rustBytes: statSync(rustClient).size },
  machine: { platform: process.platform, arch: process.arch, release: release(), cpu: cpus()[0].model, cpus: cpus().length, memoryBytes: totalmem(), node: process.version },
  loadStart: loadavg(), loadEnd: loadavg(), trials: [] };
const controller = new AbortController(), { signal } = controller;
for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => controller.abort(Error(`Interrupted by ${sig}`)));
const lock = join(tmp, `felan-client-perf-${process.getuid()}.lock`);
try { mkdirSync(lock, { mode: 0o700 }); } catch (error) {
  if (error.code === 'EEXIST') throw Error(`Refusing existing benchmark lock ${lock}. Check for an active run before removing a stale lock.`);
  throw error;
}
let build, outputReady = false;
const order = (round, list) => round % 2 ? [...list].reverse() : list;
function save() {
  report.loadEnd = loadavg();
  report.checks = results(report.trials);
  for (const [name, content] of [['report.json', JSON.stringify(report) + '\n'], ['report.md', markdown(report)]]) {
    writeFileSync(join(out, `${name}.tmp`), content);
    renameSync(join(out, `${name}.tmp`), join(out, name));
  }
}
function fail(row, name, error, side, term) {
  const scrub = text => String(text).replaceAll(side?.root ?? '\0', '<fixture>').replaceAll(build?.directory ?? '\0', '<build>');
  const reason = scrub(error?.message ?? error).split('\n')[0].slice(0, 360);
  row.cases.push({ name, error: reason, ...(term && { screen: scrub(term.text), bytes: term.bytes }), ...(side && { log: scrub(diagnostic(side)) }) });
  console.error(`${row.daemon}/${row.client}/${row.round}/${name}: ${reason}`);
}
const saveCase = (row, name, value, keys = Object.keys(cases[name])) => {
  const metrics = Object.fromEntries(keys.map(key => {
    assert.equal(value.metrics[key]?.unit, cases[name][key], `${name}.${key} has wrong or missing unit`);
    return [key, value.metrics[key]];
  }));
  row.cases.push({ name, ...value, metrics });
};
async function open(row, name) {
  signal.throwIfAborted();
  const side = await makeFixture(build, row.client, row.daemon, binary, scenario(name, config));
  const member = { row, side };
  try {
    if (name === 'warm') await prestart(side, build, row.daemon, signal);
    const args = name === 'history' ? ['--session', seedHistory(side, config.turns)] : [];
    member.term = new Terminal(side, args, signal);
    member.ready = await ready(member.term, name === 'history' ? config.turns : 0, signal);
    if (!['stream', 'tools'].includes(name)) side.model.verify();
  } catch (error) { member.error = error; }
  return member;
}
async function close({ side, term, row }) {
  try { return await term?.close(); }
  catch (error) { fail(row, 'cleanup.pty', error, side, term); }
  finally {
    side.status?.close();
    try { await dispose(side); } catch (error) { fail(row, 'cleanup.fixture', error, side); }
  }
}
async function exercise(row, name, names, run) {
  let member;
  try {
    member = await open(row, name);
    if (member.error) throw member.error;
    await run(member);
  } catch (error) {
    for (const name of names) if (!row.cases.some(item => item.name === name)) fail(row, name, error, member?.side, member?.term);
  } finally { if (member && !member.closed) await close(member); }
}
async function round(index) {
  const rows = [], cohort = [];
  for (const daemon of order(index, ['ts', 'rust'])) for (const client of order(index, ['ts', 'rust'])) {
    const row = { daemon, client, round: index, warmup: index === 0, cases: [] };
    rows.push(row); report.trials.push(row);
  }
  for (const row of rows) {
    signal.throwIfAborted();
    await exercise(row, 'cold', ['start.cold', 'memory.ready', 'typing.empty'], async ({ term, ready }) => {
      saveCase(row, 'start.cold', ready);
      saveCase(row, 'memory.ready', ready);
      saveCase(row, 'typing.empty', await type(term, config.keys, 0));
    });
    await exercise(row, 'warm', ['start.warm', 'typing.draft'], async ({ term, ready }) => {
      saveCase(row, 'start.warm', ready);
      saveCase(row, 'typing.draft', await type(term, config.keys, config.draft));
    });
    await exercise(row, 'history', ['history.open', 'history.page'], async ({ term, ready }) => {
      saveCase(row, 'history.open', ready);
      saveCase(row, 'history.page', await page(term, config.pages, config.turns));
    });
    await exercise(row, 'stream', ['stream'], async member => {
      const value = await reply(member.term, 'stream', config, signal);
      const peak = await close(member); member.closed = true;
      assert(peak > 0, 'No client peak RSS from wait4');
      value.metrics.peak = { value: peak, unit: 'bytes' };
      saveCase(row, 'stream', value);
    });
    await exercise(row, 'tools', ['tools'], async ({ term }) => saveCase(row, 'tools', await reply(term, 'tools', config, signal)));
  }
  try {
    for (const row of rows) {
      let member;
      try {
        member = await open(row, 'idle');
        if (member.error) throw member.error;
        cohort.push(member);
      } catch (error) {
        fail(row, 'idle', error, member?.side, member?.term);
        if (member) await close(member);
      }
    }
    if (cohort.length) await idle(cohort.map(member => member.term), config.idleMs, signal, (term, run) => {
      const { row, side } = cohort.find(member => member.term === term);
      try { saveCase(row, 'idle', run()); } catch (error) { fail(row, 'idle', error, side, term); }
    });
  } finally { for (const member of cohort) await close(member); }
  console.log(`Round ${index}: ${rows.reduce((n, row) => n + row.cases.filter(item => !item.error).length, 0)}/${rows.length * Object.keys(cases).length} workloads completed`);
}
try {
  if (!values.smoke) {
    const ps = execFileSync('/bin/ps', ['-axww', '-o', 'command='], { encoding: 'utf8' });
    assert(!ps.split('\n').some(line => /^\s*\S*\bnode\b.*(?:tui-compare|perf-compare)\/run\.mjs/.test(line) && !line.includes('client-perf/run.mjs')), 'Another comparison is active');
  }
  mkdirSync(base, { recursive: true, mode: 0o700 });
  assert.equal(base, realpathSync(base));
  mkdirSync(out, { mode: 0o700 }); outputReady = true;
  build = stageClients(rustClient);
  for (let index = 0; index <= repeats; index++) { await round(index); save(); }
} catch (error) {
  report.runError = error.message;
  console.error(error);
} finally {
  try {
    try { build?.remove(); } catch (error) { report.runError ??= error.message; }
    report.finished = new Date().toISOString();
    if (outputReady) { save(); console.log(`Results: ${out}`); }
  } finally { rmdirSync(lock); }
}
if (report.runError || report.checks.failures.length || report.checks.differences.length) process.exitCode = 1;

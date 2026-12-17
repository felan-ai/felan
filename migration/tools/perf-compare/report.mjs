import assert from 'node:assert/strict';
import { isDeepStrictEqual } from 'node:util';

export function statistics(values) {
  assert(values.length && values.every(Number.isFinite), 'Expected finite samples');
  const sorted = [...values].sort((a, b) => a - b), n = sorted.length;
  const median = (sorted[(n - 1) >> 1] + sorted[n >> 1]) / 2;
  const min = sorted[0], max = sorted[n - 1];
  return { n, median, p95: sorted[Math.ceil(n * 0.95) - 1], min, max, spread: max - min };
}

const groupName = ({ host, pace }) => pace ? `${host}/${pace}` : host;

export function summarize(trials) {
  const groups = new Map();
  for (const trial of trials) {
    if (trial.warmup) continue;
    for (const row of trial.cases) {
      for (const [metric, { value, unit }] of Object.entries(row.metrics ?? {})) {
        const key = `${groupName(trial)}/${row.name}.${metric}/${trial.engine}`;
        if (!groups.has(key)) groups.set(key, { host: trial.host, pace: trial.pace, engine: trial.engine, name: `${row.name}.${metric}`, unit, samples: [] });
        const item = groups.get(key);
        assert.equal(item.unit, unit, `Unit changed for ${key}`);
        item.samples.push(value);
      }
    }
  }
  return [...groups.values()].map(({ samples, ...item }) => ({ ...item, ...statistics(samples) }));
}

export function checkCases(trials) {
  const references = {}, differences = [];
  for (const trial of trials) {
    if (trial.engine === 'typescript' && !trial.warmup) {
      for (const row of trial.cases) {
        if (row.status === 'ok') {
          const key = `${groupName(trial)}/${row.name}`;
          if (!Object.hasOwn(references, key)) references[key] = row.check;
        }
      }
    }
  }
  let matched = 0;
  for (const trial of trials) {
    if (!trial.warmup) {
      for (const row of trial.cases) {
        if (row.status === 'ok') {
          const key = `${groupName(trial)}/${row.name}`;
          if (!Object.hasOwn(references, key) || !isDeepStrictEqual(row.check, references[key])) {
            differences.push({
              host: trial.host,
              pace: trial.pace,
              trial: trial.trial,
              engine: trial.engine,
              name: row.name,
              reason: !Object.hasOwn(references, key) ? 'No successful TypeScript recording' : 'Outcome differs from TypeScript',
              actual: row.check,
            });
          } else if (trial.engine !== 'typescript') matched++;
        }
      }
    }
  }
  return { references, matched, differences };
}

const escape = (text) => String(text).replaceAll('|', '\\|').replaceAll('\n', ' ');
const num = (value, unit) =>
  unit === 'bytes' ? (value / 2 ** 20).toFixed(2) : ['B', 'frames', 'count'].includes(unit) ? String(value) : value.toFixed(3);
const cell = (row, unit) => row ? `${num(row.median, unit)} / ${num(row.p95, unit)} / ${num(row.spread, unit)} [${row.n}]` : 'n/a';
const delta = (before, after) =>
  before?.unit === after?.unit && before?.median ? `${((after.median / before.median - 1) * 100).toFixed(1)}%` : 'n/a';

function table(before, after, key, left, right) {
  const old = new Map(before.map((row) => [key(row), row])), next = new Map(after.map((row) => [key(row), row]));
  return [
    `| Metric | Unit | ${left} | ${right} | Median change |`,
    '| --- | --- | ---: | ---: | ---: |',
    ...[...new Set([...old.keys(), ...next.keys()])].map((name) => {
      const a = old.get(name), b = next.get(name), unit = name.endsWith('.snapshot') ? 'B' : b?.unit ?? a.unit;
      return `| ${escape(name)} | ${unit === 'bytes' ? 'MiB' : unit} | ${cell(a, unit)} | ${cell(b, unit)} | ${delta(a, b)} |`;
    }),
  ].join('\n');
}

function trialLoads(trials) {
  const groups = new Map();
  for (const trial of trials) {
    if (trial.warmup || !trial.load) continue;
    const key = `${groupName(trial)}/${trial.engine}/${trial.cases.some(({ name }) => name === 'idle') ? 'idle' : 'active'}`;
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(trial.load[0]);
  }
  if (!groups.size) return [];
  return [
    '## Load before trials',
    '',
    'One-minute load average before each measured trial, in run order.',
    '',
    '| Host, mode, daemon and workload | Load |',
    '| --- | --- |',
    ...[...groups].map(([key, values]) => `| ${escape(key)} | ${values.map((n) => n.toFixed(2)).join(', ')} |`),
    '',
  ];
}

export function markdown(report) {
  const { summary, machine, loadStart, loadEnd, size, profiles, checks, trials } = report;
  const failures = trials.flatMap((trial) => trial.cases.filter((row) => row.status !== 'ok').map((row) => ({ ...trial, ...row })));
  const notes = new Map();
  for (const row of [...failures, ...checks.differences, ...profiles.filter((row) => row.status !== 'ok')]) {
    const message = `${groupName(row)}/${row.engine ?? 'rust'}/${row.name}: ${row.reason}`;
    notes.set(message, (notes.get(message) ?? 0) + 1);
  }
  const load = (vals) => vals.map((n) => n.toFixed(2)).join(', ');
  return [
    '# Daemon performance comparison',
    '',
    `${machine.platform} ${machine.release}, ${machine.arch}, ${machine.cpu}; Node ${machine.node}.`,
    `Load averages at start: ${load(loadStart)}. At end: ${load(loadEnd)}.`,
    'These numbers are indicative. Concurrent builds, scheduling, and disk cache state can affect measurements.',
    '',
    ...(report.runError ? [`Run did not complete: ${escape(report.runError)}.`, ''] : []),
    'Cells show median / p95 / spread [successful measured samples]. Spread is max minus min. Each daemon and host drops its first trial.',
    'Frame counts are separate observations. Stream checks require contiguous offsets and identical complete text, not identical frame boundaries.',
    'Paced stream wall time ends at the later of run idle and message completion. Provider-to-client timings use the socket receipt of the chunk that completes the frame.',
    '',
    ...(report.threadMatrix ? [
      `Configured one-minute load limit: ${report.maxLoad ?? 4}.`,
      '',
      ...report.threadMatrix.flatMap((threads) => [
        table(
          summary.filter((row) => row.engine === (report.baselineMatrix && threads !== 1 ? `baseline-${threads}` : 'baseline')),
          summary.filter((row) => row.engine === `rust-${threads}`),
          (row) => `${groupName(row)}/${row.name}`,
          report.baselineMatrix ? `Unchanged Rust with ${threads} ${threads === 1 ? 'thread' : 'threads'}` : 'Unchanged Rust',
          `Rust with ${threads} ${threads === 1 ? 'thread' : 'threads'}`,
        ),
        '',
      ]),
    ] : [
      table(
        summary.filter((row) => row.engine === 'typescript'),
        summary.filter((row) => row.engine === 'rust'),
        (row) => `${groupName(row)}/${row.name}`,
        'TypeScript',
        'Rust',
      ),
      '',
    ]),
    ...trialLoads(trials),
    '## Install size',
    '',
    size
      ? `Node: ${num(size.nodeBytes, 'bytes')} MiB. TypeScript packages: ${
        num(size.packageBytes, 'bytes')
      } MiB across ${size.packageCount} package directories. TypeScript total: ${
        num(size.nodeBytes + size.packageBytes, 'bytes')
      } MiB. Rust binary: ${num(size.rustBytes, 'bytes')} MiB.`
      : report.sizeError ?? 'Not measured.',
    '',
    `## Outcomes`,
    '',
    `Recorded ${
      Object.keys(checks.references).length
    } TypeScript cases. ${checks.matched} Rust observations matched. ${failures.length} cases failed. ${checks.differences.length} successful observations had no matching TypeScript result.`,
    '',
    ...[...notes].map(([message, count]) => `- ${escape(message)} (${count})`),
    ...(notes.size ? [] : ['No unsuccessful or unmatched cases.']),
    '',
    '## Rust profiles',
    '',
    'Apple sample thread-stack hits. Known waits are excluded from the shares. These are sample counts, not measured CPU durations. An active but unclassified stack is counted as other.',
    '',
    ...profiles.flatMap((row) =>
      row.status !== 'ok' ? [`- ${row.host}/${row.name}: ${escape(row.reason)}`] : [
        `### ${row.host}/${row.name}`,
        '',
        ...(row.load ? [`Load averages before profiling: ${load(row.load)}.`, ''] : []),
        `${row.selfSamples} working samples, ${row.waiting} known wait samples. Raw profile: [${row.raw}](${row.raw}).`,
        '',
        '| Subsystem | Self samples | Share |',
        '| --- | ---: | ---: |',
        ...row.subsystems.map(([name, n]) => `| ${name} | ${n} | ${(100 * n / row.selfSamples).toFixed(1)}% |`),
        '',
        '| Function | Self samples |',
        '| --- | ---: |',
        ...row.functions.map(([name, n]) => `| ${escape(name)} | ${n} |`),
        '',
      ]
    ),
  ].join('\n') + '\n';
}

export function compare(before, after) {
  assert.equal(before.format, 1, 'Unknown before result format');
  assert.equal(after.format, 1, 'Unknown after result format');
  const differences = ['machine', 'config', 'idleMs', 'idleConcurrency', 'repeats'].filter((key) =>
    !isDeepStrictEqual(before[key], after[key])
  );
  if (Boolean(before.pacedOnly) !== Boolean(after.pacedOnly)) differences.push('pacedOnly');
  if (!isDeepStrictEqual(before.paces ?? ['shared'], after.paces ?? ['shared'])) differences.push('paces');
  const warnings = differences.length ? [`Warning: these results differ in ${differences.join(', ')}.`, ''] : [];
  const outcomes = (report) => {
    const failures = report.trials.flatMap((trial) => trial.cases.filter((row) => row.status !== 'ok'));
    return `${failures.length} case failures, ${report.checks.differences.length} outcome differences, ${
      report.profiles.filter((row) => row.status !== 'ok').length
    } failed profiles`;
  };
  const sizes = (report) =>
    report.size
      ? `TypeScript ${num(report.size.nodeBytes + report.size.packageBytes, 'bytes')} MiB, Rust ${num(report.size.rustBytes, 'bytes')} MiB`
      : 'unknown';
  return [
    ...warnings,
    `Before: ${outcomes(before)}. After: ${outcomes(after)}.`,
    `Install sizes before: ${sizes(before)}. After: ${sizes(after)}.`,
    '',
    'Cells show median / p95 / spread [successful measured samples].',
    '',
    table(before.summary, after.summary, (row) => `${groupName(row)}/${row.engine}/${row.name}`, 'Before', 'After'),
  ].join('\n') + '\n';
}

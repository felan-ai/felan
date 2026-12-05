import { statistics } from '../perf-compare/report.mjs';
import { difference } from './screen.mjs';

export const cases = {
  'start.cold': { first: 'ms', ready: 'ms' },
  'start.warm': { first: 'ms', ready: 'ms' },
  'typing.empty': { median: 'ms', p95: 'ms' },
  'typing.draft': { median: 'ms', p95: 'ms' },
  stream: { wall: 'ms', cpu: 's', bytes: 'B', peak: 'bytes' },
  'history.open': { ready: 'ms', bytes: 'B', rss: 'bytes' },
  'history.page': { cpu: 's', bytes: 'B' },
  tools: { cpu: 's', bytes: 'B' },
  idle: { cpu: 's', percent: '% core', window: 's' },
  'memory.ready': { rss: 'bytes', combined: 'bytes' },
};

export function compareOutcome(expected, actual) {
  for (const checkpoint of ['screen', 'up']) {
    if (expected[checkpoint] === undefined && actual[checkpoint] === undefined) continue;
    const diff = difference(expected[checkpoint] ?? '', actual[checkpoint] ?? '');
    if (diff) return { checkpoint, ...diff };
  }
}

export function results(trials) {
  const references = {}, differences = [], failures = [], groups = new Map();
  const measured = trials.filter(trial => !trial.warmup);
  for (const { daemon, client, cases } of measured) {
    if (client !== 'ts') continue;
    for (const row of cases) if (!row.error) {
      const key = `${daemon}/${row.name}`;
      references[key] ??= { screen: row.screen, ...(row.up !== undefined && { up: row.up }) };
    }
  }
  let rustMatched = 0;
  for (const { daemon, client, round, cases } of trials) for (const row of cases) {
    const at = { daemon, client, round, name: row.name };
    if (row.error) { failures.push({ ...at, error: row.error }); continue; }
    if (round === 0) continue;
    const key = `${daemon}/${row.name}`, expected = references[key];
    const diff = expected ? compareOutcome(expected, row) : { reason: 'No successful TypeScript recording' };
    if (diff) { differences.push({ ...at, ...diff }); continue; }
    if (client === 'rust') rustMatched++;
    for (const [name, { value, unit }] of Object.entries(row.metrics)) {
      const group = `${key}.${name}/${client}`;
      if (!groups.has(group)) groups.set(group, { daemon, client, case: row.name, name, unit, samples: [] });
      groups.get(group).samples.push(value);
    }
  }
  const summary = [...groups.values()].map(({ samples, ...group }) => ({ ...group, ...statistics(samples) }));
  return { references, differences, failures, rustMatched, summary };
}

const fixed = (n, unit) => unit === 'bytes' ? (n / 2 ** 20).toFixed(2) : unit === 'B' ? String(n) : n.toFixed(3);
const cell = row => row ? `${fixed(row.median, row.unit)} / ${fixed(row.p95, row.unit)} / ${fixed(row.spread, row.unit)} [${row.n}]` : 'No result';
const escaped = text => String(text).replaceAll('|', '\\|').replaceAll('\n', ' ').replaceAll('`', "'");
const code = text => '`' + escaped(text) + '`';

export function markdown(report) {
  const { config, machine, loadStart, loadEnd, size, checks, rustBuild, repeats } = report;
  const higherMedian = [], higherP95Only = [], lines = [
    '# Terminal client performance comparison', '',
    `${machine.platform} ${machine.release}, ${machine.arch}, ${machine.cpu}; Node ${machine.node}.`,
    `Rust client: ${rustBuild.client}. Rust daemon: ${rustBuild.daemon}.`,
    `TypeScript ran from the existing built workspace at checkout ${report.sha}.`,
    `Load averages at start: ${loadStart.map(n => n.toFixed(2)).join(', ')}. At end: ${loadEnd.map(n => n.toFixed(2)).join(', ')}.`, '',
    `${report.smoke ? 'Smoke configuration.' : 'Full configuration.'} ${repeats} measured trial${repeats === 1 ? '' : 's'} per pair after one discarded warm-up.`,
    `${config.keys} sequential keys in each typing workload; ${config.draft} characters in the initial draft; ${config.deltas} deltas, ${config.turns} history turns, ${config.pages} pages up and back, ${config.tools} tool calls and ${config.idleMs / 1000} seconds idle.`,
    'Cells show median / p95 / max-minus-min [matching measured trials]. The table excludes failed trials and trials whose visible text differs. The JSON retains them.', '',
  ];
  if (report.runError) lines.push(`Run did not finish: ${code(report.runError)}.`, '');
  for (const daemon of ['ts', 'rust']) {
    lines.push(`## ${daemon === 'ts' ? 'TypeScript' : 'Rust'} daemon`, '',
      '| Workload and metric | Unit | TypeScript client | Rust client |', '| --- | --- | ---: | ---: |');
    for (const [name, metrics] of Object.entries(cases)) for (const [key, unit] of Object.entries(metrics)) {
      const lookup = client => checks.summary.find(r => r.daemon === daemon && r.client === client && r.case === name && r.name === key);
      const a = lookup('ts'), b = lookup('rust');
      lines.push(`| ${name}.${key} | ${unit === 'bytes' ? 'MiB' : unit} | ${cell(a)} | ${cell(b)} |`);
      if (!a || !b || key === 'window') continue;
      const metric = (stat) => `- ${daemon}/${name}.${key}: ${fixed(b[stat], unit)} vs ${fixed(a[stat], unit)} ${unit === 'bytes' ? 'MiB' : unit}.`;
      if (b.median > a.median) higherMedian.push(metric('median'));
      else if (b.p95 > a.p95) higherP95Only.push(metric('p95'));
    }
    lines.push('');
  }
  lines.push('## Install size', '', `The TypeScript install totals ${fixed(size.nodeBytes + size.packageBytes, 'bytes')} MiB. Node uses ${fixed(size.nodeBytes, 'bytes')} MiB and ${size.packageCount} package directories use ${fixed(size.packageBytes, 'bytes')} MiB. The unified Rust binary uses ${fixed(size.rustBytes, 'bytes')} MiB on either daemon pairing. The TypeScript numbers and file-counting method come from migration/tools/perf-compare/after-pf2/report.md.`, '',
    '## Higher Rust medians', '', ...(higherMedian.length ? higherMedian : ['None among cells that have results for both clients.']), '',
    '## Higher Rust p95 without a higher median', '', ...(higherP95Only.length ? higherP95Only : ['None among cells that have results for both clients.']), '',
    '## Outcomes', '',
    `${Object.keys(checks.references).length} measured TypeScript reference screens. ${checks.rustMatched} measured Rust outcomes matched. ${checks.differences.length} measured outcomes differed or had no TypeScript reference. ${checks.failures.length} workload or cleanup failures, including warm-ups.`, '');
  const details = new Map();
  for (const item of [...checks.differences, ...checks.failures]) {
    const key = `${item.daemon}/${item.client}/${item.name}`;
    if (!details.has(key)) details.set(key, []);
    details.get(key).push(item);
  }
  for (const [key, items] of details) {
    const reasons = new Map();
    for (const item of items) {
      const text = item.error ?? item.reason ?? `${item.checkpoint} line ${item.line}, column ${item.column}: expected ${JSON.stringify(item.expected)}, got ${JSON.stringify(item.actual)}`;
      if (!reasons.has(text)) reasons.set(text, []);
      reasons.get(text).push(item.round);
    }
    for (const [text, rounds] of reasons) lines.push(`- ${code(key)}: ${code(text)}. Rounds ${rounds.join(', ')}.`);
  }
  return lines.join('\n').trimEnd() + '\n';
}

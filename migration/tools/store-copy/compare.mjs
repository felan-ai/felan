import { closeSync, createReadStream, existsSync, openSync, readFileSync, writeSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { differences, digest, firstDifference, pointerKind, summary, valueAt } from './canonical.mjs';
import { viewPath } from './capture.mjs';

export const pairs = [
  ['ts-1', 'rust-1'], ['ts-after-ts', 'ts-after-rust'], ['rust-after-ts', 'rust-1'],
];
export const baselines = {
  'ts-1': 'pristine', 'rust-1': 'pristine', 'ts-after-ts': 'ts-1', 'ts-after-rust': 'rust-1', 'rust-after-ts': 'ts-1',
};
const tables = new Set(['meta', 'sessions', 'requests', 'interactions', 'continuations', 'resources', 'projections', 'remote_records', 'remote_outbox', 'held_runs']);
const tableLabel = table => tables.has(table) ? table : `table-${digest(table).slice(0, 12)}`;
const fileChange = (left, right) => left === undefined ? 'created' : right === undefined ? 'removed' : 'changed';

async function* lines(file) {
  const input = createReadStream(file);
  const reader = createInterface({ input, crlfDelay: Infinity });
  try { for await (const line of reader) yield JSON.parse(line); }
  finally { reader.close(); input.destroy(); }
}

async function map(file, key) {
  const entries = new Map();
  for await (const row of lines(file)) entries.set(key(row), row);
  return entries;
}

const shownSide = value => value === undefined ? { missing: true } : { value };

/** One line of the report names the first difference of a view. The others, up to this many, follow it. */
const perView = 40;

async function viewDiff(left, right) {
  const a = left ? lines(left)[Symbol.asyncIterator]() : undefined;
  const b = right ? lines(right)[Symbol.asyncIterator]() : undefined;
  const found = [];
  try {
    for (let index = 0; found.length < perView; index++) {
      const [x, y] = await Promise.all([a?.next(), b?.next()]);
      if ((x?.done ?? true) && (y?.done ?? true)) break;
      differences(x?.value, y?.value, `/${index}`, found, perView);
    }
  } finally { await Promise.all([a?.return(), b?.return()]); }
  return found;
}

export function differenceLine(session, view, diff, additional = '') {
  return `- Session \`${session}\`, view \`${view}\`, pointer \`${diff.pointer || '(root)'}\`: ${summary(diff.left)} vs ${summary(diff.right)}${additional}.`;
}

function keys(a, b) { return new Set([...a.keys(), ...b.keys()]); }

/**
 * `ord` is the store's write counter, so one write more or less moves it for every later row. What a reader
 * depends on is the order of a session's rows, and of the sessions themselves. The counter is replaced by that rank.
 */
function ranked(rows) {
  const groups = new Map();
  for (const row of rows.values()) {
    const ord = row.value?.ord?.sqliteInteger ?? row.value?.ord;
    if (ord === undefined || row.id === '$schema') continue;
    const group = `${row.table}\0${row.table === 'sessions' ? '' : row.session ?? ''}`;
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group).push([BigInt(ord), row]);
  }
  for (const members of groups.values()) {
    members.sort((p, q) => p[0] < q[0] ? -1 : p[0] > q[0] ? 1 : 0);
    members.forEach(([, row], rank) => { row.value = { ...row.value, ord: { rank } }; });
  }
}
function viewKey(row) { return `${row.session}\0${row.view}`; }
function rowKey(row) { return `${row.table}\0${row.id}`; }

export async function compare(dirs, output, selected, comparisons = pairs, inputs = baselines) {
  const fd = openSync(output, 'w', 0o600);
  const report = line => writeSync(fd, `${line}\n`);
  const complete = new Map();
  let different = false, failed = false, shown = false;
  function difference(session, view, diff, additional, all = [diff]) {
    report(differenceLine(session, view, diff, additional));
    if (!shown && selected?.[0] === session && selected?.[1] === view) {
      const kinds = new Set();
      for (const { pointer, left, right } of all) {
        if (kinds.has(pointerKind(pointer))) continue;
        kinds.add(pointerKind(pointer));
        process.stdout.write(`${JSON.stringify({ session, view, pointer, left: shownSide(left), right: shownSide(right) })}\n`);
      }
      shown = true;
    }
  }
  try {
    report('# Production store comparison');
    report('\nDifferences show type, length, and the first eight SHA-256 characters. Unknown pointer keys, row keys, and file names use digests.');
    const started = new Map();
    report('\n## Runs\n');
    for (const [run, base] of Object.entries(inputs)) {
      const dir = dirs[run];
      const file = join(dir, 'run.json');
      const stats = existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : { phase: 'skipped' };
      complete.set(run, stats.phase === 'complete');
      const { phase, storage, elapsedMs, peakKiB, sessions, listed, discovered, read, rejected, partial, error, timeout, workspaces, extensions, daemonEnv, daemonExit, paceMs, startedAt } = stats;
      if (startedAt) started.set(run, Date.parse(startedAt));
      report(`- ${run} on ${base}: ${phase}${startedAt ? `, started ${startedAt}` : ''}${elapsedMs === undefined ? '' : `, ${elapsedMs} ms, peak daemon RSS ${peakKiB ?? 'unavailable'} KiB`}${storage ? `, ${storage}` : ''}.`);
      if (sessions !== undefined) report(`  ${sessions} attempted, ${listed} listed, ${discovered} found via a parent, ${read} read, ${partial} partial, ${rejected} rejected, ${error} errors, ${timeout} timeouts.`);
      if (workspaces) report(`  ${workspaces.named} working directories named by session rows, ${workspaces.created} of them outside the store created empty.${extensions ? ` ${extensions} extension files outside the store replaced by an extension that does nothing.` : ''}`);
      if (daemonEnv) report(`  The daemon ran with ${daemonEnv.join(' ')}.`);
      if (paceMs) report(`  The driver waited ${paceMs} ms after each session.`);
      if (daemonExit && daemonExit.code !== 0) report(`  The daemon ended with ${daemonExit.signal ? `signal ${daemonExit.signal}` : `code ${daemonExit.code}`}.`);
      if (phase !== 'complete') failed = true;
    }
    for (const [left, right] of comparisons) {
      report(`\n## ${left} vs ${right}\n`);
      if (!complete.get(left) || !complete.get(right)) { report('This pair could not run.'); continue; }
      // Both daemons drop rows seven days after their last update when they start, so a later run drops more.
      const apart = Math.abs(started.get(left) - started.get(right));
      if (apart >= 30 * 60_000) {
        report(`These two runs started ${Math.floor(apart / 3_600_000)} h ${Math.round(apart % 3_600_000 / 60_000)} min apart. Rows of finished processes, message identifiers and savings records that turned seven days old in between are gone in the later run only, and with them entries of process lists and message identifiers in the views.\n`);
      }
      const [a, b] = await Promise.all([left, right].map(run => map(join(dirs[run], 'digests.jsonl'), viewKey)));
      let matched = 0, differed = 0, explained = 0;
      // Per view and kind of pointer: the views that have it, and the views that differ in nothing else.
      const kinds = new Map();
      for (const key of keys(a, b)) {
        const x = a.get(key), y = b.get(key);
        if (x?.sha256 === y?.sha256 && x?.count === y?.count) { matched++; continue; }
        const { session, view } = x ?? y;
        const found = await viewDiff(x && viewPath(dirs[left], session, view), y && viewPath(dirs[right], session, view));
        if (!found.length && x?.count === y?.count) { explained++; continue; }
        if (!found.length) found.push({ pointer: '', left: x?.count, right: y?.count });
        if (!shown && selected?.[2] !== undefined && selected[0] === session && selected[1] === view) {
          const [l, r] = await Promise.all([[left, x], [right, y]].map(async ([run, has]) => {
            const records = [];
            if (has) for await (const record of lines(viewPath(dirs[run], session, view))) records.push(record);
            return valueAt(records, selected[2] === '.' ? '' : selected[2]);
          }));
          process.stdout.write(`${JSON.stringify({ session, view, pointer: selected[2], left: shownSide(l), right: shownSide(r) })}\n`);
          shown = true;
        }
        difference(session, view, found[0], found.length > 1 ? `, and ${found.length - 1}${found.length === perView ? ' or more' : ''} further` : '', found);
        for (const diff of found.slice(1)) report(`  - \`${diff.pointer}\`: ${summary(diff.left)} vs ${summary(diff.right)}.`);
        const seen = new Set(found.map(diff => `${view} ${pointerKind(diff.pointer) || '(root)'}`));
        for (const kind of seen) {
          const count = kinds.get(kind) ?? { views: 0, alone: 0 };
          count.views++;
          if (seen.size === 1) count.alone++;
          kinds.set(kind, count);
        }
        differed++;
      }
      report(`\n${matched} views match. ${differed} views differ.`);
      if (explained) report(`${explained} more views differ only where a decision or this check explains it: the place of the codemode documentation (I-030), the source of the llama.cpp command (ADR-037), the run that a memory notice names.`);
      if (kinds.size) {
        report('\nBy view and kind of pointer, with the number of views that differ there and of those that differ nowhere else:\n');
        for (const [kind, { views, alone }] of [...kinds].sort((p, q) => q[1].views - p[1].views || (p[0] < q[0] ? -1 : 1))) report(`- \`${kind}\`: ${views}, ${alone}`);
      }
      const rowDiff = await rows(left, right, false);
      const fileDiff = await files(left, right, false);
      different ||= differed > 0 || rowDiff > 0 || fileDiff > 0;
    }
    report('\n## Store changes in each run\n');
    for (const [run, base] of Object.entries(inputs)) {
      if (!existsSync(join(dirs[run], 'files.jsonl'))) continue;
      report(`\n### ${run} on ${base}\n`);
      await files(base, run, true);
      await rows(base, run, true);
    }
    return failed ? 2 : different ? 1 : 0;
  } finally { closeSync(fd); }

  async function rows(left, right, effects) {
    const af = join(dirs[left], 'rows.jsonl'), bf = join(dirs[right], 'rows.jsonl');
    if (!existsSync(af) || !existsSync(bf)) { report('SQLite row comparison could not run.'); return 0; }
    const [a, b] = await Promise.all([map(af, rowKey), map(bf, rowKey)]);
    ranked(a); ranked(b);
    let matched = 0, differed = 0;
    for (const key of keys(a, b)) {
      const x = a.get(key), y = b.get(key);
      const diff = firstDifference(x?.value, y?.value);
      if (!diff) { matched++; continue; }
      differed++;
      const { table, id, session } = x ?? y;
      const label = id === '$schema' ? 'schema' : `row ${id.slice(0, 16)}`;
      const extra = `, ${effects ? fileChange(x, y) + ' ' : ''}${label}`;
      if (effects) report(differenceLine(session ?? '_', `database.${tableLabel(table)}`, diff, extra));
      else difference(session ?? '_', `database.${tableLabel(table)}`, diff, extra);
    }
    report(`\n${matched} SQLite rows or schemas match. ${differed} differ.`);
    return differed;
  }

  async function files(left, right, effects) {
    const af = join(dirs[left], 'files.jsonl'), bf = join(dirs[right], 'files.jsonl');
    if (!existsSync(af) || !existsSync(bf)) { report('File digest comparison could not run.'); return 0; }
    const [a, b] = await Promise.all([map(af, row => row.id), map(bf, row => row.id)]);
    let matched = 0;
    const counts = { created: 0, changed: 0, removed: 0 };
    for (const key of keys(a, b)) {
      const x = a.get(key), y = b.get(key);
      const diff = firstDifference(x?.value, y?.value);
      if (!diff) { matched++; continue; }
      const change = fileChange(x, y);
      counts[change]++;
      const extra = `, ${change} entry ${key.slice(0, 16)}`;
      if (effects) report(differenceLine((x ?? y).session, 'files', diff, extra));
      else difference((x ?? y).session, 'files', diff, extra);
    }
    const { created, changed, removed } = counts;
    report(`\n${matched} filesystem entries match. ${created} created, ${changed} changed, ${removed} removed on the right.`);
    return created + changed + removed;
  }
}

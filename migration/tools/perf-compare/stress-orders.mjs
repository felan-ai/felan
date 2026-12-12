// Which orders of frame kinds the first attachment to a root and to a child gets, by build, from reports of stress.mjs.
// node stress-orders.mjs <directory of reports> [name=<regular expression of file names>]...
// The group named ts is the reference: for each other group it counts the attachments whose order the reference also produced.
import { readFileSync, readdirSync } from 'node:fs';
const dir = process.argv[2];
const groups = process.argv[3] ? Object.fromEntries(process.argv.slice(3).map(a => [a.split('=')[0], new RegExp(a.split('=')[1])])) : { ts: /^pf3s-ts.*\.json$/, 'rust-1': /^pf3f-rust-1(-\d+)?\.json$/, 'rust-8': /^pf3f-rust-8(-\d+)?\.json$/ };
const data = {};
for (const [name, pattern] of Object.entries(groups)) {
  const seen = new Set(); data[name] = { root: new Map(), child: new Map(), rootRevs: new Map(), childRevs: new Map(), n: 0 };
  for (const file of readdirSync(dir).filter(f => pattern.test(f)).sort()) {
    let j; try { j = JSON.parse(readFileSync(`${dir}/${file}`, 'utf8')); } catch { console.log('unreadable', file); continue; }
    for (const round of j.rounds ?? []) {
      if (seen.has(round.round) || !round.roots?.length || round.roots.some(r => !r?.root?.attachments)) continue;
      seen.add(round.round);
      for (const r of round.roots) {
        data[name].n++;
        for (const s of ['root', 'child']) {
          const a = r[s].attachments[0];
          const key = a.kinds.join(' ');
          data[name][s].set(key, (data[name][s].get(key) ?? 0) + 1);
          const m = data[name][s + 'Revs']; m.set(a.revisions, (m.get(a.revisions) ?? 0) + 1);
        }
      }
    }
  }
  console.log(`${name}: ${data[name].n} roots in ${seen.size} rounds`);
}
const short = k => k.split(' ').map(x => x.replace('.updated', '.u').replace('.completed', '.c').replace('executions.changed', 'EXEC').replace('message', 'msg').replace('presentation', 'pres')).join(' ');
for (const s of ['root', 'child']) {
  console.log(`\n== first attachment to a ${s}`);
  for (const name of Object.keys(groups)) {
    const m = data[name][s];
    const sorted = [...m.entries()].sort((a, b) => b[1] - a[1]);
    console.log(`${name}: ${m.size} distinct orders; revisions ${JSON.stringify([...data[name][s + 'Revs'].entries()].sort())}`);
    for (const [k, c] of sorted.slice(0, 3)) console.log(`   ${c}x  ${short(k)}`);
  }
  const ts = data.ts[s];
  for (const name of Object.keys(groups).filter(n => n !== 'ts')) {
    let inTs = 0, total = 0;
    for (const [k, c] of data[name][s]) { total += c; if (ts.has(k)) inTs += c; }
    console.log(`${name}: ${inTs} of ${total} first attachments have an order that the original also produced`);
  }
}

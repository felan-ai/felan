import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';

const sweep = new URL('../../tools/perf-compare/memory/run.mjs', import.meta.url).href;
async function audit(DatabaseSync, join, writeFileSync, fastRound, fixture, daemon, group, first, output, sizes) {
  const db = new DatabaseSync(join(fixture.agent, 'daemon-control/control.sqlite'));
  const tables = ['sessions', 'projections', 'requests', 'resources', 'interactions', 'continuations'];
  const initialRows = Object.fromEntries(tables.map(table => [table,
    db.prepare(`SELECT id, ord, data FROM ${table} ORDER BY ord`).all()]));
  const opened = [];
  try {
    db.exec('CREATE TABLE store_audit (table_name TEXT, operation TEXT, id TEXT, ord INTEGER, data TEXT)');
    for (const table of tables) for (const operation of ['INSERT', 'UPDATE', 'DELETE']) {
      const row = operation === 'DELETE' ? 'old' : 'new';
      db.exec(`CREATE TRIGGER audit_${table}_${operation} AFTER ${operation} ON ${table} BEGIN
        INSERT INTO store_audit VALUES ('${table}', '${operation}', ${row}.id, ${row}.ord, ${row}.data); END`);
    }
    for (const input of group.slice(0, 3)) {
      await fastRound(daemon, [input], first);
      opened.push({ session: input.name, rows: db.prepare('SELECT * FROM store_audit ORDER BY rowid').all() });
      db.exec('DELETE FROM store_audit');
    }
  } finally { db.close(); }
  writeFileSync(output + '.rows', JSON.stringify({ initial: initialRows, opened, sizes }));
}

function replace(source, old, updated) {
  assert(source.includes(old), 'The memory runner changed');
  return source.replace(old, updated);
}

registerHooks({
  load(url, context, next) {
    const loaded = next(url, context);
    if (url !== sweep) return loaded;
    let source = loaded.source.toString();
    if (process.env.FELAN_PF7_SWEEP_PACE) {
      const pace = Number(process.env.FELAN_PF7_SWEEP_PACE);
      assert(Number.isFinite(pace) && pace > 0);
      const line = 'const resident = checkpoint ? await checkpoint(index + 1) : rss(daemon.child.pid);';
      source = replace(source, line, `await delay(Math.max(0, ${pace} - ms), undefined, { signal });\n      ${line}`);
    } else {
      const start = source.indexOf('    await fastRound(daemon, group, first);');
      const end = source.indexOf('    provider.verify();', start);
      assert(start > 0 && end > start);
      source = "import { DatabaseSync } from 'node:sqlite';\n" + source.slice(0, start) +
        `    await (${audit})(DatabaseSync, join, writeFileSync, fastRound, fixture, daemon, group, first, values.output, fastSweepSizes());\n` + source.slice(end);
      source = replace(source, 'const sizes = fastSweepSizes();', 'const sizes = [300, 2048, 10240, 300, 2048, 10240];');
    }
    return { ...loaded, source };
  },
});

import { createHash } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { basename, join } from 'node:path';
import {
  chmodSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { agent, json, root, session, store } from './fixture.mjs';
const sql = {
  format: "UPDATE meta SET value='999' WHERE key='format'",
  foreign: "UPDATE meta SET value='foreign' WHERE key='storeId'",
  namespace: "UPDATE meta SET value='elsewhere' WHERE key='namespace'",
  schema: 'DROP TABLE requests; CREATE TABLE requests (id TEXT PRIMARY KEY, payload TEXT)',
  no_namespace: "DELETE FROM meta WHERE key IN ('namespace','agentDir')",
  clock: "UPDATE meta SET value='bad' WHERE key='clock'",
  non_json: "UPDATE sessions SET data='[broken'",
  extra: "UPDATE sessions SET data=json_set(data,'$.unknown',true)",
  missing_parent: "UPDATE sessions SET data=json_set(data,'$.parent','absent') WHERE id='s'",
  outside: "UPDATE sessions SET data=json_set(data,'$.piPath',?) WHERE id='s'",
  absent_root: "UPDATE sessions SET data=json_set(data,'$.piPath',?) WHERE id='s'",
  reference: "UPDATE resources SET data=json_set(data,'$.root','mismatch')",
  orphan_key: `INSERT INTO projections VALUES('[34,"ghost"]', 5, '{}')`,
  malformed_key: `INSERT INTO projections VALUES('"xy"', 5, '{}')`,
  huge_ord: `UPDATE sessions SET ord = 9223372036854775807 WHERE id = 's'`,
  held: 'DROP TABLE held_runs',
  outdated: 'DROP TABLE remote_records; DROP TABLE remote_outbox',
};
function damage(directory, mode) {
  const s = store({ directory });
  const file = join(directory, 'control.sqlite');
  const init = join(agent, `.control-initialized-${createHash('sha256').update(directory).digest('hex')}.json`);
  let wal;
  try {
    s.createSession(session('s'));
    s.createSession(session('child', 's'));
    s.putResource({ id: 'job', kind: 'detached', state: 'exited', session: 's', root: 's', updatedAt: 0 });
    s.database.transaction(() => s.database.putRecord('remote', 'id', 'original'));
    if (mode === 'wal') wal = readFileSync(file + '-wal');
  } finally {
    s.close();
  }
  if (mode in sql) {
    const db = new DatabaseSync(file);
    try {
      const p = join(root, mode, 's.jsonl');
      if (mode === 'outside' || mode === 'absent_root') {
        if (mode === 'outside') mkdirSync(join(root, mode), { recursive: true });
        db.prepare(sql[mode]).run(p);
      } else db.exec(sql[mode]);
    } finally {
      db.close();
    }
    return;
  }
  switch (mode) {
    case 'missing':
      rmSync(file);
      break;
    case 'directory':
      rmSync(directory, { recursive: true });
      writeFileSync(directory, 'not a folder');
      break;
    case 'missing_dir':
      rmSync(directory, { recursive: true });
      break;
    case 'torn':
      writeFileSync(file, 'SQLite format 3\0torn');
      break;
    case 'wal':
      rmSync(file);
      writeFileSync(file + '-wal', wal);
      break;
    case 'symlink':
      renameSync(file, file + '.old');
      symlinkSync(file + '.old', file);
      break;
    case 'sidecar':
      symlinkSync(file, file + '-wal');
      break;
    case 'init':
      writeFileSync(init, 'corrupt');
      break;
    case 'unregistered':
      rmSync(init);
      break;
    case 'interrupted':
      renameSync(directory, directory + '.corrupt-interrupted');
      rmSync(init);
      break;
    case 'permission':
      chmodSync(file, 0);
      break;
    default:
      throw Error(mode);
  }
}
const results = [];
for (
  const mode of [
    ...Object.keys(sql),
    'missing',
    'directory',
    'missing_dir',
    'torn',
    'wal',
    'init',
    'unregistered',
    'interrupted',
    ...(process.platform === 'win32' ? [] : ['symlink', 'sidecar']),
    ...(process.getuid?.() > 0 ? ['permission'] : []),
  ]
) {
  const directory = join(agent, 'ts-' + mode);
  damage(directory, mode);
  damage(join(agent, 'rs-' + mode), mode);
  const result = { mode };
  let s;
  try {
    s = store({ directory });
    result.rebuilt = s.database.rebuilt;
    result.needs = s.needsRecovery;
    result.snapshot = s.snapshot();
    result.records = s.database.records('remote');
    await s.ownPersistedRoots();
    result.owned = s.snapshot();
    if (s.needsRecovery) s.recover();
    s.close();
    s = store({ directory });
    result.next = s.database.rebuilt;
    result.after = s.snapshot();
    result.projectionIds = s.file.db.prepare('select id from projections order by ord').all().map((row) => row.id);
    result.files = readdirSync(directory).filter((n) => n.startsWith('control-corrupt-')).map((n) =>
      n.slice(n.indexOf('.sqlite'))
    ).sort();
    result.quarantined = readdirSync(agent).some((n) => n.startsWith(basename(directory) + '.corrupt-'));
  } catch (e) {
    if (mode !== 'permission' && mode !== 'huge_ord') throw e;
    result.error = e.message;
  } finally {
    s?.close();
    if (mode === 'permission') chmodSync(join(directory, 'control.sqlite'), 0o600);
  }
  results.push(result);
}
console.log(json(results));

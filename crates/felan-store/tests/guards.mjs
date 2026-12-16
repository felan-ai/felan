import fs from 'node:fs';
import { syncBuiltinESMExports } from 'node:module';
import { join } from 'node:path';
import { syncOwnedDirectory } from '../../../original/apps/daemon/dist/daemon/persistence.js';
import { agent, json, revoke, root, session, store } from './fixture.mjs';
const result = {};
const observed = (fn) => {
  try {
    return fn() ?? null;
  } catch (e) {
    return { code: e.code, message: e.message };
  }
};
const dir = join(agent, 'reference'), s = store({ directory: dir });
try {
  s.createSession(session('s'));
  const sync = join(agent, 'sync'), other = join(agent, 'other');
  fs.mkdirSync(sync);
  fs.mkdirSync(other);
  if (process.platform !== 'win32') {
    const open = fs.openSync;
    fs.openSync = (path, ...args) => open(path === sync ? other : path, ...args);
    syncBuiltinESMExports();
    try {
      result.substitution = observed(() => syncOwnedDirectory(s.owner, sync));
    } finally {
      fs.openSync = open;
      syncBuiltinESMExports();
    }
    const pi = join(agent, 's.jsonl');
    fs.writeFileSync(join(agent, 'other.jsonl'), 'alternate');
    fs.symlinkSync(join(agent, 'other.jsonl'), pi);
    s.close();
    const reloaded = store({ directory: dir });
    try {
      result.substituted = reloaded.snapshot();
    } finally {
      reloaded.close();
      fs.unlinkSync(pi);
    }
  } else s.close();
  const current = store({ directory: dir });
  try {
    current.recover();
    const db = current.database;
    revoke();
    result.revoked = [
      observed(() => db.record('kind', 'id')),
      observed(() => db.transaction(() => db.putRecord('kind', 'id', 'secret'))),
      observed(() => current.snapshot()),
    ];
  } finally {
    current.close();
  }
} finally {
  s.close();
}
console.log(json(result));

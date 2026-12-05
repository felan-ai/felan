import { DatabaseSync } from 'node:sqlite';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { agent, json, now, request, session, store } from './fixture.mjs';
const result = [];
const hash = (v) => createHash('sha256').update(json(v)).digest('hex');
for (const mode of ['recover', 'compact', 'admit']) {
  const resource = (id, session, kind, state, updatedAt) => ({ id, session, root: session, kind, state, updatedAt });
  for (const lang of ['ts', 'rs']) {
    const directory = join(agent, `${lang}-${mode}`);
    const s = store({ directory });
    try {
      for (const id of ['s', 'other']) s.createSession(session(id));
    } finally {
      s.close();
    }
    const db = new DatabaseSync(join(directory, 'control.sqlite'));
    try {
      db.exec('BEGIN IMMEDIATE');
      const put = db.prepare('INSERT INTO resources VALUES(?, ?, ?)');
      let ord = 3;
      const row = (r) => put.run(r.id, ord++, json(r));
      for (let i = 0; i < 2200; i++) row(resource('recent-' + i, 's', 'detached', 'exited', now));
      for (let i = 0; i < 1100; i++) row(resource('other-' + i, 'other', 'pty', 'exited', now - i));
      for (const state of ['running', 'reconciling', 'missing', 'interrupted']) {
        row(resource(state, 's', 'detached', state, now - 2 * 604800000));
      }
      row(resource('expired', 's', 'foreground', 'exited', now - 604800001));
      row(resource('boundary', 'other', 'foreground', 'exited', now - 604800000));
      db.exec('COMMIT');
    } finally {
      db.close();
    }
  }
  const s = store({ directory: join(agent, 'ts-' + mode) });
  try {
    const recovery = s.recover();
    if (mode !== 'recover') {
      s.putResource(resource('overflow', 's', 'detached', 'exited', now));
      if (mode === 'compact') s.compact();
      else s.admit(request(1, 'prompt', { text: 'x' }), 'owner');
    }
    const changes = () => s.file.db.prepare('select total_changes() AS n').get().n;
    const before = changes();
    const compact = s.compact();
    result.push({ mode, recovery, compact, written: changes() - before, snapshot: hash(s.snapshot()) });
  } finally {
    s.close();
  }
}
console.log(json(result));

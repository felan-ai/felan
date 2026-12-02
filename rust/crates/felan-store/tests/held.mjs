import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { agent, json, record, session, store } from './fixture.mjs';
const reference = join(agent, 'reference');
for (const directory of [reference, join(agent, 'daemon-control')]) {
  const s = store({ directory });
  try {
    s.createSession({ ...session('s'), run: { id: 'run', state: 'waiting' } });
    for (const id of ['child', 'pending']) {
      s.createSession({
        ...session(id, 's'),
        run: { id, state: 'running' },
        execution: {
          createdAt: '2026',
          ...(id === 'child' ? { startedAt: '2026' } : {}),
          request: { prompt: 'task', description: 'detail' },
          deliveryId: id,
          completionPending: false,
        },
      });
    }
    s.putHeldRuns([
      record,
      ...['child', 'pending'].map((id) => ({ ...record, parent: 's', session: id, run: { id } })),
    ]);
  } finally {
    s.close();
  }
  const db = new DatabaseSync(join(directory, 'control.sqlite'));
  try {
    db.prepare('INSERT INTO held_runs VALUES(?,?)').run('bad', 'not JSON');
    db.prepare('INSERT INTO held_runs VALUES(?,?)').run('future', json({ ...record, version: 2 }));
    db.prepare('INSERT INTO held_runs VALUES(?,?)').run('mismatch', json(record));
  } finally {
    db.close();
  }
}
const s = store({ directory: reference });
try {
  const held = s.heldRuns(), recovery = s.recover(held);
  s.clearHeldRuns();
  console.log(json({ held, recovery, remaining: s.database.heldRuns(), state: s.snapshot() }));
} finally {
  s.close();
}

import { DatabaseSync } from 'node:sqlite';
import { join } from 'node:path';
import { agent, answer, ask, json, request, session, store } from './fixture.mjs';
const results = [];
function call(fn) {
  try {
    return { ok: fn() ?? null };
  } catch (e) {
    return { error: e.message };
  }
}
for (
  const mode of [
    'transaction',
    'local_trigger',
    'remote_busy',
    'local_busy',
    ...['before_commit', 'after_commit'].flatMap((b) => ['remote', 'answer', 'safety'].map((op) => op + '_' + b)),
  ]
) {
  let fail = false;
  const opts = {
    directory: join(agent, mode),
    fault: (b) => {
      if (fail && mode.endsWith(b)) throw Error('test fault');
    },
  };
  let s = store(opts);
  const ops = [];
  const log = (fn) => ops.push(call(fn));
  try {
    s.createSession(session('s'));
    const d = s.database;
    const tx = (fn) => d.transaction(fn);
    const put = (x) => d.putRecord('remote', 'id', x);
    if (mode === 'transaction') {
      log(() => put('outside'));
      log(() => d.deleteRecord('remote', 'id'));
      log(() => d.insertOutbox('s', 1, 1, 'outside'));
      log(() => d.deleteOutbox('s'));
      log(() => tx(() => tx(() => put('nested'))));
      log(() =>
        tx(() => {
          put('rollback');
          throw Error('test rollback');
        })
      );
      log(() =>
        tx(() => {
          put('duplicate');
          d.insertOutbox('s', 1, 2, 'a');
          d.insertOutbox('s', 1, 2, 'b');
        })
      );
      log(() =>
        tx(() => {
          put('old');
          put('new');
          d.putRecord("kind'; DROP TABLE meta; --", 'id', 'opaque');
          for (const n of [3, 1, 2]) d.insertOutbox('s', n, n * 10, `row-${n}`);
          return 'result';
        })
      );
      log(() => d.outbox('s', 1, 1));
      log(() => d.outbox('s', 0, 0));
      log(() => d.outbox('s', -2));
      log(() => tx(() => d.insertOutbox('s', -1, 2, 'bad')));
      log(() => tx(() => d.deleteOutbox('s', -1)));
      log(() =>
        tx(() => {
          d.deleteOutbox('s', 2);
          d.deleteRecord('remote', 'id');
        })
      );
      log(() => d.record("kind'; DROP TABLE meta; --", 'id'));
    } else if (mode === 'local_trigger') {
      const db = new DatabaseSync(join(s.directory, 'control.sqlite'));
      try {
        db.exec("CREATE TRIGGER reject_update BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT, 'rejected'); END");
      } finally {
        db.close();
      }
      log(() => s.updateSession('s', { title: 'rejected' }));
      log(() => s.snapshot());
    } else if (mode.endsWith('_busy')) {
      const lock = new DatabaseSync(join(s.directory, 'control.sqlite'));
      try {
        lock.exec('BEGIN IMMEDIATE');
        log(() => mode === 'local_busy' ? s.updateSession('s', { title: 'busy' }) : tx(() => put('busy')));
      } finally {
        lock.exec('ROLLBACK');
        lock.close();
      }
      log(() => s.updateSession('s', { title: 'available' }));
    } else if (mode.startsWith('remote')) {
      tx(() => put('old'));
      fail = true;
      log(() =>
        tx(() => {
          put('new');
          d.insertOutbox('s', 1, 2, 'data');
        })
      );
      log(() => d.record('remote', 'id'));
    } else if (mode.startsWith('answer')) {
      s.putInteraction(ask('first'));
      const r = request(1, 'interaction.answer', { interactionId: 'first', answer });
      s.admit(r, 'winner');
      fail = true;
      log(() => s.answerInteraction(r.id, answer, 'cont'));
      log(() => s.snapshot());
    } else {
      s.updateSession('s', { run: { state: 'running', id: 'r' } });
      const r = request(2, 'prompt', { text: 'x' });
      s.admit(r, 'owner');
      s.markDispatched(r.id);
      fail = true;
      log(() => s.transitionSessionForSafety('s', 'cancelling'));
      log(() => s.transitionSessionForSafety('s', 'idle'));
    }
    fail = false;
    s.close();
    s = store(opts);
    const snapshot = s.snapshot();
    if (mode === 'local_trigger') {
      const db = new DatabaseSync(join(s.directory, 'control.sqlite'));
      try {
        db.exec('DROP TRIGGER reject_update');
      } finally {
        db.close();
      }
    }
    const recovery = s.recover();
    results.push({
      mode,
      ops,
      snapshot,
      recovery,
      after: s.snapshot(),
      records: s.database.records('remote'),
      outbox: s.database.outbox('s'),
    });
  } finally {
    s.close();
  }
}
console.log(json(results));

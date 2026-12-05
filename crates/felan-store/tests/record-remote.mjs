import { json, store } from './fixture.mjs';
const s = store();
try {
  const d = s.database;
  d.transaction(() => {
    for (const id of ['z', 'a', 'é']) d.putRecord('remote', id, 'value:' + id);
    for (const seq of [2, 3, 1]) d.insertOutbox('session', seq, 3, 'item:' + seq);
    d.deleteOutbox('session', 1);
  });
  const records = d.records('remote').map((r) => [r.id, r.data]), outbox = d.outbox('session');
  let duplicate;
  try {
    d.transaction(() => {
      d.deleteRecord('remote', 'é');
      d.insertOutbox('session', 2, 5, 'duplicate');
    });
  } catch (e) {
    duplicate = { message: e.message, code: e.code };
  }
  console.log(json({ records, outbox, duplicate, after: d.record('remote', 'é') }));
} finally {
  s.close();
}

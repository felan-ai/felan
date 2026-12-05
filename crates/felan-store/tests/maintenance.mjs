import { DatabaseSync } from 'node:sqlite';
import { join } from 'node:path';
import { utimesSync, writeFileSync } from 'node:fs';
import { agent, answer, ask, json, now, request, session, store } from './fixture.mjs';
let clock = now;
const root = session('s'), child = session('child', 's');
for (const [row, seconds] of [[root, 0.5], [child, 1.5]]) {
  writeFileSync(row.piPath, '{}\n');
  utimesSync(row.piPath, seconds, seconds);
}
const options = (directory) => ({ directory, now: () => clock });
const reference = join(agent, 'reference');
for (const directory of [reference, join(agent, 'daemon-control')]) {
  const s = store(options(directory));
  try {
    s.createSession(root);
    s.createSession(child);
    s.createSession(session('missing', 's'));
    s.putInteraction(ask('first'));
    const a = request(1, 'interaction.answer', { interactionId: 'first', answer });
    s.admit(a, 'owner');
    s.answerInteraction(a.id, answer, 'cont');
    s.transitionContinuation('cont', 'dispatch_intent');
    s.putResource({ id: 'job', session: 's', root: 's', kind: 'foreground', state: 'running', updatedAt: clock });
    s.project('s', [{ type: 'message', id: 'm', entryId: 'e', state: 'observed' }]);
  } finally {
    s.close();
  }
  const db = new DatabaseSync(join(directory, 'control.sqlite'));
  try {
    db.exec("UPDATE sessions SET data=json_remove(data,'$.activityAt')");
  } finally {
    db.close();
  }
}
const s = store(options(reference));
try {
  const restored = s.snapshot();
  const recovery = s.recover();
  clock += 2 * 604800000;
  const prompt = request(2, 'prompt', { text: 'new' });
  let revisions;
  let error;
  try {
    s.admit(prompt, 'owner', (r) => {
      revisions = r;
      throw Error('reconnect before admission');
    });
  } catch (e) {
    error = e.message;
  }
  const pruned = s.snapshot();
  const retried = s.admit(prompt, 'owner');
  console.log(json({ restored, recovery, revisions, error, pruned, retried, after: s.snapshot() }));
} finally {
  s.close();
}

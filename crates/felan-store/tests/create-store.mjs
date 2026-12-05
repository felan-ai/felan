import { cpSync, renameSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { answer, ask, json, now, record, request, root, session, state, store } from './fixture.mjs';
const s = store();
try {
  s.createSession(session('s'));
  s.createSession(session('child', 's'));
  s.updateSession('s', { run: { state: 'running', id: 'run' } });
  s.project('s', [{ type: 'message', id: 'λ', entryId: 'entry', state: 'observed' }, {
    type: 'queue',
    ids: ['二'],
    identity: { sha256: 'a'.repeat(64), bytes: 42 },
  }], true);
  for (const id of ['one', 'two', 'three']) {
    s.putResource({
      id,
      root: 's',
      session: 's',
      kind: id === 'two' ? 'pty' : 'detached',
      state: 'running',
      updatedAt: now,
    });
  }
  s.putResource({ ...s.resource('one'), state: 'exited' });
  s.putInteraction(ask('first'));
  s.putInteraction(ask('second'));
  const a = request(1, 'interaction.answer', { answer, interactionId: 'first' });
  s.admit(a, 'owner');
  s.answerInteraction(a.id, answer, 'resume');
  const r = request(2, 'prompt', { text: 'do not persist this source' });
  s.admit(r, 'owner');
  s.markDispatched(r.id);
  s.admit(request(3, 'prompt', { text: 'never dispatched' }), 'owner');
  s.putHeldRuns([record]);
  s.database.transaction(() => {
    s.database.putRecord('remote', 'record', 'opaque');
    s.database.insertOutbox('s', 2, 1, 'b');
    s.database.insertOutbox('s', 1, 1, 'a');
  });
  const directory = s.directory;
  s.close();
  const saved = join(root, 'untouched');
  cpSync(directory, saved, { recursive: true });
  const loaded = store();
  try {
    const initial = state(loaded);
    const recovery = loaded.recover(loaded.heldRuns());
    const change = loaded.updateSession('s', { title: 'from Rust' });
    const expected = state(loaded);
    console.log(json({ initial, recovery, change, expected }));
  } finally {
    loaded.close();
    rmSync(directory, { recursive: true });
    renameSync(saved, directory);
  }
} finally {
  s.close();
}

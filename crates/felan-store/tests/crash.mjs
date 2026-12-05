import { spawnSync } from 'node:child_process';
import { appendFileSync, cpSync, existsSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { agent, answer, ask, json, request, root, session, state, store } from './fixture.mjs';
const [mode, worker] = process.argv.slice(3);
const effects = join(agent, 'effects');
if (worker) {
  const s = store();
  const input = session('s');
  input.run = { state: 'running', id: 'run' };
  s.createSession(input);
  if (mode.startsWith('pi-')) {
    writeFileSync(input.piPath, '{}\n');
    if (mode !== 'pi-control-first') appendFileSync(input.piPath, '{"id":"entry"}\n');
    if (mode !== 'pi-content-first') {
      s.project('s', [{ type: 'message', id: 'm', entryId: 'entry', state: 'observed' }]);
    }
  } else if (mode.startsWith('answer-')) {
    s.putInteraction(ask('first'));
    const a = request(1, 'interaction.answer', { interactionId: 'first', answer });
    s.admit(a, 'owner');
    s.answerInteraction(a.id, answer, 'cont');
    if (mode !== 'answer-ready') s.transitionContinuation('cont', 'dispatch_intent');
    if (mode === 'answer-effect') appendFileSync(effects, 'continuation\n');
    if (mode === 'answer-completed') s.transitionContinuation('cont', 'completed');
  } else {
    const r = request(1, 'prompt', { text: 'crash' });
    s.admit(r, 'owner');
    if (mode !== 'intent') s.markDispatched(r.id);
    if (['effect', 'outcome'].includes(mode)) appendFileSync(effects, 'prompt\n');
    if (mode === 'outcome') s.finishRequest(r.id, { v: 1, re: r.id, outcome: 'accepted', result: { runId: 'run' } });
  }
  process.kill(process.pid, 'SIGKILL');
} else {
  const child = spawnSync(process.execPath, [process.argv[1], root, mode, 'worker'], { encoding: 'utf8' });
  if (child.signal !== 'SIGKILL') throw Error(child.stderr || `unexpected exit: ${child.status}`);
  const dir = join(agent, 'daemon-control'), saved = join(root, 'pre-recovery');
  cpSync(dir, saved, { recursive: true });
  const s = store();
  try {
    const recovery = s.recover();
    if (mode.startsWith('pi-')) {
      const found = readFileSync(session('s').piPath, 'utf8').includes('"entry"');
      s.reconcilePi('s', {
        present: found ? [{ id: 'm', entryId: 'entry' }] : [],
        absentEntryIds: found ? [] : ['entry'],
      });
    }
    console.log(json({ recovery, after: state(s), effects: existsSync(effects) ? readFileSync(effects, 'utf8') : '' }));
  } finally {
    s.close();
    rmSync(dir, { recursive: true });
    renameSync(saved, dir);
  }
}

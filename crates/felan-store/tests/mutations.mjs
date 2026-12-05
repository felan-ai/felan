import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { agent, answer, ask, json, now, record, request, session, state, store } from './fixture.mjs';
let clock = now;
const open = () => store({ directory: join(agent, 'reference'), now: () => clock });
let s = open();
const rows = [];
function call(method, ...args) {
  let result, error;
  try {
    if (method === 'reopen') {
      s.close();
      s = open();
    } else result = s[method](...args);
  } catch (e) {
    error = { code: e.code, message: e.message };
  }
  const snapshot = createHash('sha256').update(json(s.snapshot())).digest('hex');
  rows.push({ clock, method, args, result, error, snapshot });
}
try {
  call('createSession', session('s'));
  call('createSession', session('s'));
  call('createSession', session('cycle', 'cycle'));
  clock++;
  call('createSession', session('child', 's'));
  call('createSession', { ...session('draft'), draft: true });
  call('discardDraft', 'draft');
  call('discardDraft', 's');
  for (const name of ['running', 'cancelling', 'evicted', 'evicted']) call('transitionSessionForSafety', 's', name);
  call('transitionSessionForSafety', 'absent', 'closed');
  for (const phase of ['running', 'waiting', 'cancelling']) {
    call('updateSession', 's', { run: { state: phase, id: 'run' } });
    call('transitionSessionForSafety', 's', 'closed');
    call('transitionSessionForSafety', 's', 'evicted');
  }
  for (const name of ['cancelling', 'idle', 'closed', 'evicted']) {
    call('transitionSessionForSafety', 's', name);
    call('transitionSessionForSafety', 's', name);
  }
  call('updateSession', 's', { state: 'open', residency: 'warm', run: { state: 'running', id: 'run' } });
  call('evictHeldSession', 's');
  call('interruptSessionRun', 's', 'wrong');
  call('interruptSessionRun', 's', 'run');
  clock++;
  call('updateSession', 'child', {
    run: { state: 'running', id: 'kid' },
    execution: {
      createdAt: '2026',
      startedAt: '2026',
      request: { prompt: 'task', description: 'detail', notifyOnCompletion: true },
      deliveryId: 'd',
      completionPending: false,
    },
  });
  call('updateSession', 's', { policy: { effective: 'acp-strict', generation: 1 } });
  call('updateSession', 's', { policy: { effective: 'host-default', generation: 1 } });
  const message = { type: 'message', id: 'msg', state: 'observed', entryId: 'e' };
  const queue = { type: 'queue', ids: ['m'], identity: { sha256: 'a'.repeat(64), bytes: 4 } };
  for (let n = 0; n < 3; n++) call('project', 's', [message, queue]);
  call('project', 's', [{ ...message, entryId: 'other' }]);
  call('project', 's', [{ type: 'tool', output: 'not durable' }]);
  call('project', 's', [{ type: 'status', text: 'not durable' }]);
  call('reconcilePi', 's', { present: [{ id: 'm2', entryId: 'e2' }], absentEntryIds: ['e'] });
  clock++;
  call('project', 'child', [message], true);
  for (let n = 0; n < 3; n++) call('advanceTransientRevision', 's');
  const prompt = request(1, 'prompt', { text: 'never stored' });
  call('admit', prompt, 'owner');
  call('admit', { ...prompt, ignored: 'secret', params: { ...prompt.params, ignored: 'strip' } }, 'owner');
  call('admit', prompt, 'other');
  call('admit', { ...prompt, params: { text: 'conflict' } }, 'owner');
  const accepted = { v: 1, re: prompt.id, outcome: 'accepted', result: { runId: 'r' } };
  call('finishRequest', prompt.id, accepted);
  call('markDispatched', prompt.id);
  call('finishRequest', prompt.id, accepted);
  call('markDispatched', prompt.id);
  call('withdrawRequest', prompt.id);
  const config = request(2, 'config.set', { scope: 'session', values: { extensionConfig: { codex: { fast: true } } } });
  call('admit', config, 'owner');
  call('configureSession', config.id, { codemode: 'off' }, []);
  call('configureSession', config.id, config.params.values, [{
    extensionId: 'codex',
    source: 'session',
    values: { fast: true },
  }]);
  const reject = request(3, 'prompt', { text: 'x' });
  call('admit', reject, 'owner');
  call('withdrawRequest', reject.id);
  call('admit', reject, 'owner');
  call('finishRequest', reject.id, {
    v: 1,
    re: reject.id,
    outcome: 'rejected',
    error: { code: 'busy', message: 'Busy', retryable: true },
  });
  const r = { id: 'detached', session: 's', root: 's', kind: 'detached', state: 'exited', updatedAt: now, pid: 42 };
  call('putResource', r);
  clock++;
  call('putResource', { ...r, updatedAt: clock });
  call('putResource', { ...r, command: 'echo test' });
  call('putResource', { ...r, state: 'running' });
  call('putResource', { ...r, pid: 43 });
  call('putInteraction', ask('ask'));
  call('deferInteraction', 'ask');
  const a = request(4, 'interaction.answer', { interactionId: 'ask', answer });
  call('admit', a, 'winner');
  call('answerInteraction', a.id, { ...answer, text: 'wrong' }, 'c');
  call('answerInteraction', a.id, answer, 'c');
  const other = { ...a, id: request(5, 'prompt', {}).id };
  call('admit', other, 'loser');
  call('answerInteraction', other.id, answer, 'duplicate');
  call('transitionContinuation', 'c', 'dispatch_intent');
  call('transitionContinuation', 'c', 'dispatch_intent');
  call('putInteraction', { ...ask('oauth'), request: { kind: 'oauth', url: 'https://invalid/' } });
  for (const reason of ['abort', 'unsupported', 'drain', 'timeout', 'restart']) {
    call('putInteraction', { ...ask(reason), expiresAt: clock + 1 });
    call('cancelInteraction', reason, reason);
    if (reason === 'timeout') {
      clock++;
      call('cancelInteraction', reason, reason);
    }
    call('cancelInteraction', reason, 'restart');
  }
  call('putHeldRuns', [record]);
  call('heldRuns');
  call('clearHeldRuns');
  call('heldRuns');
  call('reopen');
  call('transitionSessionForSafety', 's', 'evicted');
  call('advanceTransientRevision', 's');
  call('recover', []);
  call('recover', []);
  call('admit', prompt, 'owner');
  const del = request(6, 'session.delete', {});
  call('admit', del, 'owner');
  call('markSessionDeleted', del.id);
  call('markSessionDeleted', del.id);
  call('updateSession', 'child', { title: 'deleted' });
  clock += 2 * 604800000;
  call('compact');
  call('compact');
  console.log(json({ rows, final: state(s) }));
} finally {
  s.close();
}

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { checkAttachment, compareRounds } from './stress.mjs';

const snapshot = (revision) => ({ session: 'child', revision });
const change = (rev, type = 'executions.changed') => ({ session: 'child', rev, change: { type } });
const delta = (id, offset = 0) => ({ session: 'child', stream: { kind: 'assistant', id, offset }, text: 'a' });

test('attachment changes continue from the snapshot without repeats, gaps, or backward revisions', () => {
  const checked = checkAttachment(snapshot(10), [change(10), change(12), change(11), change(12)]);
  assert.deepEqual(checked.issues.map(([issue, { position }]) => [issue, position]), [
    ['repeated revision', 0], ['revision gap', 1], ['backward revision', 2], ['repeated revision', 3],
  ]);
  assert.deepEqual(checkAttachment(snapshot(20), [change(19)]).issues.map(([issue]) => issue), ['backward revision']);
});

test('reopening starts a new revision sequence and ignores another session on the connection', () => {
  const initial = checkAttachment(snapshot(20), [change(21), change(22)]);
  const reopened = checkAttachment(snapshot(18), [{ ...change(3), session: 'root' }, change(19), change(20)]);
  assert.deepEqual(initial.issues, []);
  assert.deepEqual(reopened.issues, []);
  assert.equal(reopened.revisions, 2);
});

test('adjacent text deltas merge for comparison only within one stream', () => {
  const checked = checkAttachment(snapshot(9), [delta('a'), delta('a', 1), delta('b'), change(10), delta('b', 1)]);
  assert.deepEqual(checked.kinds, ['text.assistant', 'text.assistant', 'executions.changed', 'text.assistant']);
  assert.equal(checked.textFrames, 4);
  assert.deepEqual(checked.issues, []);
});

test('comparison reports the first history or attachment difference with its round and root', () => {
  const session = (role, initial, reopened) => ({
    history: { entries: [{ role }] }, attachments: [{ kinds: initial }, { kinds: reopened }],
  });
  const matching = session('user', [], []);
  const reference = { rounds: [{ round: 7, roots: [{ root: matching, child: session('tool', ['tool.updated'], []) }] }] };
  const actual = { rounds: [
    { round: 7, roots: [{ root: matching, child: session('assistant', [], ['metadata.updated']) }] },
    { round: 8, roots: [{ root: matching, child: matching }] },
  ] };
  const result = compareRounds([reference], actual);
  assert.equal(result.histories, 2);
  assert.equal(result.attachments, 4);
  assert.deepEqual(result.missingRounds, [8]);
  assert.deepEqual(result.differences, [
    { round: 7, root: 0, session: 'child', check: 'history', path: ['entries', 0, 'role'], expected: 'tool', actual: 'assistant' },
    { round: 7, root: 0, session: 'child', check: 'initial', path: [0], expected: 'tool.updated', actual: undefined },
    { round: 7, root: 0, session: 'child', check: 'reopened', path: [0], expected: undefined, actual: 'metadata.updated' },
  ]);
});

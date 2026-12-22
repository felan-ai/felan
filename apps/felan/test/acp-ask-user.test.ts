import { expect, it, vi } from 'vitest';
import type { UiForm } from '@felan-ai/session-protocol';
import { decodeAskUserFormAnswer, type AskUserQuestion } from '@felan-ai/ext-ask-user/data';
import { createUnavailableExtensionUi } from '@felan-ai/agent-core';
import { createUiAskUserHost } from '../../../packages/ext-ask-user/src/ui.js';
import { askUserElicitationSchema, elicitAskUser } from '../src/acp/ask-user.js';

const question: AskUserQuestion = { id: 'q1', header: 'Work', question: 'What should the subagents work on?', context: 'Pick a task.',
  options: [{ title: 'Smoke test', description: 'Two small tasks' }, { title: 'Review' }], allowMultiple: false, allowFreeform: true, allowComment: false };

async function formFor(questions: readonly AskUserQuestion[]): Promise<UiForm> {
  let form: UiForm | undefined;
  await createUiAskUserHost({ ...createUnavailableExtensionUi(), request: async value => { form = value; return { state: 'cancelled', reason: 'user' }; } })
    .ask({ questions }, { signal: new AbortController().signal } as never);
  return form!;
}
async function ask(questions: readonly AskUserQuestion[], ...contents: Array<Record<string, unknown> | null>) {
  const elicit = vi.fn(async () => contents.length > 1 ? contents.shift()! : contents[0]!);
  const answer = await elicitAskUser(await formFor(questions), elicit);
  return { elicit, answer, decoded: answer && decodeAskUserFormAnswer(questions, answer)!.map(item => item.response) };
}

it('asks a question once, with its options and an Other field in the same form', async () => {
  const { elicit, decoded } = await ask([question], { q1: 'Review' });
  expect(decoded).toEqual([{ kind: 'selection', selections: ['Review'] }]);
  expect(elicit).toHaveBeenCalledExactlyOnceWith('What should the subagents work on?\n\nPick a task.', { type: 'object', required: [], properties: {
    q1: { type: 'string', title: 'Work', oneOf: [{ const: 'Smoke test', title: 'Smoke test', description: 'Two small tasks' }, { const: 'Review', title: 'Review' }] },
    q1__other: { type: 'string', title: 'Other', description: expect.any(String) },
  } });
});

it('asks again after an empty submission and treats repeated empty submissions as declined', async () => {
  const retried = await ask([question], {}, { q1__other: ' Fix the docs ' });
  expect(retried.decoded).toEqual([{ kind: 'freeform', text: 'Fix the docs' }]);
  expect(retried.elicit).toHaveBeenLastCalledWith(expect.stringContaining('An answer is required'), expect.anything());
  const empty = await ask([question], { q1__other: ' ' });
  expect(empty.answer).toBeNull(); expect(empty.elicit).toHaveBeenCalledTimes(3);
  expect((await ask([question], null)).answer).toBeNull();
});

it('keeps both a choice and its written text, as a comment where the question allows one', async () => {
  const content = { q1: 'Review', q1__other: 'Only the daemon' };
  expect((await ask([question], content)).decoded).toEqual([{ kind: 'freeform', text: 'Review\n\nOnly the daemon' }]);
  expect((await ask([{ ...question, allowComment: true }], content)).decoded).toEqual([{ kind: 'selection', selections: ['Review'], comment: 'Only the daemon' }]);
});

it('skips unanswered questions and rejects options the question does not have', async () => {
  const many = { ...question, id: 'q2', allowMultiple: true, allowFreeform: false };
  const text = { ...question, id: 'q3', options: [] };
  expect((await ask([question, many, text], { q2: ['Smoke test', 'Review'], q3: 'Because' })).decoded)
    .toEqual([null, { kind: 'selection', selections: ['Smoke test', 'Review'] }, { kind: 'freeform', text: 'Because' }]);
  await expect(ask([question], { q1: 'Unknown' })).rejects.toThrow('Unknown option');
  expect(askUserElicitationSchema([many]).required).toEqual(['q2']);
  expect(askUserElicitationSchema([text]).required).toEqual(['q3']);
});

it('leaves other forms to the generic presentation', async () => {
  const elicit = vi.fn();
  expect(await elicitAskUser({ ...await formFor([question]), hint: undefined } as unknown as UiForm, elicit)).toBeUndefined();
  expect(elicit).not.toHaveBeenCalled();
});

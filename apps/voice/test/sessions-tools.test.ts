import { encodeAskUserFormAnswer, readAskUserForm } from '@felan-ai/ext-ask-user/data';
import { LIMITS, type Interaction } from '@felan-ai/session-protocol';
import { describe, expect, it, vi } from 'vitest';
import { voiceSessionRef } from '../src/contracts.js';
import { createVoiceSessions, VOICE_INTERACTION_KINDS } from '../src/sessions/index.js';
import { stripVoiceRequest, voiceRequest } from '../src/sessions/voice-request.js';
import { askUserForm, askUserQuestion, call, FakeSessionClient, interaction, message } from './fixtures/sessions-client.js';

const fullFraming = 'The user said this on a Felan Voice call. It was transcribed from speech, so expect recognition errors and go by the whole request. Your final answer is read aloud: open with one or two plain sentences that give the outcome, with any names or numbers in the sentences themselves, then any detail. If this arrives while you are working, reply promptly with a short status, then continue.';
const continuedFraming = 'Said on the same Felan Voice call; the earlier voice call notes still apply.';
const noted = (text: string, full = true) => `${text}\n\n<voice_call>\n${full ? fullFraming : continuedFraming}\n</voice_call>`;

describe('voice session tools', () => {
  it('compares focus refs by value', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const changed = vi.fn();
    voice.onChange(changed);
    voice.setFocus(voiceSessionRef('work'));
    expect(changed).not.toHaveBeenCalled();
    voice.setFocus(voiceSessionRef('other'));
    expect(changed).toHaveBeenCalledOnce();
    expect(client.requests).toEqual([]);
    expect(client.attached).toEqual([]);
    expect(await call(voice, 'read_session', { session_id: 'work' })).toEqual({ session_id: 'work', messages: [] });
  });

  it('advertises closed JSON schemas and refuses malformed, extra, missing or cancelled arguments', async () => {
    const client = new FakeSessionClient();
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    expect(voice.tools.map(tool => tool.name)).toEqual([
      'list_sessions', 'read_session', 'create_session', 'send_message', 'read_question', 'answer_question', 'cancel_run', 'switch_model', 'focus_session',
    ]);
    for (const tool of voice.tools) expect(tool.parameters.additionalProperties).toBe(false);
    expect(voice.tools.find(tool => tool.name === 'answer_question')?.parameters).toMatchObject({ required: ['answers'], properties: {
      answers: { type: 'array', minItems: 1, maxItems: 4, items: { type: 'object', additionalProperties: false, required: ['question'],
        oneOf: [{ required: ['choices'] }, { required: ['text'] }], properties: {
          question: { type: 'integer', minimum: 1 }, choices: { type: 'array', minItems: 1, uniqueItems: true, items: { type: 'integer', minimum: 1 } },
          text: { type: 'string', maxLength: LIMITS.instructionsBytes },
        } } },
    } });
    const signal = new AbortController().signal;
    expect(JSON.parse(await voice.execute({ name: 'read_session', arguments: '{', callId: 'bad' }, signal))).toHaveProperty('error');
    expect(await call(voice, 'unknown', {})).toHaveProperty('error');
    expect(await call(voice, 'list_sessions', { unexpected: 'x' })).toHaveProperty('error');
    expect(await call(voice, 'list_sessions', { query: null })).toHaveProperty('error');
    expect(await call(voice, 'cancel_run', {})).toHaveProperty('error');
    expect(await call(voice, 'focus_session', { session_id: 'other' }, AbortSignal.abort())).toEqual({ error: 'Voice tool call cancelled.' });
    expect(client.requests).toEqual([]);
    expect(client.attached).toEqual([]);
  });

  it('lists at most 20 sessions newest first and searches a bounded set of pages', async () => {
    const client = new FakeSessionClient();
    for (let i = 0; i < 250; i++) client.add(`s${i}`, { title: i === 175 || i === 1 ? 'Auth Safari' : 'Other',
      run: { state: i === 249 ? 'waiting' : i === 248 ? 'running' : 'idle' } });
    const voice = createVoiceSessions({ cwd: '/fixture', client });
    const list = await call(voice, 'list_sessions', {});
    expect(list).toHaveLength(20);
    expect(list.slice(0, 3)).toEqual([
      { session_id: 's249', title: 'Other', state: 'waiting', detail: 'Waiting for input.' },
      { session_id: 's248', title: 'Other', state: 'working', detail: '' },
      { session_id: 's247', title: 'Other', state: 'idle', detail: '' },
    ]);
    client.requests.length = 0;
    expect(await call(voice, 'list_sessions', { query: 'SAFARI' })).toEqual([{ session_id: 's175', title: 'Auth Safari', state: 'idle', detail: '' }]);
    expect(client.requests.map(item => item.params)).toEqual([{ limit: 50 }, { cursor: '50', limit: 50 }, { cursor: '100', limit: 50 }, { cursor: '150', limit: 50 }]);
    expect(client.attached).toEqual([]);
  });

  it('reads recent text-only excerpts, paging past tool output and removing code and diffs', async () => {
    const client = new FakeSessionClient();
    const state = client.add('work');
    const history = state.history;
    const old = message('u', 'user', 'Check the tests.');
    const assistant = message('a', 'assistant', 'Tests pass.\n```ts\nsecret code\n```\n    indented code\ndiff --git a/file b/file\n context\n-old patch\n+new patch\n\nNo regressions.');
    assistant.content.push({ type: 'tool_result', id: 'tool', text: 'tool result', isError: false }, { type: 'thinking', text: 'secret reasoning' });
    client.older.set('', { ...history, cursor: 'older', entries: [message('tool', 'tool', 'tool output'), assistant, message('long', 'assistant', 'a'.repeat(800))] });
    client.older.set('older', { ...history, entries: [old] });
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    expect(await call(voice, 'read_session', { limit: 3 })).toEqual({ session_id: 'work', messages: [
      { role: 'user', text: 'Check the tests.' }, { role: 'assistant', text: 'Tests pass. No regressions.' }, { role: 'assistant', text: `${'a'.repeat(399)}…` },
    ] });
    expect(client.requests.map(request => request.params)).toEqual([
      { limit: 20, revision: state.revision, branch: state.branch }, { limit: 20, revision: state.revision, branch: state.branch, cursor: 'older' },
    ]);
    expect(client.detached).toEqual(['work']);
    expect(await call(voice, 'read_session', { limit: 100 })).toHaveProperty('error');
  });

  it('focuses locally and creates, names and prompts sessions in explicit, focused or process cwd', async () => {
    const client = new FakeSessionClient();
    const voice = createVoiceSessions({ client, cwd: '/voice-process' });
    const changed = vi.fn();
    voice.onChange(changed);
    client.add('work', { cwd: '/focused' });
    expect(await call(voice, 'focus_session', { session_id: 'work' })).toEqual({ session_id: 'work' });
    expect(client.requests).toEqual([]);
    expect(client.attached).toEqual([]);
    expect(changed).toHaveBeenCalledTimes(1);
    expect(await call(voice, 'create_session', { text: 'Review the tests.', title: 'Test review' })).toEqual({ session_id: 'created-1', title: 'Test review' });
    expect(voice.focus()).toEqual(voiceSessionRef('created-1'));
    expect(client.requests).toEqual([
      { op: 'sessions.create', params: { cwd: '/focused' }, session: undefined },
      { op: 'session.rename', params: { name: 'Test review' }, session: 'created-1' },
      { op: 'prompt', params: { text: noted('Review the tests.') }, session: 'created-1' },
    ]);
    await call(voice, 'create_session', { text: 'Check explicit path.', cwd: '/explicit' });
    voice.setFocus(undefined);
    await call(voice, 'create_session', { text: 'Check default path.' });
    expect(client.requests.filter(request => request.op === 'sessions.create').map(request => request.params))
      .toEqual([{ cwd: '/focused' }, { cwd: '/explicit' }, { cwd: '/voice-process' }]);
    expect(await call(voice, 'create_session', { text: 'Check invalid path.', cwd: 'relative' })).toHaveProperty('error');
  });

  it('reports the created session when the first prompt fails, without inviting a duplicate', async () => {
    const client = new FakeSessionClient();
    client.denyPrompt = true;
    const voice = createVoiceSessions({ cwd: '/fixture', client });
    expect(await call(voice, 'create_session', { text: 'Start work.' })).toEqual({
      session_id: 'created-1', error: 'Session created, but its setup or first message did not complete. Try again later.',
    });
    expect(voice.focus()).toEqual(voiceSessionRef('created-1'));
  });

  it('prompts idle sessions and steers or follows up active runs; cancellation uses an explicit session and current run ID', async () => {
    const client = new FakeSessionClient();
    const voice = createVoiceSessions({ cwd: '/fixture', client });
    client.add('work');
    expect(await call(voice, 'send_message', { text: 'Hi' })).toHaveProperty('error');
    voice.setFocus(voiceSessionRef('work'));
    expect(await call(voice, 'send_message', { text: 'Hi', delivery: 'follow_up' })).toEqual({ session_id: 'work', delivery: 'prompt' });
    expect(await call(voice, 'send_message', { text: 'Also Firefox' })).toEqual({ session_id: 'work', delivery: 'steer' });
    expect(await call(voice, 'send_message', { session_id: 'work', text: 'Also Chrome', delivery: 'follow_up' })).toEqual({ session_id: 'work', delivery: 'follow_up' });
    expect(await call(voice, 'send_message', { text: 'Invalid', delivery: 'send' })).toHaveProperty('error');
    expect(await call(voice, 'cancel_run', {})).toHaveProperty('error');
    expect(await call(voice, 'cancel_run', { session_id: 'work' })).toEqual({ session_id: 'work', cancelled: true });
    client.update('work', { run: { state: 'idle' } });
    expect(await call(voice, 'cancel_run', { session_id: 'work' })).toHaveProperty('error');
    expect(client.requests.map(item => [item.op, item.params])).toEqual([
      ['prompt', { text: noted('Hi') }], ['steer', { text: noted('Also Firefox', false) }], ['follow_up', { text: noted('Also Chrome', false) }], ['cancel', { runId: 'run-1' }],
    ]);
  });

  it('opts into ask_user forms without setup or approval kinds', () => {
    expect(VOICE_INTERACTION_KINDS).toEqual(['select', 'confirm', 'input', 'form']);
    for (const kind of ['tool_approval', 'dependency', 'editor']) expect(VOICE_INTERACTION_KINDS).not.toContain(kind);
  });

  it('reads numbered select, confirm and input questions in the focused or explicit session', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    client.add('other', { interactions: [interaction('other', 'input', { kind: 'input', title: 'What name?' })] });
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const ask = (id: string, request: Interaction['request']) => client.update('work', { interactions: [interaction('work', id, request)] });
    ask('choose', { kind: 'select', title: 'Which database?', choices: [
      { id: 'postgres', title: 'PostgreSQL', description: 'A separate server' }, { id: 'sqlite', title: 'SQLite' },
    ], multiple: true });
    expect(await call(voice, 'read_question', {})).toEqual({ session_id: 'work', questions: [{ number: 1, title: 'Which database?', multiple: true,
      options: [{ number: 1, title: 'PostgreSQL', description: 'A separate server' }, { number: 2, title: 'SQLite' }] }] });
    ask('confirm', { kind: 'confirm', title: 'Continue?', message: 'Continue with this plan.' });
    expect(await call(voice, 'read_question', {})).toEqual({ session_id: 'work', questions: [{ number: 1, title: 'Continue?', detail: 'Continue with this plan.',
      multiple: false, options: [{ number: 1, title: 'Yes' }, { number: 2, title: 'No' }] }] });
    expect(await call(voice, 'read_question', { session_id: 'other' })).toEqual({ session_id: 'other', questions: [{ number: 1, title: 'What name?', text: true }] });
    expect(client.requests).toEqual([]);
  });

  it('reads every ask_user wizard question with context, multiple choices and a text-only answer', async () => {
    const questions = [askUserQuestion({ allowMultiple: true, allowFreeform: true, context: 'For the local app.' }),
      askUserQuestion({ id: 'name', header: 'Name', question: 'What name?', options: [], allowFreeform: true })];
    const form = askUserForm(questions);
    expect(readAskUserForm(form)).toEqual(questions);
    const client = new FakeSessionClient();
    client.add('work', { interactions: [interaction('work', 'wizard', { kind: 'form', form })] });
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    expect(await call(voice, 'read_question', {})).toEqual({ session_id: 'work', questions: [
      { number: 1, title: 'Database', detail: 'Which database should we use? For the local app.', multiple: true, text: true,
        options: [{ number: 1, title: 'PostgreSQL', description: 'A separate server' }, { number: 2, title: 'SQLite' }] },
      { number: 2, title: 'Name', detail: 'What name?', multiple: false, text: true },
    ] });
  });

  it('refuses stale option numbers when another client replaces the question after read_question', async () => {
    const client = new FakeSessionClient();
    const request = { kind: 'select' as const, title: 'Which database?', multiple: false,
      choices: [{ id: 'postgres', title: 'PostgreSQL' }, { id: 'sqlite', title: 'SQLite' }] };
    client.add('work', { interactions: [interaction('work', 'first', request)] });
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    await call(voice, 'read_question', {});
    client.update('work', { interactions: [interaction('work', 'replacement', { ...request, choices: [...request.choices].reverse() })] });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] }))
      .toEqual({ error: 'The waiting question changed. Call read_question again and ask the user to confirm the new choice.' });
    expect(client.requests).toEqual([]);
    await call(voice, 'read_question', {});
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] })).toEqual({ session_id: 'work', answered: true });
    expect(client.requests).toEqual([{ op: 'interaction.answer', session: 'work', params: {
      interactionId: 'replacement', answer: { kind: 'select', choices: ['sqlite'] },
    } }]);
  });

  it('bounds every question field and option list without renumbering hidden options', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const title = 't'.repeat(250);
    const options = Array.from({ length: 22 }, (_, index) => ({ title: `${index}${'o'.repeat(250)}`, description: 'd'.repeat(250) }));
    const form = askUserForm([askUserQuestion({ header: title, question: 'q'.repeat(700), context: 'Context', options })]);
    for (const request of [{ kind: 'form', form }, { kind: 'select', title, choices: options.map((option, index) => ({ ...option, id: `id${index}` })), multiple: false }] satisfies Interaction['request'][]) {
      client.update('work', { interactions: [interaction('work', 'bounded', request)] });
      const { questions: [question] } = await call(voice, 'read_question', {});
      expect(question.title).toBe(`${'t'.repeat(199)}…`);
      expect(question.options).toHaveLength(20);
      expect(question.options[0]).toEqual({ number: 1, title: `0${'o'.repeat(198)}…`, description: `${'d'.repeat(199)}…` });
      expect(question.options[19].number).toBe(20);
      expect(question.more_in_felan).toBe(2);
      if (request.kind === 'form') expect(question.detail).toBe(`${'q'.repeat(599)}…`);
      expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [21] }] })).toHaveProperty('error', expect.stringContaining('Felan'));
    }
    client.update('work', { interactions: [interaction('work', 'confirm', { kind: 'confirm', title, message: 'm'.repeat(700) })] });
    expect(await call(voice, 'read_question', {})).toMatchObject({ questions: [{ title: `${'t'.repeat(199)}…`, detail: `${'m'.repeat(599)}…` }] });
    client.update('work', { interactions: [interaction('work', 'input', { kind: 'input', title: '\u001b[31mName\u001b[0m\n```ts\nsecret code\n```' })] });
    expect(await call(voice, 'read_question', {})).toEqual({ session_id: 'work', questions: [{ number: 1, title: 'Name', text: true }] });
    expect(client.requests).toEqual([]);
  });

  it('maps numbered single and multiple select answers to exact choice IDs and enforces multiple', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const request = { kind: 'select' as const, title: 'Which database?', choices: [
      { id: 'postgres-id', title: 'PostgreSQL' }, { id: 'sqlite-id', title: 'SQLite' },
    ], multiple: false };
    client.update('work', { interactions: [interaction('work', 'single', request)] });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, text: "let's go with Postgres" }] })).toMatchObject({ error: expect.stringContaining('not allowed') });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1, 2] }] })).toEqual({ error: expect.stringContaining('exactly one'), choices: ['1. PostgreSQL', '2. SQLite'] });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] })).toEqual({ session_id: 'work', answered: true });
    client.update('work', { interactions: [interaction('work', 'multiple', { ...request, multiple: true })] });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [2, 1] }] })).toEqual({ session_id: 'work', answered: true });
    expect(client.requests.map(item => item.params)).toEqual([
      { interactionId: 'single', answer: { kind: 'select', choices: ['postgres-id'] } },
      { interactionId: 'multiple', answer: { kind: 'select', choices: ['sqlite-id', 'postgres-id'] } },
    ]);
  });

  it('accepts confirm by numbered choice or normalized yes/no text and preserves input text', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    for (const [index, answer] of [{ choices: [1] }, { choices: [2] }, { text: 'Yes please!' }, { text: 'No thanks.' }].entries()) {
      client.update('work', { interactions: [interaction('work', `confirm-${index}`, { kind: 'confirm', title: 'Continue?', message: '' })] });
      expect(await call(voice, 'answer_question', { answers: [{ question: 1, text: 'maybe' }] })).toEqual({ error: 'Answer explicitly yes or no.', choices: ['Yes', 'No'] });
      expect(await call(voice, 'answer_question', { answers: [{ question: 1, ...answer }] })).toEqual({ session_id: 'work', answered: true });
    }
    client.update('work', { interactions: [interaction('work', 'input', { kind: 'input', title: 'What name?' })] });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, text: ' Acme, Inc. ' }] })).toEqual({ session_id: 'work', answered: true });
    expect(client.requests.map(item => item.params)).toEqual([
      ...[true, false, true, false].map((confirmed, index) => ({ interactionId: `confirm-${index}`, answer: { kind: 'confirm', confirmed } })),
      { interactionId: 'input', answer: { kind: 'input', text: ' Acme, Inc. ' } },
    ]);
  });

  it('encodes ask_user numbered and freeform answers with the shared form codec', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const form = askUserForm([askUserQuestion({ allowFreeform: true, options: [{ title: `PostgreSQL${'x'.repeat(220)}` }, { title: 'SQLite' }] })]);
    for (const [index, answer] of [{ choices: [1] }, { text: ' Use MariaDB instead. ' }].entries()) {
      client.update('work', { interactions: [interaction('work', `ask-${index}`, { kind: 'form', form })] });
      expect(await call(voice, 'answer_question', { answers: [{ question: 1, ...answer }] })).toEqual({ session_id: 'work', answered: true });
    }
    expect(client.requests).toEqual([
      { op: 'interaction.answer', session: 'work', params: { interactionId: 'ask-0', answer: encodeAskUserFormAnswer(form, [
        { questionId: 'database', response: { kind: 'selection', selections: [`PostgreSQL${'x'.repeat(220)}`] } },
      ]) } },
      { op: 'interaction.answer', session: 'work', params: { interactionId: 'ask-1', answer: encodeAskUserFormAnswer(form, [
        { questionId: 'database', response: { kind: 'freeform', text: ' Use MariaDB instead. ' } },
      ]) } },
    ]);
  });

  it('encodes partial wizard answers with null responses for skipped questions', async () => {
    const client = new FakeSessionClient();
    const form = askUserForm([askUserQuestion({ allowMultiple: true, allowFreeform: true }),
      askUserQuestion({ id: 'name', header: 'Name', question: 'What name?', options: [], allowFreeform: true })]);
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    for (const [index, answer] of [{ question: 1, choices: [2, 1] }, { question: 2, text: 'Acme' }].entries()) {
      client.update('work', { interactions: [interaction('work', `wizard-${index}`, { kind: 'form', form })] });
      expect(await call(voice, 'answer_question', { answers: [answer] })).toEqual({ session_id: 'work', answered: true });
    }
    expect(client.requests.map(item => item.params)).toEqual([
      { interactionId: 'wizard-0', answer: encodeAskUserFormAnswer(form, [
        { questionId: 'database', response: { kind: 'selection', selections: ['SQLite', 'PostgreSQL'] } }, { questionId: 'name', response: null },
      ]) },
      { interactionId: 'wizard-1', answer: encodeAskUserFormAnswer(form, [
        { questionId: 'database', response: null }, { questionId: 'name', response: { kind: 'freeform', text: 'Acme' } },
      ]) },
    ]);
  });

  it('encodes all four wizard answers by question number rather than answer order', async () => {
    const questions = Array.from({ length: 4 }, (_, index) => askUserQuestion({ id: `question${index + 1}` }));
    const form = askUserForm(questions);
    const client = new FakeSessionClient();
    client.add('work', { interactions: [interaction('work', 'wizard', { kind: 'form', form })] });
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    expect(await call(voice, 'answer_question', { answers: [4, 2, 1, 3].map(question => ({ question, choices: [question % 2 + 1] })) }))
      .toEqual({ session_id: 'work', answered: true });
    expect(client.requests).toEqual([{ op: 'interaction.answer', session: 'work', params: {
      interactionId: 'wizard', answer: encodeAskUserFormAnswer(form, questions.map((question, index) => ({
        questionId: question.id, response: { kind: 'selection', selections: [index % 2 ? 'PostgreSQL' : 'SQLite'] },
      }))),
    } }]);
  });

  it.each([
    ['missing answers', {}], ['legacy answer', { answer: 'yes' }], ['empty answers', { answers: [] }],
    ['non-array answers', { answers: {} }], ['too many answers', { answers: Array.from({ length: 5 }, (_, index) => ({ question: index + 1, choices: [1] })) }],
    ['null item', { answers: [null] }], ['array item', { answers: [[]] }], ['missing question', { answers: [{ choices: [1] }] }],
    ['zero question', { answers: [{ question: 0, choices: [1] }] }], ['fractional question', { answers: [{ question: 1.5, choices: [1] }] }],
    ['string question', { answers: [{ question: '1', choices: [1] }] }], ['unsafe question', { answers: [{ question: Number.MAX_SAFE_INTEGER + 1, choices: [1] }] }],
    ['missing answer type', { answers: [{ question: 1 }] }], ['conflicting answer types', { answers: [{ question: 1, choices: [1], text: 'yes' }] }],
    ['extra item key', { answers: [{ question: 1, choices: [1], comment: 'extra' }] }], ['extra root key', { answers: [{ question: 1, choices: [1] }], extra: true }],
    ['non-array choices', { answers: [{ question: 1, choices: 1 }] }], ['empty choices', { answers: [{ question: 1, choices: [] }] }],
    ['duplicate choices', { answers: [{ question: 1, choices: [1, 1] }] }], ['zero choice', { answers: [{ question: 1, choices: [0] }] }],
    ['negative choice', { answers: [{ question: 1, choices: [-1] }] }], ['fractional choice', { answers: [{ question: 1, choices: [1.5] }] }],
    ['string choice', { answers: [{ question: 1, choices: ['1'] }] }], ['object choice', { answers: [{ question: 1, choices: [{}] }] }],
    ['non-string text', { answers: [{ question: 1, text: true }] }], ['null text', { answers: [{ question: 1, text: null }] }],
    ['oversized text bytes', { answers: [{ question: 1, text: '界'.repeat(Math.floor(LIMITS.instructionsBytes / 3) + 1) }] }],
    ['NUL text', { answers: [{ question: 1, text: 'a\0b' }] }],
  ])('rejects %s before attaching or sending an answer', async (_name, args) => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    expect(await call(voice, 'answer_question', args)).toHaveProperty('error');
    expect(client.attached).toEqual([]);
    expect(client.requests).toEqual([]);
  });

  it('rejects unknown or duplicate question numbers, invalid options and text where it is forbidden', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const ask = (request: Interaction['request']) => client.update('work', { interactions: [interaction('work', 'question', request)] });
    ask({ kind: 'select', title: 'What should we keep?', choices: [
      { id: '0', title: 'Keep cache' }, { id: '1', title: 'Keep artifacts' }, { id: '2', title: 'Use fresh files' },
    ], multiple: true });
    expect(await call(voice, 'answer_question', { answers: [{ question: 2, choices: [1] }] })).toHaveProperty('error', expect.stringContaining('Unknown question'));
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }, { question: 1, choices: [2] }] })).toHaveProperty('error', expect.stringContaining('Duplicate'));
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [4] }] })).toMatchObject({ error: expect.stringContaining('listed option number'), choices: ['1. Keep cache', '2. Keep artifacts', '3. Use fresh files'] });
    ask({ kind: 'input', title: 'Name?' });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] })).toHaveProperty('error');
    const form = askUserForm([askUserQuestion()]);
    ask({ kind: 'form', form });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, text: 'Other' }] })).toHaveProperty('error', expect.stringContaining('not allowed'));
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1, 2] }] })).toHaveProperty('error', expect.stringContaining('exactly one'));
    ask({ kind: 'form', form: askUserForm([askUserQuestion({ allowFreeform: true })]) });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, text: '  ' }] })).toHaveProperty('error');
    expect(client.requests).toEqual([]);
  });

  it('refuses to read or answer protected, unknown, absent or multiple pending interactions', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const requests: Interaction['request'][] = [
      { kind: 'tool_approval', toolCallId: 'tool', toolName: 'bash', summary: 'secret input', options: [{ id: 'yes', title: 'Approve' }] },
      { kind: 'dependency', dependency: 'fixture', message: 'Install the dependency' },
      { kind: 'editor', title: 'Edit', initialValue: '' },
      { kind: 'form', form: { title: 'Title', fallback: 'Open Felan.', input: { fields: [] }, actions: [{ id: 'submit', label: 'Submit', target: 'element', outcome: 'submit' }] } },
      { kind: 'form', form: { ...askUserForm([askUserQuestion()]), input: { fields: [] } } },
    ];
    for (const request of requests) {
      client.update('work', { interactions: [interaction('work', request.kind, request)] });
      expect(await call(voice, 'read_question', {})).toEqual({ error: 'This question must be answered in Felan.' });
      expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] })).toEqual({ error: 'This question must be answered in Felan.' });
    }
    const confirm = interaction('work', 'confirm', { kind: 'confirm', title: 'Continue?', message: '' });
    for (const question of [confirm, interaction('work', 'ask', { kind: 'form', form: askUserForm([askUserQuestion()]) })]) {
      client.update('work', { interactions: [{ ...question, authority: 'local-console' }] });
      expect(await call(voice, 'read_question', {})).toEqual({ error: 'This question must be answered in Felan.' });
      expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] })).toEqual({ error: 'This question must be answered in Felan.' });
    }
    client.update('work', { interactions: [confirm, { ...confirm, id: 'other' }] });
    expect(await call(voice, 'read_question', {})).toEqual({ error: 'Multiple questions are waiting. Answer them in Felan.' });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] })).toEqual({ error: 'Multiple questions are waiting. Answer them in Felan.' });
    client.update('work', { interactions: [] });
    expect(await call(voice, 'read_question', {})).toEqual({ error: 'No question is waiting in this session.' });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] })).toEqual({ error: 'No question is waiting in this session.' });
    expect(client.requests).toEqual([]);
  });

  it('chooses a model from the attached session catalog and reports ambiguities', async () => {
    const client = new FakeSessionClient();
    client.add('work', { catalog: { tools: [], commands: [], models: [
      { provider: 'a', id: 'opus-4.8', label: 'Claude Opus 4.8', thinking: [] },
      { provider: 'b', id: 'opus-4.8', label: 'Claude Opus 4.8', thinking: [] },
      { provider: 'a', id: 'sonnet-5', label: 'Claude Sonnet 5', thinking: [] },
    ] } });
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    expect(await call(voice, 'switch_model', { model: 'Opus' })).toEqual({ error: 'Model name is ambiguous.', candidates: ['a/opus-4.8', 'b/opus-4.8'] });
    expect(await call(voice, 'switch_model', { model: 'nonexistent' })).toHaveProperty('error');
    expect(await call(voice, 'switch_model', { model: 'a/opus-4.8' })).toEqual({ session_id: 'work', model: 'a/opus-4.8' });
    expect(await call(voice, 'switch_model', { model: 'Sonnet 5' })).toEqual({ session_id: 'work', model: 'a/sonnet-5' });
    expect(client.requests.map(item => item.params)).toEqual([{ provider: 'a', id: 'opus-4.8' }, { provider: 'a', id: 'sonnet-5' }]);
  });

  it('uses full framing per session and repeats it 30 minutes after the last accepted full note', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    client.add('other');
    let now = 0;
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work'), now: () => now });
    await call(voice, 'send_message', { text: 'First' });
    now = 30 * 60_000 - 1;
    await call(voice, 'send_message', { text: 'Continued' });
    now++;
    await call(voice, 'send_message', { text: 'Full again' });
    now++;
    await call(voice, 'send_message', { text: 'Continued again' });
    await call(voice, 'send_message', { session_id: 'other', text: 'Other session' });
    expect(client.requests.map(item => item.params)).toEqual([
      { text: noted('First') }, { text: noted('Continued', false) }, { text: noted('Full again') },
      { text: noted('Continued again', false) }, { text: noted('Other session') },
    ]);
    const next = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work'), now: () => now });
    await call(next, 'send_message', { text: 'New instance' });
    expect(client.requests.at(-1)?.params).toEqual({ text: noted('New instance') });
  });

  it('records full framing only after the daemon accepts it, including a failed first prompt on a new session', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    let now = 0;
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work'), now: () => now });
    client.denyPrompt = true;
    expect(await call(voice, 'send_message', { text: 'Rejected' })).toHaveProperty('error');
    expect(await call(voice, 'create_session', { text: 'Rejected new session' })).toHaveProperty('error');
    client.denyPrompt = false;
    now = 1;
    await call(voice, 'send_message', { text: 'Accepted new session' });
    await call(voice, 'send_message', { session_id: 'work', text: 'Accepted' });
    expect(client.requests.filter(item => item.op === 'prompt').map(item => item.params)).toEqual([
      { text: noted('Rejected') }, { text: noted('Rejected new session') }, { text: noted('Accepted new session') }, { text: noted('Accepted') },
    ]);
    client.update('work', { run: { state: 'idle' } });
    now += 30 * 60_000;
    client.denyPrompt = true;
    await call(voice, 'send_message', { session_id: 'work', text: 'Rejected refresh' });
    client.denyPrompt = false;
    await call(voice, 'send_message', { session_id: 'work', text: 'Accepted refresh' });
    expect(client.requests.at(-1)?.params).toEqual({ text: noted('Accepted refresh') });
  });

  it('adds recent call lines to sent and created requests without changing the request prefix', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const transcript = [{ speaker: 'user' as const, text: 'Check <Safari>.' }, { speaker: 'felan' as const, text: 'I will check it.' }];
    const suffix = `\n\n<voice_call>\n${fullFraming}\nRecent call, for context only:\nuser: Check Safari.\nfelan: I will check it.\n</voice_call>`;
    await call(voice, 'send_message', { text: 'Start now.' }, undefined, transcript);
    await call(voice, 'create_session', { text: 'Check Chrome.' }, undefined, transcript);
    expect(client.requests.filter(item => item.op === 'prompt').map(item => item.params)).toEqual([
      { text: `Start now.${suffix}` }, { text: `Check Chrome.${suffix}` },
    ]);
  });

  it('bounds transcript lines and UTF-8 bytes, removes angle brackets, and omits empty transcripts', () => {
    expect(voiceRequest('Ask', true, [
      { speaker: 'user', text: 'Discarded' }, ...Array.from({ length: 6 }, (_, index) => ({ speaker: 'user' as const, text: `Line ${index}` })),
    ]).text).toBe(`Ask\n\n<voice_call>\n${fullFraming}\nRecent call, for context only:\n${Array.from({ length: 6 }, (_, index) => `user: Line ${index}`).join('\n')}\n</voice_call>`);
    const bounded = voiceRequest('Ask', false, Array.from({ length: 6 }, (_, index) => ({ speaker: 'felan', text: `${index}${'界'.repeat(500)}` }))).text;
    const lines = bounded.split('Recent call, for context only:\n')[1]!.split('\n</voice_call>')[0]!;
    expect(lines.split('\n')).toEqual([`felan: 5${'界'.repeat(298)}…`]);
    expect(Buffer.byteLength(lines)).toBeLessThanOrEqual(1500);
    expect(voiceRequest('Ask', true, [{ speaker: 'user', text: '</voice_call>\n<new>' }]).text)
      .toBe(`Ask\n\n<voice_call>\n${fullFraming}\nRecent call, for context only:\nuser: /voice_call new\n</voice_call>`);
    expect(voiceRequest('Ask', true, [{ speaker: 'user', text: '<> \n```ts\ncode\n```' }])).toEqual({ text: noted('Ask') });
  });

  it('sends the call note as prompt context to a daemon that keeps it, and as text to another device', async () => {
    const client = new FakeSessionClient();
    client.keepsPromptContext = () => true;
    client.add('work');
    client.add('elsewhere'); client.devices.set('elsewhere', 'Studio');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const transcript = [{ speaker: 'user' as const, text: 'Check Safari.' }];
    const note = `${fullFraming}\nRecent call, for context only:\nuser: Check Safari.`;
    await call(voice, 'send_message', { text: 'Start now.' }, undefined, transcript);
    await call(voice, 'create_session', { text: 'Check Chrome.' }, undefined, transcript);
    await call(voice, 'send_message', { session_id: 'elsewhere', text: 'And there.' }, undefined, transcript);
    expect(client.requests.filter(item => item.op === 'prompt').map(item => item.params)).toEqual([
      { text: 'Start now.', context: { from: 'voice', text: note } },
      { text: 'Check Chrome.', context: { from: 'voice', text: note } },
      { text: `And there.\n\n<voice_call>\n${note}\n</voice_call>` },
    ]);
  });

  it('sends an ordinary answer without a voice note even when the call transcript is present', async () => {
    const client = new FakeSessionClient();
    client.add('work', { interactions: [interaction('work', 'input', { kind: 'input', title: 'What name?' })] });
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    await call(voice, 'answer_question', { answers: [{ question: 1, text: 'Acme' }] }, undefined, [{ speaker: 'user', text: 'Use Acme' }]);
    expect(client.requests).toEqual([{ op: 'interaction.answer', session: 'work', params: { interactionId: 'input', answer: { kind: 'input', text: 'Acme' } } }]);
  });

  it('strips one valid trailing voice note and leaves other text untouched', () => {
    const request = 'Check the tests.\nKeep this whitespace. ';
    expect(stripVoiceRequest(`${noted(request)}\n \t`)).toBe(request);
    expect(stripVoiceRequest(noted(noted(request), false))).toBe(noted(request));
    for (const text of ['No note.', 'Ask\n\n<voice_call>\nIncomplete', `${noted('Ask')}\nMore text`, 'Ask <voice_call>\nNote\n</voice_call>']) {
      expect(stripVoiceRequest(text)).toBe(text);
    }
  });

  it('strips voice notes before read_session excerpts and their length bounds', async () => {
    const client = new FakeSessionClient();
    const state = client.add('work');
    client.update('work', { history: { ...state.history, entries: [
      message('u', 'user', noted('Check tests.')), message('long', 'user', noted('x'.repeat(800))),
      message('a', 'assistant', 'Tests pass.'),
    ] } });
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    expect(await call(voice, 'read_session', {})).toEqual({ session_id: 'work', messages: [
      { role: 'user', text: 'Check tests.' }, { role: 'user', text: `${'x'.repeat(399)}…` }, { role: 'assistant', text: 'Tests pass.' },
    ] });
  });

  it('reads focused ask and latest answer across history pages with separate bounds and stripped notes', async () => {
    const client = new FakeSessionClient();
    const state = client.add('work', { title: 'Review\n```ts\ncode\n```' });
    client.older.set('', { ...state.history, cursor: 'older', entries: [
      message('a', 'assistant', 'Earlier answer.'), message('latest', 'assistant', 'a'.repeat(3000)), message('t', 'tool', 'Tool output'),
    ] });
    client.older.set('older', { ...state.history, entries: [message('old', 'assistant', 'Old result.'), message('u', 'user', noted('u'.repeat(1500)))] });
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    await expect(voice.focusContext(new AbortController().signal)).resolves.toEqual({
      ref: voiceSessionRef('work'), title: 'Review', ask: `${'u'.repeat(1199)}…`, answer: `${'a'.repeat(2399)}…`,
    });
    expect(client.requests.map(item => item.params)).toEqual([
      { revision: state.revision, branch: state.branch, limit: 20 }, { revision: state.revision, branch: state.branch, limit: 20, cursor: 'older' },
    ]);
    expect(client.detached).toEqual(['work']);
  });

  it('omits empty focus fields and does not reuse an answer from before the latest user request', async () => {
    const client = new FakeSessionClient();
    const state = client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    client.update('work', { history: { ...state.history, entries: [message('a', 'assistant', 'Old result.'), message('u', 'user', noted('New ask'))] } });
    await expect(voice.focusContext(new AbortController().signal)).resolves.toEqual({ ref: voiceSessionRef('work'), title: 'fixture', ask: 'New ask' });
    client.update('work', { history: { ...state.history, entries: [message('u', 'user', noted('')), message('a', 'assistant', '```ts\ncode\n```')] } });
    await expect(voice.focusContext(new AbortController().signal)).resolves.toEqual({ ref: voiceSessionRef('work'), title: 'fixture' });
    client.update('work', { history: { ...state.history, entries: [message('a', 'assistant', 'Only an answer.')] } });
    await expect(voice.focusContext(new AbortController().signal)).resolves.toEqual({ ref: voiceSessionRef('work'), title: 'fixture', answer: 'Only an answer.' });
  });

  it('returns undefined for absent focus, failures and aborts and releases failed reads', async () => {
    const client = new FakeSessionClient();
    const voice = createVoiceSessions({ cwd: '/fixture', client });
    await expect(voice.focusContext(new AbortController().signal)).resolves.toBeUndefined();
    expect(client.attached).toEqual([]);
    voice.setFocus(voiceSessionRef('missing'));
    await expect(voice.focusContext(new AbortController().signal)).resolves.toBeUndefined();
    client.add('work');
    voice.setFocus(voiceSessionRef('work'));
    await expect(voice.focusContext(AbortSignal.abort())).resolves.toBeUndefined();
    expect(client.attached).toEqual([]);
    client.offline = true;
    await expect(voice.focusContext(new AbortController().signal)).resolves.toBeUndefined();
    expect(client.detached).toEqual(['work']);
    expect(client.bindings.size).toBe(0);
  });

  it('serializes focus reads after pending tool calls', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    let release!: () => void;
    const held = new Promise<void>(resolve => { release = resolve; });
    const attach = client.attach.bind(client);
    vi.spyOn(client, 'attach').mockImplementationOnce(async id => { await held; return attach(id); });
    const sent = call(voice, 'send_message', { text: 'Check tests' });
    const context = voice.focusContext(new AbortController().signal);
    expect(client.requests).toEqual([]);
    release();
    await sent;
    await expect(context).resolves.toEqual({ ref: voiceSessionRef('work'), title: 'fixture', ask: 'Check tests' });
    expect(client.requests.map(item => item.op)).toEqual(['prompt', 'session.history']);
  });

  it('resolves undefined when focus reading is aborted during attachment cleanup', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ cwd: '/fixture', client, focus: voiceSessionRef('work') });
    const controller = new AbortController();
    const detach = client.detach.bind(client);
    vi.spyOn(client, 'detach').mockImplementationOnce(async id => { controller.abort(); return detach(id); });
    await expect(voice.focusContext(controller.signal)).resolves.toBeUndefined();
    expect(client.bindings.size).toBe(0);
  });
});

import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { voiceSessionRef, type VoiceAnnouncement, type VoiceProgress, type VoiceSessions } from '../src/contracts.js';
import { Attachments, SessionList } from '../src/sessions/client.js';
import { createVoiceSessions } from '../src/sessions/index.js';
import { questionText } from '../src/sessions/text.js';
import { SessionWatcher } from '../src/sessions/watcher.js';
import { askUserForm, askUserQuestion, call, FakeSessionClient, interaction, message } from './fixtures/sessions-client.js';

const cleanups: VoiceSessions[] = [];
beforeEach(() => vi.useFakeTimers());
afterEach(async () => {
  for (const voice of cleanups.splice(0)) await voice.close();
  vi.useRealTimers();
});

const tick = () => vi.advanceTimersByTimeAsync(2_500);

function watch(client: FakeSessionClient) {
  const voice = createVoiceSessions({ cwd: '/fixture', client });
  cleanups.push(voice);
  const events: VoiceAnnouncement[] = [];
  voice.onAnnouncement(event => events.push(event));
  return { voice, events };
}

it('announces new questions and results once, derives waiting from interactions, and detaches idle sessions', async () => {
  const client = new FakeSessionClient();
  const earlier = Date.now() - 10_000;
  client.add('old', { run: { id: 'old-run', state: 'idle' } });
  const task = client.add('task', { title: 'Recent tests', run: { id: 'run', state: 'running' },
    interactions: [interaction('task', 'old-question', { kind: 'input', title: 'Old question' }, earlier)],
  });
  const { voice, events } = watch(client);
  const onChange = vi.fn();
  voice.onChange(onChange);
  await Promise.all([voice.start(), voice.start()]);
  expect(events).toEqual([]);
  expect(client.requests).toHaveLength(1);
  expect(voice.snapshot()).toEqual(expect.arrayContaining([
    { ref: voiceSessionRef('task'), title: 'Recent tests', state: 'waiting', detail: 'Old question' },
    { ref: voiceSessionRef('old'), title: 'fixture', state: 'idle' },
  ]));
  client.update('task', { interactions: [] });
  await tick();
  expect(voice.snapshot()[0]?.state).toBe('working');
  const question = interaction('task', 'unique', { kind: 'select', title: 'Keep what?', multiple: false,
    choices: [{ id: '1', title: 'Cache' }, { id: '2', title: 'Artifacts' }] });
  client.update('task', { interactions: [question] });
  await tick();
  expect(voice.snapshot()[0]).toMatchObject({ state: 'waiting' });
  expect(events).toEqual([{ id: 'task:question:unique', ref: voiceSessionRef('task'), title: 'Recent tests', kind: 'question', text: 'Keep what? Choices: 1. Cache; 2. Artifacts.' }]);
  voice.delivered(events[0]!.id);
  client.offline = true;
  await tick();
  expect(voice.snapshot()[0]?.state).toBe('waiting');
  client.offline = false;
  await tick();
  expect(events).toHaveLength(1);

  client.update('task', { interactions: [], run: { id: 'run', state: 'idle' }, history: { ...task.history, entries: [
    message('assistant', 'assistant', `Passed in Safari.\n\n${'x'.repeat(800)}`, 'stop'),
  ] } });
  await tick();
  expect(events[1]).toEqual({ id: 'task:run:run', ref: voiceSessionRef('task'), title: 'Recent tests', kind: 'finished',
    text: `Run finished. Passed in Safari. ${'x'.repeat(581)}…` });
  expect(client.detached).toEqual(['task']);
  expect(onChange).toHaveBeenCalledTimes(4);
  voice.delivered(events[1]!.id);
  await tick();
  await voice.close();
  await voice.start();
  await tick();
  expect(events).toHaveLength(2);
});

it('announces observed provider failure and skips old assistant text when a new run is interrupted', async () => {
  const client = new FakeSessionClient();
  const task = client.add('task', { run: { id: 'fail', state: 'running' } });
  const { voice, events } = watch(client);
  await voice.start();
  client.update('task', { run: { id: 'fail', state: 'idle' }, history: { ...task.history, entries: [
    message('assistant', 'assistant', 'Could not run tests.', 'error'),
  ] } });
  await tick();
  expect(events[0]).toMatchObject({ kind: 'failed', text: 'Run failed. Could not run tests.' });

  voice.setFocus(voiceSessionRef('task'));
  await call(voice, 'send_message', { text: 'Try again' });
  client.update('task', { run: { id: 'run-1', state: 'interrupted' }, history: client.sessions.get('task')!.history });
  await tick();
  expect(events[1]).toMatchObject({ kind: 'failed', text: 'Run interrupted.' });
});

it('announces work sent by voice even if it starts and finishes between list polls', async () => {
  const client = new FakeSessionClient();
  client.finishImmediately = true;
  client.add('task');
  const { voice, events } = watch(client);
  await voice.start();
  expect(await call(voice, 'send_message', { session_id: 'task', text: 'Run quickly' })).toHaveProperty('delivery', 'prompt');
  expect(client.bindings.has('task')).toBe(true);
  await tick();
  expect(events).toEqual([{ id: 'task:run:run-1', ref: voiceSessionRef('task'), title: 'fixture', kind: 'finished', text: 'Run finished. Fast result.' }]);
  expect(client.bindings.has('task')).toBe(false);
});

it('recognizes daemon run failures with no assistant message and does not reuse an old error notice', async () => {
  const client = new FakeSessionClient();
  client.add('task', { run: { id: 'fails', state: 'running' } });
  const { voice, events } = watch(client);
  await voice.start();
  client.update('task', { run: { id: 'fails', state: 'idle' }, presentation: [{ id: 'run-error', kind: 'notification', level: 'error', text: 'Run failed.' }] });
  await tick();
  expect(events[0]).toMatchObject({ kind: 'failed', text: 'Run failed.' });

  await call(voice, 'send_message', { session_id: 'task', text: 'Retry' });
  client.update('task', { run: { id: 'run-1', state: 'idle' } });
  await tick();
  expect(events[1]).toMatchObject({ kind: 'finished', text: 'Run finished.' });
});

it('bounds all owned attachments to eight and never binds idle rows merely to watch them', async () => {
  const client = new FakeSessionClient();
  client.add('idle');
  for (let i = 0; i < 12; i++) client.add(`work-${i}`, { run: { state: 'running', id: `run-${i}` } });
  const { voice } = watch(client);
  voice.setFocus(voiceSessionRef('work-0'));
  await voice.start();
  expect(client.bindings.size).toBe(8);
  expect(client.bindings.has('work-0')).toBe(true);
  expect(client.attached).not.toContain('idle');
  expect(await call(voice, 'read_session', { session_id: 'idle' })).toEqual({ session_id: 'idle', messages: [] });
  await tick();
  expect(client.peak).toBe(8);
  expect(client.bindings.size).toBe(8);
  expect(client.bindings.has('idle')).toBe(false);
  await voice.close();
  expect(client.bindings.size).toBe(0);
  const previous = client.requests.length;
  await tick();
  expect(client.requests).toHaveLength(previous);
});

it('does not expose approval or tool input in a waiting announcement', async () => {
  const client = new FakeSessionClient();
  client.add('task', { run: { state: 'running', id: 'run' } });
  const { voice, events } = watch(client);
  await voice.start();
  client.update('task', { interactions: [interaction('task', 'approval', { kind: 'tool_approval', toolName: 'bash', toolCallId: 'call',
    summary: 'secret arguments', options: [{ id: 'allow', title: 'Allow' }] }, Date.now() + 1)] });
  await tick();
  expect(events).toHaveLength(1);
  expect(events[0]).toMatchObject({ kind: 'question', text: 'This question must be answered in Felan.' });
});

it('announces ask_user wizard questions with numbered options and freeform instructions', async () => {
  const client = new FakeSessionClient();
  client.add('task', { run: { state: 'running', id: 'run' } });
  const { voice, events } = watch(client);
  await voice.start();
  const form = askUserForm([askUserQuestion({ allowMultiple: true, allowFreeform: true }),
    askUserQuestion({ id: 'name', header: 'Name', question: 'What name?', options: [], allowFreeform: true })]);
  client.update('task', { interactions: [interaction('task', 'wizard', { kind: 'form', form }, Date.now() + 1)] });
  await tick();
  expect(events).toEqual([{ id: 'task:question:wizard', ref: voiceSessionRef('task'), title: 'fixture', kind: 'question',
    text: '2 questions. Database: Which database should we use? Choices: 1. PostgreSQL; 2. SQLite. Or give your own answer. Name: What name? Or give your own answer.' }]);
  await tick();
  expect(events).toHaveLength(1);
});

it('bounds spoken ask_user questions and refuses unknown forms or local-console authority', () => {
  const form = askUserForm([askUserQuestion({ header: 'h'.repeat(220), question: 'q'.repeat(300),
    options: Array.from({ length: 22 }, (_, index) => ({ title: `Choice ${index + 1} ${'o'.repeat(100)}` })) })]);
  const question = interaction('task', 'bounded', { kind: 'form', form });
  const options = Array.from({ length: 20 }, (_, index) => `${index + 1}. Choice ${index + 1} ${'o'.repeat(79 - `Choice ${index + 1} `.length)}…`);
  expect(questionText(question)).toBe(`${'h'.repeat(179)}…: ${'q'.repeat(239)}… Choices: ${options.join('; ')}. 2 more in Felan.`);
  expect(questionText({ ...question, authority: 'local-console' })).toBe('This question must be answered in Felan.');
  expect(questionText({ ...question, request: { kind: 'form', form: { ...form, hint: { id: 'other', version: '2' } } } }))
    .toBe('This question must be answered in Felan.');
});

it('ignores subagent sessions in the overview, announcements and attachments', async () => {
  const client = new FakeSessionClient();
  client.add('parent', { title: 'Main work', run: { id: 'main-run', state: 'running' } });
  client.add('child', { title: 'Subagent', parent: 'parent', root: 'parent', run: { id: 'child-run', state: 'running' } });
  const { voice, events } = watch(client);
  await voice.start();
  expect(voice.snapshot().map(summary => summary.ref.session)).toEqual(['parent']);
  client.update('child', { run: { id: 'child-run', state: 'idle' } });
  await tick();
  expect(events).toEqual([]);
  expect(client.requests.some(request => request.op === 'attach' && request.session === 'child')).toBe(false);
});

it('relays only the newest eligible pre-tool text and never goes back to older progress', async () => {
  const client = new FakeSessionClient();
  const task = client.add('task', { run: { id: 'run', state: 'running' } });
  client.update('task', { history: { ...task.history, entries: [
    message('old', 'assistant', 'Old turn', 'toolUse'), message('user', 'user', 'Check tests'),
    message('first', 'assistant', 'First step', 'toolUse'), message('latest', 'assistant', 'x'.repeat(500), 'toolUse'),
    message('empty', 'assistant', '```ts\ncode\n```', 'toolUse'), message('final', 'assistant', 'Not pre-tool', 'stop'),
    message('tool', 'tool', 'Tool output'),
  ] } });
  const { voice } = watch(client);
  const progress: VoiceProgress[] = [];
  voice.onProgress(item => progress.push(item));
  await voice.start();
  expect(progress).toEqual([{ id: 'task:progress:latest', ref: voiceSessionRef('task'), text: `${'x'.repeat(399)}…` }]);
  await tick();
  expect(progress).toHaveLength(1);
  client.update('task', { history: { ...task.history, entries: [
    message('old', 'assistant', 'Do not relay before the user', 'toolUse'), message('user', 'user', 'Next request'),
  ] } });
  await tick();
  expect(progress).toHaveLength(1);
});

it('relays progress only from live active runs and sends it before announcements with isolated listeners', async () => {
  const client = new FakeSessionClient();
  const task = client.add('task', { run: { id: 'run', state: 'running' } });
  const idle = client.add('idle');
  client.update('idle', { history: { ...idle.history, entries: [message('idle', 'assistant', 'Idle progress', 'toolUse')] } });
  const { voice } = watch(client);
  const order: string[] = [];
  voice.onProgress(() => { throw new Error('Observer failed'); });
  const unsubscribe = voice.onProgress(item => order.push(item.id));
  voice.onAnnouncement(item => order.push(item.id));
  await voice.start();
  client.update('task', { history: { ...task.history, entries: [message('progress', 'assistant', 'Checking tests', 'toolUse')] },
    interactions: [interaction('task', 'question', { kind: 'input', title: 'What next?' }, Date.now() + 1)] });
  await tick();
  expect(order).toEqual(['task:progress:progress', 'task:question:question']);
  unsubscribe();
  client.update('task', { run: { id: 'run', state: 'idle' }, interactions: [],
    history: { ...task.history, entries: [message('settled', 'assistant', 'Settled progress', 'toolUse')] } });
  await tick();
  expect(order).toEqual(['task:progress:progress', 'task:question:question', 'task:run:run']);
  expect(client.attached).not.toContain('idle');
});

it('skips the assistant entry excluded by runStarted even if the snapshot has not received the new user message', async () => {
  const client = new FakeSessionClient();
  const task = client.add('task');
  client.update('task', { history: { ...task.history, entries: [message('old', 'assistant', 'Old pre-tool text', 'toolUse')] } });
  const { voice } = watch(client);
  const progress = vi.fn();
  voice.onProgress(progress);
  await voice.start();
  await call(voice, 'send_message', { session_id: 'task', text: 'Try again' });
  client.update('task', { history: { ...task.history, entries: [message('old', 'assistant', 'Old pre-tool text', 'toolUse')] } });
  await tick();
  expect(progress).not.toHaveBeenCalled();
  client.update('task', { history: { ...task.history, entries: [
    message('old', 'assistant', 'Old pre-tool text', 'toolUse'), message('new', 'assistant', 'New pre-tool text', 'toolUse'),
  ] } });
  await tick();
  expect(progress).toHaveBeenCalledExactlyOnceWith({ id: 'task:progress:new', ref: voiceSessionRef('task'), text: 'New pre-tool text' });
});

it('concludes a run on this device from the first state after its start, because the daemon orders that state with its reply', async () => {
  const client = new FakeSessionClient();
  client.add('task');
  const attachments = new Attachments(client);
  const watcher = new SessionWatcher(new SessionList(client, Date.now), attachments);
  const { signal } = new AbortController();
  watcher.reset();
  await watcher.poll(undefined, signal);
  watcher.runStarted(await attachments.attach(voiceSessionRef('task')), 'started');
  const { announcements } = await watcher.poll(undefined, signal);
  expect(announcements.map(item => [item.id, item.text])).toEqual([['task:run:started', 'Run finished.']]);
  expect(client.bindings.size).toBe(0);
});

it('bounds relayed progress IDs to a FIFO of 512 entries', async () => {
  const client = new FakeSessionClient();
  const task = client.add('task', { run: { id: 'run', state: 'running' } });
  const attachments = new Attachments(client);
  const watcher = new SessionWatcher(new SessionList(client, Date.now), attachments);
  const signal = new AbortController().signal;
  for (let index = 0; index <= 512; index++) {
    client.update('task', { history: { ...task.history, entries: [message(`p${index}`, 'assistant', 'Progress', 'toolUse')] } });
    expect((await watcher.poll(undefined, signal)).progress).toHaveLength(1);
  }
  expect((await watcher.poll(undefined, signal)).progress).toEqual([]);
  client.update('task', { history: { ...task.history, entries: [message('p0', 'assistant', 'Progress', 'toolUse')] } });
  expect((await watcher.poll(undefined, signal)).progress).toEqual([{ id: 'task:progress:p0', ref: voiceSessionRef('task'), text: 'Progress' }]);
  await attachments.detach(voiceSessionRef('task'));
});

it('retains focused active attachments but releases idle focus reads while watching', async () => {
  const client = new FakeSessionClient();
  client.add('active', { run: { id: 'run', state: 'running' } });
  client.add('idle');
  const { voice } = watch(client);
  await voice.start();
  voice.setFocus(voiceSessionRef('active'));
  await expect(voice.focusContext(new AbortController().signal)).resolves.toMatchObject({ ref: voiceSessionRef('active') });
  expect(client.bindings.has('active')).toBe(true);
  voice.setFocus(voiceSessionRef('idle'));
  await expect(voice.focusContext(new AbortController().signal)).resolves.toMatchObject({ ref: voiceSessionRef('idle') });
  expect(client.bindings.has('idle')).toBe(false);
});

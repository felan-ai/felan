import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { VoiceAnnouncement, VoiceSessions } from '../../src/voice/contracts.js';
import { createVoiceSessions } from '../../src/voice/sessions/index.js';
import { call, FakeSessionClient, interaction, message } from './fixtures/sessions-client.js';

const cleanups: VoiceSessions[] = [];
beforeEach(() => vi.useFakeTimers());
afterEach(async () => {
  for (const voice of cleanups.splice(0)) await voice.close();
  vi.useRealTimers();
});

const tick = () => vi.advanceTimersByTimeAsync(2_500);

function watch(client: FakeSessionClient) {
  const voice = createVoiceSessions({ client });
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
    { session: 'task', title: 'Recent tests', state: 'waiting', detail: 'Old question' },
    { session: 'old', title: 'fixture', state: 'idle' },
  ]));
  client.update('task', { interactions: [] });
  await tick();
  expect(voice.snapshot()[0]?.state).toBe('working');
  const question = interaction('task', 'unique', { kind: 'select', title: 'Keep what?', multiple: false,
    choices: [{ id: '1', title: 'Cache' }, { id: '2', title: 'Artifacts' }] });
  client.update('task', { interactions: [question] });
  await tick();
  expect(voice.snapshot()[0]).toMatchObject({ state: 'waiting' });
  expect(events).toEqual([{ id: 'task:question:unique', session: 'task', title: 'Recent tests', kind: 'question', text: 'Keep what? Choices: 1. Cache; 2. Artifacts.' }]);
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
  expect(events[1]).toEqual({ id: 'task:run:run', session: 'task', title: 'Recent tests', kind: 'finished',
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

  voice.setFocus('task');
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
  expect(events).toEqual([{ id: 'task:run:run-1', session: 'task', title: 'fixture', kind: 'finished', text: 'Run finished. Fast result.' }]);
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
  voice.setFocus('work-0');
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

it('ignores subagent sessions in the overview, announcements and attachments', async () => {
  const client = new FakeSessionClient();
  client.add('parent', { title: 'Main work', run: { id: 'main-run', state: 'running' } });
  client.add('child', { title: 'Subagent', parent: 'parent', root: 'parent', run: { id: 'child-run', state: 'running' } });
  const { voice, events } = watch(client);
  await voice.start();
  expect(voice.snapshot().map(summary => summary.session)).toEqual(['parent']);
  client.update('child', { run: { id: 'child-run', state: 'idle' } });
  await tick();
  expect(events).toEqual([]);
  expect(client.requests.some(request => request.op === 'attach' && request.session === 'child')).toBe(false);
});

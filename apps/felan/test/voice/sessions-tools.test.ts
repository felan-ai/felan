import type { Interaction } from '@felan-ai/session-protocol';
import { describe, expect, it, vi } from 'vitest';
import { createVoiceSessions } from '../../src/voice/sessions/index.js';
import { call, FakeSessionClient, interaction, message } from './fixtures/sessions-client.js';

describe('voice session tools', () => {
  it('advertises closed JSON schemas and refuses malformed, extra, missing or cancelled arguments', async () => {
    const client = new FakeSessionClient();
    const voice = createVoiceSessions({ client, focus: 'work' });
    expect(voice.tools.map(tool => tool.name)).toEqual([
      'list_sessions', 'read_session', 'create_session', 'send_message', 'answer_question', 'cancel_run', 'switch_model', 'focus_session',
    ]);
    for (const tool of voice.tools) expect(tool.parameters.additionalProperties).toBe(false);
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
    const voice = createVoiceSessions({ client });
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
    const voice = createVoiceSessions({ client, focus: 'work' });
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
    expect(voice.focus()).toBe('created-1');
    expect(client.requests).toEqual([
      { op: 'sessions.create', params: { cwd: '/focused' }, session: undefined },
      { op: 'session.rename', params: { name: 'Test review' }, session: 'created-1' },
      { op: 'prompt', params: { text: 'Review the tests.' }, session: 'created-1' },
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
    const voice = createVoiceSessions({ client });
    expect(await call(voice, 'create_session', { text: 'Start work.' })).toEqual({
      session_id: 'created-1', error: 'Session created, but its setup or first message did not complete. Try again later.',
    });
    expect(voice.focus()).toBe('created-1');
  });

  it('prompts idle sessions and steers or follows up active runs; cancellation uses an explicit session and current run ID', async () => {
    const client = new FakeSessionClient();
    const voice = createVoiceSessions({ client });
    client.add('work');
    expect(await call(voice, 'send_message', { text: 'Hi' })).toHaveProperty('error');
    voice.setFocus('work');
    expect(await call(voice, 'send_message', { text: 'Hi', delivery: 'follow_up' })).toEqual({ session_id: 'work', delivery: 'prompt' });
    expect(await call(voice, 'send_message', { text: 'Also Firefox' })).toEqual({ session_id: 'work', delivery: 'steer' });
    expect(await call(voice, 'send_message', { session_id: 'work', text: 'Also Chrome', delivery: 'follow_up' })).toEqual({ session_id: 'work', delivery: 'follow_up' });
    expect(await call(voice, 'send_message', { text: 'Invalid', delivery: 'send' })).toHaveProperty('error');
    expect(await call(voice, 'cancel_run', {})).toHaveProperty('error');
    expect(await call(voice, 'cancel_run', { session_id: 'work' })).toEqual({ session_id: 'work', cancelled: true });
    client.update('work', { run: { state: 'idle' } });
    expect(await call(voice, 'cancel_run', { session_id: 'work' })).toHaveProperty('error');
    expect(client.requests.map(item => [item.op, item.params])).toEqual([
      ['prompt', { text: 'Hi' }], ['steer', { text: 'Also Firefox' }], ['follow_up', { text: 'Also Chrome' }], ['cancel', { runId: 'run-1' }],
    ]);
  });

  it('matches choices unambiguously, accepts explicit confirmation and preserves input text', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ client, focus: 'work' });
    const ask = (id: string, request: Interaction['request']) => client.update('work', { interactions: [interaction('work', id, request)] });
    ask('choose', { kind: 'select', title: 'What should we keep?', choices: [
      { id: '0', title: 'Keep cache' }, { id: '1', title: 'Keep artifacts' }, { id: '2', title: 'Use fresh files' },
    ], multiple: true });
    expect(await call(voice, 'answer_question', { answer: 'keep' })).toEqual({ error: expect.stringContaining('unique choice'),
      choices: ['Keep cache', 'Keep artifacts', 'Use fresh files'] });
    expect(await call(voice, 'answer_question', { answer: 'option two and Use fresh files' })).toEqual({ session_id: 'work', answered: true });
    ask('confirm', { kind: 'confirm', title: 'Continue?', message: 'Continue with this plan.' });
    expect(await call(voice, 'answer_question', { answer: 'maybe' })).toEqual({ error: expect.any(String), choices: ['Yes', 'No'] });
    expect(await call(voice, 'answer_question', { answer: 'No thanks.' })).toHaveProperty('answered', true);
    ask('confirm-yes', { kind: 'confirm', title: 'Continue?', message: 'Continue with this plan.' });
    expect(await call(voice, 'answer_question', { answer: 'Yes please!' })).toHaveProperty('answered', true);
    ask('input', { kind: 'input', title: 'What name?' });
    expect(await call(voice, 'answer_question', { answer: ' Acme, Inc. ' })).toHaveProperty('answered', true);
    expect(await call(voice, 'answer_question', { answer: 'More' })).toHaveProperty('error');
    expect(client.requests.map(item => item.params)).toEqual([
      { interactionId: 'choose', answer: { kind: 'select', choices: ['1', '2'] } },
      { interactionId: 'confirm', answer: { kind: 'confirm', confirmed: false } },
      { interactionId: 'confirm-yes', answer: { kind: 'confirm', confirmed: true } },
      { interactionId: 'input', answer: { kind: 'input', text: ' Acme, Inc. ' } },
    ]);
  });

  it('never sends answers to protected or multiple pending interactions', async () => {
    const client = new FakeSessionClient();
    client.add('work');
    const voice = createVoiceSessions({ client, focus: 'work' });
    const requests: Interaction['request'][] = [
      { kind: 'tool_approval', toolCallId: 'tool', toolName: 'bash', summary: 'secret input', options: [{ id: 'yes', title: 'Approve' }] },
      { kind: 'dependency', dependency: 'fixture', message: 'Install the dependency' },
      { kind: 'editor', title: 'Edit', initialValue: '' },
      { kind: 'form', form: { title: 'Title', elements: [], actions: [] } },
    ];
    for (const request of requests) {
      client.update('work', { interactions: [interaction('work', request.kind, request)] });
      expect(await call(voice, 'answer_question', { answer: 'yes' })).toEqual({ error: 'This question must be answered in Felan.' });
    }
    const confirm = interaction('work', 'confirm', { kind: 'confirm', title: 'Continue?', message: '' });
    client.update('work', { interactions: [{ ...confirm, authority: 'local-console' }] });
    expect(await call(voice, 'answer_question', { answer: 'yes' })).toHaveProperty('error');
    client.update('work', { interactions: [confirm, { ...confirm, id: 'other' }] });
    expect(await call(voice, 'answer_question', { answer: 'yes' })).toHaveProperty('error', expect.stringContaining('Multiple'));
    expect(client.requests).toEqual([]);
  });

  it('chooses a model from the attached session catalog and reports ambiguities', async () => {
    const client = new FakeSessionClient();
    client.add('work', { catalog: { tools: [], commands: [], models: [
      { provider: 'a', id: 'opus-4.8', label: 'Claude Opus 4.8', thinking: [] },
      { provider: 'b', id: 'opus-4.8', label: 'Claude Opus 4.8', thinking: [] },
      { provider: 'a', id: 'sonnet-5', label: 'Claude Sonnet 5', thinking: [] },
    ] } });
    const voice = createVoiceSessions({ client, focus: 'work' });
    expect(await call(voice, 'switch_model', { model: 'Opus' })).toEqual({ error: 'Model name is ambiguous.', candidates: ['a/opus-4.8', 'b/opus-4.8'] });
    expect(await call(voice, 'switch_model', { model: 'nonexistent' })).toHaveProperty('error');
    expect(await call(voice, 'switch_model', { model: 'a/opus-4.8' })).toEqual({ session_id: 'work', model: 'a/opus-4.8' });
    expect(await call(voice, 'switch_model', { model: 'Sonnet 5' })).toEqual({ session_id: 'work', model: 'a/sonnet-5' });
    expect(client.requests.map(item => item.params)).toEqual([{ provider: 'a', id: 'opus-4.8' }, { provider: 'a', id: 'sonnet-5' }]);
  });
});

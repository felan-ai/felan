import { expect, it, vi } from 'vitest';
import { gate } from '../../../daemon/test/fixtures/server.js';
import { accepted, waitForDaemonRun } from '../../src/acp/daemon-session.js';
import { createVoiceSessions, VOICE_INTERACTION_KINDS } from '../../../voice/src/sessions/index.js';
import { StoredSessions } from '../../src/client/stored-sessions.js';
import { voiceSessionClient } from '../../src/voice/session-client.js';
import { acpDaemonFixture } from '../acp-daemon-fixture.js';
import { FakeWire, host, session as elsewhere } from '../stored-wire-fixture.js';
import { call } from '../../../voice/test/fixtures/sessions-client.js';

it('uses the real daemon without taking ownership of questions away from the TUI', async () => {
  const stream = gate();
  const fixture = await acpDaemonFixture({ onStream: () => stream.promise });
  const session = fixture.root.sessionId;
  const target = { kind: 'isolated' as const, directory: fixture.directory, namespaceId: 'fixture' };
  const tui = fixture.createClient({ target, kind: 'tui', clientVersion: 'fixture', interactionKinds: ['select', 'confirm', 'input', 'tool_approval'] });
  const client = fixture.createClient({ target, kind: 'headless', clientVersion: 'fixture', interactionKinds: [...VOICE_INTERACTION_KINDS] });
  const voice = createVoiceSessions({ cwd: '/fixture', client, focus: { session } });
  try {
    await Promise.all([tui.connect(), client.connect()]);
    accepted(await tui.attach(session));
    const { runId } = accepted(await tui.request('prompt', { text: 'Run the tests.' }, { session }));
    await vi.waitFor(() => expect(fixture.registry.listed().some(row => row.id === session && row.run.state === 'running')).toBe(true), { timeout: 10_000 });
    await voice.start();
    expect(voice.snapshot()).toContainEqual(expect.objectContaining({ ref: { session }, state: 'working' }));
    expect(fixture.registry.attachmentCount(session)).toBe(2);

    const scope = { kind: 'session' as const, root: session, session };
    const ordinary = fixture.broker.request({ kind: 'confirm', title: 'Continue?', message: '' }, scope);
    await vi.waitFor(() => {
      expect(tui.getInteractions({ includeSessions: true })).toHaveLength(1);
      expect(client.getInteractions({ includeSessions: true })).toHaveLength(1);
    }, { timeout: 10_000 });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] })).toEqual({ session_id: session, answered: true });
    await expect(ordinary).resolves.toEqual({ state: 'answered', answer: { kind: 'confirm', confirmed: true } });

    const protectedQuestion = fixture.broker.request({ kind: 'tool_approval', toolCallId: 'fixture', toolName: 'bash', summary: 'Test approval',
      options: [{ id: 'reject', title: 'Reject' }] }, scope);
    await vi.waitFor(() => {
      expect(tui.getInteractions({ includeSessions: true })[0]?.request.kind).toBe('tool_approval');
      expect(client.getInteractions({ includeSessions: true })[0]?.request.kind).toBe('tool_approval');
    }, { timeout: 10_000 });
    expect(await call(voice, 'answer_question', { answers: [{ question: 1, choices: [1] }] })).toEqual({ error: 'This question must be answered in Felan.' });
    await voice.close();
    expect(fixture.registry.attachmentCount(session)).toBe(1);
    const interaction = tui.getInteractions({ includeSessions: true })[0]!;
    accepted(await tui.request('interaction.answer', { interactionId: interaction.id, answer: { kind: 'tool_approval', optionId: 'reject' } }, { session }));
    await expect(protectedQuestion).resolves.toEqual({ state: 'answered', answer: { kind: 'tool_approval', optionId: 'reject' } });

    stream.resolve();
    await waitForDaemonRun(tui, session, runId);
    const result = await call(voice, 'read_session', {});
    expect(result.messages).toEqual(expect.arrayContaining([{ role: 'user', text: 'Run the tests.' }, { role: 'assistant', text: expect.any(String) }]));
  } finally {
    stream.resolve();
    await voice.close();
    await fixture.dispose();
  }
});

it('reaches a session on another device through Felan and leaves the daemon its own sessions', async () => {
  const fixture = await acpDaemonFixture();
  const here = fixture.root.sessionId;
  const target = { kind: 'isolated' as const, directory: fixture.directory, namespaceId: 'fixture' };
  const daemon = fixture.createClient({ target, kind: 'headless', clientVersion: 'fixture', interactionKinds: [...VOICE_INTERACTION_KINDS] });
  const wire = new FakeWire();
  const stored = new StoredSessions(async () => wire, { presence: false });
  const account = {
    current: async () => ({ apiUrl: 'https://felan.test', user: { id: 'user' } }),
    async *sessionPages() {
      yield [{ session: elsewhere, host: { id: host.id, name: host.name, kind: host.kind, teamId: host.teamId }, title: 'Stored title',
        directory: 'project', state: 'open' as const, runState: 'idle' as const, updatedAt: Date.now() }];
    },
  };
  const client = voiceSessionClient(daemon, account, { sessions: stored, reset: async () => {}, close: async () => stored.close() });
  const voice = createVoiceSessions({ cwd: '/fixture', client });
  try {
    await client.connect();
    expect(await call(voice, 'list_sessions', {})).toEqual(expect.arrayContaining([
      { session_id: elsewhere, title: 'Stored title', state: 'idle', detail: '', device: 'Other device' },
      expect.objectContaining({ session_id: here }),
    ]));
    // The newest page comes with the open, and voice asks Felan for one page before it.
    expect(await call(voice, 'read_session', { session_id: elsewhere })).toEqual({ session_id: elsewhere, messages: [
      { role: 'assistant', text: 'row 2' }, { role: 'assistant', text: 'row 3' },
    ] });
    expect(wire.rowsBefore).toHaveBeenCalledOnce();
    expect(wire.archive).not.toHaveBeenCalled();
    expect(await call(voice, 'send_message', { session_id: elsewhere, text: 'Continue.' })).toEqual({ session_id: elsewhere, delivery: 'prompt' });
    expect(wire.send).toHaveBeenCalledExactlyOnceWith(
      { id: expect.any(String), command: { op: 'prompt', session: elsewhere, params: { text: expect.stringContaining('Continue.') } } }, expect.anything());
    expect(wire.watch).not.toHaveBeenCalled();
    expect(wire.close).toHaveBeenCalledWith(elsewhere);

    expect(await call(voice, 'read_session', { session_id: here })).toEqual({ session_id: here, messages: [] });
    expect(fixture.registry.attachmentCount(here)).toBe(0);
    expect(wire.open).toHaveBeenCalledTimes(2);
  } finally {
    await voice.close();
    client.close();
    await fixture.dispose();
  }
});

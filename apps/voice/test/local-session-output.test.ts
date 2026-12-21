import { expect, it, vi } from 'vitest';
import { createVoiceEngine } from '../src/engine/index.js';
import { routerInstructions } from '../src/engine/instructions.js';
import { createVoiceSessions } from '../src/sessions/index.js';
import { FakeSessionClient, interaction, message } from './fixtures/sessions-client.js';

it('preserves local status and router output bytes', async () => {
  vi.useFakeTimers();
  const client = new FakeSessionClient();
  const work = client.add('work', { title: 'Auth review', catalog: { tools: [], commands: [], models: [
    { provider: 'fixture', id: 'model', label: 'Fixture model', thinking: [] },
  ] } });
  client.update('work', { history: { ...work.history, entries: [
    message('ask', 'user', 'Check the tests.'), message('answer', 'assistant', 'Tests pass.'),
  ] }, interactions: [interaction('work', 'name', { kind: 'input', title: 'What name?' })] });
  client.add('other', { title: 'Billing fix', run: { state: 'running', id: 'billing-run' } });
  const sessions = createVoiceSessions({ client, cwd: '/fixture' });
  const engine = createVoiceEngine({ sessions, broker: { connect: async () => ({ answer: 'answer' }), route: async () => ({ output: [] }) },
    createPeer: () => { throw new Error('No call expected'); } });
  try {
    await sessions.start();
    const statuses = [JSON.stringify(engine.status())];
    engine.dispatch({ type: 'focus', session: 'work' });
    statuses.push(JSON.stringify(engine.status()));
    const instructions = routerInstructions(sessions.focus(), sessions.snapshot(), []);
    const outputs: string[] = [];
    for (const [name, args] of [
      ['list_sessions', {}], ['read_session', {}], ['read_question', {}], ['answer_question', { answers: [{ question: 1, text: 'Acme' }] }],
      ['switch_model', { model: 'fixture/model' }], ['send_message', { text: 'Check Safari.' }], ['cancel_run', { session_id: 'work' }],
      ['focus_session', { session_id: 'other' }], ['create_session', { text: 'Review billing.', title: 'Billing review' }],
    ] as const) {
      outputs.push(await sessions.execute({ callId: name, name, arguments: JSON.stringify(args) }, new AbortController().signal));
    }
    statuses.push(JSON.stringify(engine.status()));
    await expect(`${JSON.stringify({ statuses, outputs, instructions }, null, 2)}\n`).toMatchFileSnapshot('./fixtures/local-session-output.json');
  } finally {
    await engine.close();
    vi.useRealTimers();
  }
});

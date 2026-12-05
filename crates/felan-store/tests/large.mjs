import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { agent, ask, json, now, record, request, session, store } from './fixture.mjs';
const s = store({ directory: join(agent, 'reference') });
try {
  s.createSession(session('s'));
  const prompt = request(1, 'prompt', {
    text: '',
    attachments: [{
      type: 'image',
      mimeType: 'image/png',
      data: 'A'.repeat(4 * Math.ceil(7 * 1024 * 1024 / 3) - 2) + '==',
    }],
  });
  prompt.env = { SECRET: 'unknown-launch-field' };
  const admission = s.admit(prompt, 'owner');
  const form = {
    title: 'Large review',
    markdown: 'Q'.repeat(128000),
    fallback: 'Review all content',
    input: {
      defaults: { first: 'D'.repeat(22000), second: 'D'.repeat(22000) },
      fields: ['first', 'second'].map((id) => ({ id, kind: 'string', label: id, required: true, maxLength: 32768 })),
    },
    actions: [{ id: 'submit', label: 'Submit', target: 'element', outcome: 'submit' }],
  };
  const i = { ...ask('large'), request: { kind: 'form', form } };
  s.putInteraction(i);
  const answer = {
    kind: 'form',
    actionId: 'submit',
    outcome: 'submit',
    values: { first: 'A'.repeat(32000), second: 'A'.repeat(32000) },
  };
  const a = request(2, 'interaction.answer', { interactionId: 'large', answer });
  s.admit(a, 'winner');
  s.answerInteraction(a.id, answer, 'cont');
  const message = { role: 'user', timestamp: now, content: 'x'.repeat(32 * 1024 * 1024) };
  const held = { ...record, queue: [{ kind: 'steer', origin: { kind: 'headless', attachment: 'a' }, message }] };
  let error;
  try {
    s.putHeldRuns([held]);
  } catch (e) {
    error = { code: e.code, message: e.message };
  }
  console.log(
    json({
      admission,
      interaction: i,
      answerRequest: a,
      error,
      snapshot: createHash('sha256').update(json(s.snapshot())).digest('hex'),
    }),
  );
} finally {
  s.close();
}

import { expect, it } from 'vitest';
import { Conversation } from '../../src/voice/engine/conversation.js';

it('ignores blank speech, actions and updates', () => {
  const conversation = new Conversation();
  conversation.add({ kind: 'user', text: ' \t\n' });
  conversation.add({ kind: 'felan', text: '' });
  conversation.add({ kind: 'action', text: ' ' });
  conversation.add({ kind: 'update', update: 'question', origin: 'ambient', title: 'auth', text: '\n' });
  expect(conversation.entries).toEqual([]);
});

it('keeps the newest 80 entries in order and bounds their text', () => {
  const conversation = new Conversation();
  for (let i = 0; i < 80; i++) conversation.add({ kind: 'user', text: `${i}` });
  conversation.add({ kind: 'update', update: 'failed', origin: 'voice', title: 'auth', text: 'é'.repeat(3_000) });
  expect(conversation.entries).toEqual([
    ...Array.from({ length: 79 }, (_, i) => ({ kind: 'user', text: `${i + 1}` })),
    { kind: 'update', update: 'failed', origin: 'voice', title: 'auth', text: 'é'.repeat(1_000) },
  ]);
});

it.each(['voice', 'ambient'] as const)('preserves the %s origin of an update', origin => {
  const conversation = new Conversation();
  const update = { kind: 'update', update: 'finished', origin, title: 'auth', text: 'Passed.' } as const;
  conversation.add(update);
  expect(conversation.entries).toEqual([update]);
});

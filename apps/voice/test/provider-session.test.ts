import { readFile } from 'node:fs/promises';
import { expect, it } from 'vitest';
import { providerSession } from '../src/engine/provider-session.js';
import type { VoiceInitialItem } from '../src/contracts.js';

it('builds the session body captured before moving provider formatting into the app', async () => {
  const captured = JSON.parse(await readFile(new URL('./fixtures/codex-connect-request.json', import.meta.url), 'utf8'));
  const { model: _, ...session } = captured.session;
  expect(providerSession({ instructions: 'Speak clearly.', voice: 'cove', initialItems: [
    { role: 'user', text: 'Which session is active?' }, { role: 'assistant', text: 'The project session is active.' },
  ] })).toEqual(session);
});

it.each([{}, { initialItems: [] }])('omits empty history and an unset voice for %j', options => {
  expect(providerSession({ instructions: '', ...options })).toEqual({ instructions: '', delegation: { type: 'client', ack_filler: true } });
});

it('maps user and assistant history in order and keeps the 48-item and 2048-byte limits', () => {
  const text = 'é'.repeat(1024);
  const initialItems = Array.from({ length: 48 }, (_, index) => ({ role: index % 2 ? 'assistant' as const : 'user' as const, text: `Turn ${index}` }));
  expect(providerSession({ instructions: '', initialItems }).initial_items).toEqual(initialItems.map(({ role, text }) => ({
    type: 'message', role, content: [{ type: role === 'user' ? 'input_text' : 'output_text', text }],
  })));
  expect(providerSession({ instructions: '', initialItems: [{ role: 'user', text }] }).initial_items).toEqual([
    { type: 'message', role: 'user', content: [{ type: 'input_text', text }] },
  ]);
  expect(() => providerSession({ instructions: '', initialItems: [...initialItems, initialItems[0]!] })).toThrow('Voice history exceeds 48 items');
  for (const text of ['', `${'é'.repeat(1024)}x`]) {
    expect(() => providerSession({ instructions: '', initialItems: [{ role: 'user', text }] })).toThrow('Voice history text must contain 1 to 2048 UTF-8 bytes');
  }
  expect(() => providerSession({ instructions: '', initialItems: [{ role: 'system', text: 'Not a call turn.' } as unknown as VoiceInitialItem] }))
    .toThrow('Invalid voice history role');
});

it.each(['é', '"', '\u0000'])('keeps the newest history that fits the encoded session budget for %j', character => {
  const initialItems = Array.from({ length: 48 }, (_, index) => ({ role: 'assistant' as const, text: `${index}: ${character.repeat(1000)}` }));
  const session = providerSession({ instructions: 'i'.repeat(15_000), voice: 'cove', initialItems });
  const history = session.initial_items as { type: string; role: string; content: { type: string; text: string }[] }[];
  expect(Buffer.byteLength(JSON.stringify(session))).toBeLessThanOrEqual(65_536);
  expect(history.length).toBeGreaterThan(0);
  expect(history.length).toBeLessThan(initialItems.length);
  expect(history.map(item => item.content[0]?.text)).toEqual(initialItems.slice(-history.length).map(item => item.text));
  const previous = initialItems[initialItems.length - history.length - 1]!;
  const larger = { ...session, initial_items: [{ type: 'message', role: previous.role, content: [{ type: 'output_text', text: previous.text }] }, ...history] };
  expect(Buffer.byteLength(JSON.stringify(larger))).toBeGreaterThan(65_536);
  expect(initialItems).toHaveLength(48);
});

it('omits history if no item fits and rejects an oversized session without history', () => {
  const instructions = '\u0000'.repeat(10_800);
  const session = providerSession({ instructions, initialItems: [{ role: 'user', text: '"'.repeat(2048) }] });
  expect(session).toEqual({ instructions, delegation: { type: 'client', ack_filler: true } });
  expect(() => providerSession({ instructions: '\u0000'.repeat(16_384) })).toThrow('Voice session exceeds 64 KiB encoded');
});

it('keeps the previous instruction and voice identifier byte limits', () => {
  const instructions = 'é'.repeat(8192);
  const voice = 'é'.repeat(64);
  expect(providerSession({ instructions, voice })).toMatchObject({ instructions, audio: { output: { voice } } });
  expect(() => providerSession({ instructions: `${instructions}x` })).toThrow('Voice instructions exceed the byte limit');
  for (const voice of ['', 'é'.repeat(65)]) expect(() => providerSession({ instructions, voice })).toThrow('Invalid voice identifier');
});

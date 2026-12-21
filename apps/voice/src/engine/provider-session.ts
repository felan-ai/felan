import type { JsonValue } from '@felan-ai/session-protocol';
import type { VoiceInitialItem } from '../contracts.js';
import { utf8Length } from '../utf8.js';

export function providerSession({ instructions, voice, initialItems = [] }: {
  readonly instructions: string;
  readonly voice?: string;
  readonly initialItems?: readonly VoiceInitialItem[];
}): Record<string, JsonValue> {
  if (utf8Length(instructions) > 16_384) throw new RangeError('Voice instructions exceed the byte limit');
  if (voice !== undefined && (!voice || utf8Length(voice) > 128)) throw new RangeError('Invalid voice identifier');
  if (initialItems.length > 48) throw new RangeError('Voice history exceeds 48 items');
  const items = initialItems.map(item => {
    if (item.role !== 'user' && item.role !== 'assistant') throw new Error('Invalid voice history role');
    if (!item.text || utf8Length(item.text) > 2_048) throw new RangeError('Voice history text must contain 1 to 2048 UTF-8 bytes');
    return { type: 'message', role: item.role,
      content: [{ type: item.role === 'user' ? 'input_text' : 'output_text', text: item.text }] };
  });
  const session: Record<string, JsonValue> = {
    instructions,
    ...(voice ? { audio: { output: { voice } } } : {}),
    ...(items.length ? { initial_items: items } : {}),
    delegation: { type: 'client', ack_filler: true },
  };
  while (utf8Length(JSON.stringify(session)) > 65_536) {
    if (!items.length) throw new RangeError('Voice session exceeds 64 KiB encoded');
    items.shift();
    if (!items.length) delete session.initial_items;
  }
  return session;
}

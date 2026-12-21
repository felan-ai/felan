import { utf8Length } from '../utf8.js';
type Speaker = 'user' | 'felan';

type ProviderEvent =
  | { type: 'delegation'; id: string; text: string }
  | { type: 'delta' | 'turn.done'; speaker: Speaker; text: string | undefined; turnId: string | undefined }
  | { type: 'speech.started'; speaker: Speaker }
  | { type: 'error'; message: string };

export const DELEGATION_TEXT_BYTES = 4_096;

export function record(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? value as Record<string, unknown> : undefined;
}

export function identifier(value: unknown): string | undefined {
  return typeof value === 'string' && value.length > 0 && value.length <= 256 && !/[\s\p{Cc}]/u.test(value)
    ? value : undefined;
}

export function safeLine(value: string, limit: number): string {
  // Remote messages and session titles can appear directly in a terminal.
  return displayText(value.slice(0, limit)).trim();
}

export function utf8Prefix(value: string, maxBytes: number): string {
  let end = 0;
  for (const character of value) {
    maxBytes -= utf8Length(character);
    if (maxBytes < 0) break;
    end += character.length;
  }
  return value.slice(0, end);
}

const displayText = (value: string) => value.replace(/[\p{Cc}\p{Bidi_Control}\p{Zl}\p{Zp}]/gu, ' ');
const transcript = (value: unknown) => typeof value === 'string' && value ? displayText(value.slice(0, 2_000)) : undefined;
const speakerForRole = (role: unknown) => role === 'assistant' ? 'felan' : role === 'user' ? 'user' : undefined;

export function providerEvent(raw: unknown): ProviderEvent | undefined {
  const data = record(raw);
  if (!data) return;
  const type = data['type'];
  switch (type) {
    case 'input_transcript.added':
    case 'output_transcript.added': {
      const item = record(data['item']);
      const text = transcript(item?.['text']);
      if (!text) return;
      const speaker = type === 'input_transcript.added' ? 'user' : 'felan';
      return { type: 'delta', speaker, text, turnId: identifier(item?.['turn_id'] ?? item?.['user_bidi_turn_id']) };
    }
    case 'turn.done': {
      const turn = record(data['turn']);
      const speaker = speakerForRole(turn?.['role']);
      if (!speaker) return;
      return { type, speaker, text: transcript(turn?.['transcript']), turnId: identifier(turn?.['id']) };
    }
    case 'turn.created': {
      const speaker = speakerForRole(record(data['turn'])?.['role']);
      return speaker ? { type: 'speech.started', speaker } : undefined;
    }
    case 'delegation.created': {
      const item = record(data['item']);
      const id = identifier(item?.['id']);
      const content = item?.['content'];
      if (!id || item?.['type'] !== 'delegation' || item['target'] !== 'client' || !Array.isArray(content)) return;
      let text = '';
      let remaining = DELEGATION_TEXT_BYTES;
      for (const rawPart of content) {
        const part = record(rawPart);
        const value = part?.['text'];
        if (part?.['type'] !== 'input_text' || typeof value !== 'string') continue;
        const chunk = utf8Prefix(value, remaining);
        text += chunk;
        remaining -= utf8Length(chunk);
        if (!remaining || chunk.length < value.length) break;
      }
      text = text.trim();
      if (text) return { type: 'delegation', id, text };
      break;
    }
    case 'session.closed':
      return { type: 'error', message: 'Voice connection dropped' };
    case 'error': {
      const message = record(data['error'])?.['message'] ?? data['message'];
      return { type, message: typeof message === 'string' ? safeLine(message, 400) || 'Voice service error' : 'Voice service error' };
    }
  }
}

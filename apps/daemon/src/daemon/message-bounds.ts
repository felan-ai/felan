import { LIMITS, MESSAGE_DISPLAY_KEY, type Message } from '@felan-ai/session-protocol';

const messageBytes = LIMITS.pageBytes / 4;
const notice = '[Clipped for display; full content remains in the canonical transcript.]';
const omitted = { projectionNotice: notice };
const bytes = (value: unknown): number => typeof value === 'string' ? jsonStringBytes(value) : Buffer.byteLength(JSON.stringify(value));
const measured = new WeakMap<Message, number>();

export function messageSize(message: Message): number {
  return measured.get(message) ?? bytes(message);
}

export function boundMessage(message: Message): Message {
  const originalSize = bytes(message);
  if (originalSize <= messageBytes) { measured.set(message, originalSize); return message; }
  const details = message.details;
  const context = message.context && bytes(message.context) > LIMITS.structuredBytes
    ? { ...message.context, text: encodedPrefix(message.context.text, LIMITS.structuredBytes) } : message.context;
  const projected: Message = { ...message, content: [], ...(context ? { context } : {}), ...(details === undefined ? {} : {
    details: bytes(details) <= LIMITS.structuredBytes ? details : {
      ...omitted,
      ...(details && typeof details === 'object' && !Array.isArray(details) && MESSAGE_DISPLAY_KEY in details
        && bytes(details[MESSAGE_DISPLAY_KEY]) <= LIMITS.structuredBytes / 2 ? { [MESSAGE_DISPLAY_KEY]: details[MESSAGE_DISPLAY_KEY] } : {}),
    },
  }) };
  const marker: Message['content'][number] = { type: 'text', text: notice };
  let size = bytes(projected) + bytes(marker);
  let remaining = messageBytes - size - 2;
  for (const original of message.content) {
    if (remaining < 256) break;
    let part = original;
    if (part.type === 'tool_call' && bytes(part.arguments) > LIMITS.structuredBytes) part = { ...part, arguments: omitted };
    if (part.type === 'tool_result' && part.details !== undefined && bytes(part.details) > LIMITS.structuredBytes) part = { ...part, details: omitted };
    let partSize = bytes(part);
    if (partSize + 1 > remaining) {
      if (part.type === 'text' || part.type === 'thinking' || part.type === 'tool_result') {
        const overhead = bytes({ ...part, text: '' });
        part = { ...part, text: encodedPrefix(part.text, remaining - overhead - 1) };
      } else if (part.type === 'tool_call') part = { ...part, arguments: omitted };
      else part = { type: 'text', text: '[Image omitted from display.]' };
      partSize = bytes(part);
    }
    const added = partSize + 1;
    if (added > remaining) break;
    projected.content.push(part);
    remaining -= added; size += added;
  }
  projected.content.push(marker);
  measured.set(projected, size);
  return projected;
}

function escapedUnitBytes(code: number): number {
  if (code === 0x22 || code === 0x5c || code === 8 || code === 9 || code === 10 || code === 12 || code === 13) return 2;
  if (code < 0x20 || code >= 0xd800 && code <= 0xdfff) return 6;
  return code < 0x80 ? 1 : code < 0x800 ? 2 : 3;
}

/** @internal */
export function jsonStringBytes(text: string): number {
  let size = 2;
  for (let index = 0; index < text.length; index++) {
    const code = text.charCodeAt(index); const next = text.charCodeAt(index + 1);
    if (code >= 0xd800 && code <= 0xdbff && next >= 0xdc00 && next <= 0xdfff) { size += 4; index++; }
    else size += escapedUnitBytes(code);
  }
  return size;
}

export function jsonStringPrefix(text: string, budget: number, dropTrailingHighSurrogate = false): string {
  if (!(budget >= 0)) return '';
  let size = 0; let end = 0; let split = 0;
  while (end < text.length) {
    const code = text.charCodeAt(end); const next = text.charCodeAt(end + 1);
    const pair = code >= 0xd800 && code <= 0xdbff && next >= 0xdc00 && next <= 0xdfff;
    const width = pair ? 4 : escapedUnitBytes(code);
    if (size + width > budget) break;
    if (pair && size + 6 > budget) split = end + 1;
    size += width; end += pair ? 2 : 1;
  }
  if (dropTrailingHighSurrogate) {
    // A bisected pair cost six escaped bytes in the original message search, even though the full pair costs four.
    if (split) {
      let low = 0; let high = text.length;
      while (low < high) {
        const middle = Math.ceil((low + high) / 2);
        if (middle === split) { end = split - 1; break; }
        if (middle <= end) low = middle; else high = middle - 1;
      }
    }
    const last = text.charCodeAt(end - 1);
    if (last >= 0xd800 && last <= 0xdbff) end--;
  }
  return text.slice(0, end);
}

/** @internal */
export function encodedPrefix(text: string, budget: number): string { return jsonStringPrefix(text, budget, true); }

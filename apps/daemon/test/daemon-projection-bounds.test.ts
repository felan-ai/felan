import { describe, expect, it } from 'vitest';
import { LIMITS, MESSAGE_DISPLAY_KEY, type Message, type SessionSnapshot } from '@felan-ai/session-protocol';
import { boundMessage, encodedPrefix as messagePrefix, jsonStringBytes, messageSize } from '../src/daemon/message-bounds.js';
import { boundSnapshot, encodedPrefix as snapshotPrefix, encodeHistoryCursor, SNAPSHOT_BYTE_BUDGET } from '../src/daemon/snapshot-bounds.js';

const messageBytes = LIMITS.pageBytes / 4;
const notice = '[Clipped for display; full content remains in the canonical transcript.]';
const omitted = { projectionNotice: notice };
const bytes = (value: unknown): number => Buffer.byteLength(JSON.stringify(value));

function random(seed: number): (limit: number) => number {
  return limit => { seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return seed % limit; };
}

const alphabet = ['a', 'Z', ' ', '漢', '界', 'é', 'e\u0301', '😀', '🧑‍💻', '\u0000', '\b', '\t', '\n', '\f', '\r', '\u001f', '"', '\\', '\ud800', '\udbff', '\udc00', '\udfff'];
function generatedString(next: (limit: number) => number, length = next(32)): string {
  return Array.from({ length }, () => next(4) ? alphabet[next(alphabet.length)]! : String.fromCharCode(next(0x10000))).join('');
}

function generatedMessage(next: (limit: number) => number, index: number, large: boolean): Message {
  const text = generatedString(next, 24);
  const repeated = large ? text.repeat(Math.ceil((messageBytes + next(100)) / (bytes(text) - 2))) : text;
  const detail = large && index % 3 === 0 ? { text: 'x'.repeat(LIMITS.structuredBytes + 1), [MESSAGE_DISPLAY_KEY]: { kind: 'tool', name: 'read', timestamp: 0 } }
    : { text: generatedString(next), nested: [null, true, index, { [generatedString(next)]: generatedString(next) }] };
  const parts: Message['content'] = [
    { type: 'text', text: repeated }, { type: 'thinking', text: repeated },
    { type: 'tool_call', id: 'call', name: 'read', arguments: detail },
    { type: 'tool_result', id: 'call', text: repeated, isError: false, details: detail },
    { type: 'image', mimeType: 'image/png', data: large ? 'AAAA'.repeat(messageBytes / 4) : 'AAAA' },
  ];
  const first = index % parts.length;
  return { id: `message-${index}`, entryId: `entry-${index}`, parentEntryId: `parent-${index}`, role: 'assistant', timestamp: index,
    content: [...parts.slice(first), ...parts.slice(0, first)], ...(index % 4 ? { details: detail } : {}) };
}

function generatedSnapshot(next: (limit: number) => number): SessionSnapshot {
  const entries = Array.from({ length: next(8) }, (_, index): Message => ({ id: `message-${index}`, entryId: `entry-${index}`,
    role: 'tool', timestamp: index, content: [{ type: 'tool_result', id: 'call', text: generatedString(next, next(64)), isError: false }],
    details: { [generatedString(next)]: generatedString(next) } }));
  return { session: 'session', root: 'session', revision: 1, cwd: '/fixture', title: generatedString(next), state: 'open', residency: 'warm',
    branch: 'branch', history: { revision: 1, branch: 'branch', entries, ...(next(2) ? { cursor: encodeHistoryCursor('session', 'older') } : {}) },
    model: { provider: 'fixture', id: 'model' }, thinking: 'off', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 },
    catalog: { tools: [], commands: [], models: [] }, queue: [], children: [], processes: [], interactions: [], presentation: [],
    activeStreams: [], completionOnlyStreams: [], tools: Array.from({ length: next(8) }, (_, index) => ({ id: `tool-${index}`, name: 'read', message: 'pending',
      state: (['running', 'completed', 'failed', 'interrupted'] as const)[next(4)]!, output: generatedString(next, next(128)), truncated: false,
      ...(next(2) ? { details: { text: generatedString(next, 64) } } : {}) })) };
}

describe('projection byte accounting equivalence', () => {
  it('matches JSON string bytes for every UTF-16 code unit and seeded mixed strings', () => {
    for (let code = 0; code <= 0xffff; code++) {
      const text = String.fromCharCode(code);
      expect(jsonStringBytes(text), `code unit ${code}`).toBe(bytes(text));
    }
    const next = random(0x71a5c0de);
    for (let index = 0; index < 2048; index++) {
      const text = generatedString(next, next(256));
      expect(jsonStringBytes(text), `string ${index}`).toBe(bytes(text));
    }
  });

  it('matches both original prefix searches for every byte budget of seeded strings', () => {
    const next = random(0x90b4d831);
    const strings = ['', ...alphabet, '😀a', 'a😀', '😀😀', 'a😀b', '\ud800\ud800\udc00', '\ud800a\udc00', 'a\ud800'];
    for (let index = 0; index < 512; index++) strings.push(generatedString(next, next(24)));
    for (const text of strings) {
      for (let budget = -1; budget <= bytes(text); budget++) {
        expect(messagePrefix(text, budget), `message ${JSON.stringify(text)} budget ${budget}`).toBe(referenceMessagePrefix(text, budget));
        expect(snapshotPrefix(text, budget), `snapshot ${JSON.stringify(text)} budget ${budget}`).toBe(referenceSnapshotPrefix(text, budget));
      }
      for (const budget of [NaN, Infinity, -Infinity, 0.5, 4.5]) {
        expect(messagePrefix(text, budget)).toBe(referenceMessagePrefix(text, budget));
        expect(snapshotPrefix(text, budget)).toBe(referenceSnapshotPrefix(text, budget));
      }
    }
  });

  it('keeps the original message split-pair decision and the different trailing-surrogate outputs', () => {
    expect(messagePrefix('😀', 4)).toBe('');
    expect(snapshotPrefix('😀', 4)).toBe('😀');
    expect(messagePrefix('a\ud800', 7)).toBe('a');
    expect(snapshotPrefix('a\ud800', 7)).toBe('a\ud800');
  });

  it('matches original message bounds and exact measured sizes for generated messages', () => {
    const next = random(0x103ff21a);
    // The reference implementation dominates this loop: 5 s on a developer machine, 16 s on a Linux runner and 24 s on a
    // Windows runner. The loop checks its own budget so a slow run reports how far it got.
    const started = performance.now();
    for (let index = 0; index < 80; index++) {
      expect(performance.now() - started, `compared ${index} of 80 generated messages`).toBeLessThan(100_000);
      const original = generatedMessage(next, index, index < 15);
      const before = JSON.stringify(original);
      const expected = referenceBoundMessage(original); const actual = boundMessage(original);
      expect(JSON.stringify(actual), `message ${index}`).toBe(JSON.stringify(expected));
      expect(messageSize(actual), `message ${index} size`).toBe(bytes(actual));
      expect(JSON.stringify(original)).toBe(before);
    }
    for (const offset of [-1, 0, 1]) {
      const original: Message = { id: 'boundary', entryId: 'boundary', role: 'user', content: [{ type: 'text', text: '' }], timestamp: 0 };
      original.content[0] = { type: 'text', text: 'x'.repeat(messageBytes - bytes(original) + offset) };
      const actual = boundMessage(original);
      expect(JSON.stringify(actual)).toBe(JSON.stringify(referenceBoundMessage(original)));
      expect(messageSize(actual)).toBe(bytes(actual));
    }
  }, 120_000);

  it('matches original snapshot bounds with and without size hints at seeded budgets', () => {
    const next = random(0xf4a17c93);
    for (let index = 0; index < 256; index++) {
      const original = generatedSnapshot(next); const before = JSON.stringify(original); const size = bytes(original);
      const hints = original.history.entries.map(entry => bytes(entry));
      for (const budget of [1, size, size - 1, size + 1, next(size) + 1, next(size) + 1, SNAPSHOT_BYTE_BUDGET]) {
        const expected = JSON.stringify(referenceBoundSnapshot(original, budget));
        expect(JSON.stringify(boundSnapshot(original, budget)), `snapshot ${index} budget ${budget}`).toBe(expected);
        expect(JSON.stringify(boundSnapshot(original, budget, hints)), `hinted snapshot ${index} budget ${budget}`).toBe(expected);
      }
      expect(JSON.stringify(original)).toBe(before);
    }
  });

  it('rejects invalid hint counts and sizes instead of using an incorrect budget', () => {
    const original = generatedSnapshot(random(0x3451));
    const hints = original.history.entries.map(entry => bytes(entry));
    expect(() => boundSnapshot(original, undefined, [...hints, 1])).toThrow('Invalid history entry byte sizes.');
    for (const value of [-1, 0.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1]) {
      expect(() => boundSnapshot(original, undefined, hints.map(() => value))).toThrow('Invalid history entry byte sizes.');
    }
  });
});

function referenceBoundMessage(message: Message): Message {
  if (bytes(message) <= messageBytes) return message;
  const details = message.details;
  const projected: Message = { ...message, content: [], ...(details === undefined ? {} : {
    details: bytes(details) <= LIMITS.structuredBytes ? details : {
      ...omitted,
      ...(details && typeof details === 'object' && !Array.isArray(details) && MESSAGE_DISPLAY_KEY in details
        && bytes(details[MESSAGE_DISPLAY_KEY]) <= LIMITS.structuredBytes / 2 ? { [MESSAGE_DISPLAY_KEY]: details[MESSAGE_DISPLAY_KEY] } : {}),
    },
  }) };
  const marker: Message['content'][number] = { type: 'text', text: notice };
  let remaining = messageBytes - bytes(projected) - bytes(marker) - 2;
  for (const original of message.content) {
    if (remaining < 256) break;
    let part = original;
    if (part.type === 'tool_call' && bytes(part.arguments) > LIMITS.structuredBytes) part = { ...part, arguments: omitted };
    if (part.type === 'tool_result' && part.details !== undefined && bytes(part.details) > LIMITS.structuredBytes) part = { ...part, details: omitted };
    if (bytes(part) + 1 > remaining) {
      if (part.type === 'text' || part.type === 'thinking' || part.type === 'tool_result') {
        const overhead = bytes({ ...part, text: '' });
        part = { ...part, text: referenceMessagePrefix(part.text, remaining - overhead - 1) };
      } else if (part.type === 'tool_call') part = { ...part, arguments: omitted };
      else part = { type: 'text', text: '[Image omitted from display.]' };
    }
    const size = bytes(part) + 1;
    if (size > remaining) break;
    projected.content.push(part);
    remaining -= size;
  }
  projected.content.push(marker);
  return projected;
}

function referenceMessagePrefix(text: string, budget: number): string {
  let low = 0; let high = text.length;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (bytes(text.slice(0, middle)) - 2 <= budget) low = middle;
    else high = middle - 1;
  }
  const last = text.charCodeAt(low - 1);
  if (last >= 0xd800 && last <= 0xdbff) low--;
  return text.slice(0, low);
}

function referenceBoundSnapshot(snapshot: SessionSnapshot, budget = SNAPSHOT_BYTE_BUDGET): SessionSnapshot {
  if (!Number.isSafeInteger(budget) || budget < 1) throw new RangeError('Invalid snapshot byte budget.');
  let size = bytes(snapshot);
  if (size <= budget) return snapshot;
  const tools = [...snapshot.tools];
  let history = snapshot.history;

  for (let index = 0; index < tools.length && size > budget; index++) {
    const tool = tools[index]!;
    if (tool.state === 'running' || !tool.output) continue;
    const empty = { ...tool, output: '', truncated: true };
    const before = bytes(tool);
    const available = budget - size + before - bytes(empty);
    const trimmed = { ...empty, output: available > 0 ? referenceSnapshotPrefix(tool.output, available) : '' };
    tools[index] = trimmed;
    size += bytes(trimmed) - before;
  }

  if (size > budget && history.entries.length) {
    const outsideHistory = size - bytes(history);
    let entriesBytes = history.entries.reduce((sum, entry) => sum + bytes(entry), 0) + history.entries.length - 1;
    for (let removed = 1; removed <= snapshot.history.entries.length && size > budget; removed++) {
      const dropped = snapshot.history.entries[removed - 1]!;
      entriesBytes -= bytes(dropped) + (removed < snapshot.history.entries.length ? 1 : 0);
      history = { ...snapshot.history, entries: snapshot.history.entries.slice(removed), cursor: encodeHistoryCursor(snapshot.session, dropped.entryId) };
      size = outsideHistory + bytes({ ...history, entries: [] }) + entriesBytes;
    }
  }

  for (let index = 0; index < tools.length && size > budget;) {
    if (tools[index]!.state === 'running') { index++; continue; }
    size -= bytes(tools[index]) + (tools.length > 1 ? 1 : 0);
    tools.splice(index, 1);
  }

  return { ...snapshot, tools, history };
}

function referenceSnapshotPrefix(text: string, budget: number): string {
  const prefix = (end: number): string => {
    const last = text.charCodeAt(end - 1);
    const next = text.charCodeAt(end);
    return text.slice(0, last >= 0xd800 && last <= 0xdbff && next >= 0xdc00 && next <= 0xdfff ? end - 1 : end);
  };
  let low = 0; let high = text.length;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (bytes(prefix(middle)) - 2 <= budget) low = middle;
    else high = middle - 1;
  }
  return prefix(low);
}

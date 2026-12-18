import { Type } from 'typebox';
import { describe, expect, it } from 'vitest';
import * as protocol from '../src/index.js';
import {
  JsonValueSchema, LIMITS, PublishedTaskSchema, VoiceConfigSchema,
  parseClientEnvelope, parseHostPairingPollResponse, parseOperationResult, parseSchema, parseSessionEvent, parseStoredEventRow,
} from '../src/index.js';

// U+FE0F joins the character before it into one visible character, so a string can have more code points than visible characters.
const selector = '\uFE0F';
const heart = `\u2764${selector}`;
const invalid = expect.objectContaining({ code: 'invalid_request' });

describe('string length rules', () => {
  it('bounds an unknown event type in bytes on the wire and in stored rows', () => {
    const event = (type: string) => ({ v: 1, session: 's', rev: 1, change: { type } });
    const row = (type: string) => ({ schemaVersion: 1, session: 's', rev: 1, change: { type } });
    const longest = 'a'.repeat(LIMITS.commandBytes);
    expect(parseSessionEvent(event(longest)).change.type).toBe(longest);
    expect(parseStoredEventRow(row(longest)).change.type).toBe(longest);
    for (const type of [`${longest}${selector}`, `${'a'.repeat(LIMITS.commandBytes - 1)}${heart}`, '\u4F60'.repeat(Math.floor(LIMITS.commandBytes / 3) + 1)]) {
      expect(() => parseSessionEvent(event(type))).toThrow(invalid);
      expect(() => parseStoredEventRow(row(type))).toThrow(invalid);
    }
  });

  it('bounds a pairing credential in bytes', () => {
    const response = (credential: string) => ({ credential,
      host: { id: '123e4567-e89b-42d3-a456-426614174000', teamId: '123e4567-e89b-42d3-a456-426614174001', userId: '123e4567-e89b-42d3-a456-426614174002' } });
    expect(parseHostPairingPollResponse(response('a'.repeat(512))).credential).toHaveLength(512);
    expect(() => parseHostPairingPollResponse(response(`${'a'.repeat(512)}${selector}`))).toThrow(invalid);
    expect(() => parseHostPairingPollResponse(response(`${'a'.repeat(510)}${heart}`))).toThrow(invalid);
  });

  it('counts a published task title in code points', () => {
    const task = (title: string) => ({ id: 't', title, status: 'pending', blockedBy: [] });
    const accepted = ['a'.repeat(200), '\u{1F600}'.repeat(200), `${'a'.repeat(198)}${heart}`, '\u4F60'.repeat(200)];
    for (const title of accepted) expect(parseSchema(PublishedTaskSchema, task(title)).title).toBe(title);
    const rejected = ['a'.repeat(201), `${'a'.repeat(200)}${selector}`, `${'a'.repeat(199)}${heart}`, heart.repeat(101), `${'\u{1F600}'.repeat(200)}a`, `${'a'.repeat(199)}e\u0301`];
    for (const title of rejected) expect(() => parseSchema(PublishedTaskSchema, task(title))).toThrow(invalid);
  });

  it('takes the shape of a voice model from its pattern alone', () => {
    for (const model of ['a/b', `a/${selector}`, `${heart}/${heart}`]) expect(parseSchema(VoiceConfigSchema, { model }).model).toBe(model);
    for (const model of ['a', 'a/', '/b', 'a b/c']) expect(() => parseSchema(VoiceConfigSchema, { model })).toThrow(invalid);
  });
});

describe('arrays with holes', () => {
  const hole = (...items: string[]) => { const list = [...items, 'last']; delete list[items.length - 1]; return list; };

  it('rejects a hole where a typed item is required', () => {
    expect(parseOperationResult('queue.clear', { steering: ['valid'], followUp: [] })).toEqual({ steering: ['valid'], followUp: [] });
    for (const steering of [Array(1), hole('first'), ['first', 'second'].concat(Array(1))]) {
      expect(() => parseOperationResult('queue.clear', { steering, followUp: [] })).toThrow(invalid);
    }
    const hello = { clientVersion: 'test', protocol: 1, kind: 'headless', interactionKinds: Array(1), target: { kind: 'production' } };
    expect(parseClientEnvelope({ v: 1, id: 'hello', op: 'hello', params: { ...hello, interactionKinds: ['select'] } }).op).toBe('hello');
    expect(() => parseClientEnvelope({ v: 1, id: 'hello', op: 'hello', params: hello })).toThrow(invalid);
    expect(() => parseSchema(Type.Object({ rows: Type.Array(Type.Object({ tags: Type.Array(Type.String()) })) }), { rows: [{ tags: hole('a') }] })).toThrow(invalid);
  });

  it('still reads a hole as null inside free-form JSON next to a typed array', () => {
    const schema = Type.Object({ names: Type.Array(Type.String()), data: JsonValueSchema });
    expect(parseSchema(schema, { names: ['a'], data: { list: hole('first') } })).toEqual({ names: ['a'], data: { list: [null, 'last'] } });
    expect(() => parseSchema(schema, { names: hole('a'), data: {} })).toThrow(invalid);
  });

  it('does not select a union branch whose typed array has a hole', () => {
    const typed = Type.Object({ kind: Type.Literal('list'), items: Type.Array(Type.String()) });
    const loose = Type.Object({ kind: Type.Literal('list'), items: JsonValueSchema });
    expect(parseSchema(Type.Union([typed, loose]), { kind: 'list', items: hole('first') })).toEqual({ kind: 'list', items: [null, 'last'] });
    expect(parseSchema(Type.Object({ value: Type.Union([typed, loose]) }), { value: { kind: 'list', items: hole('first') } }))
      .toEqual({ value: { kind: 'list', items: [null, 'last'] } });
    expect(() => parseSchema(Type.Union([typed, Type.Object({ kind: Type.Literal('other') })]), { kind: 'list', items: hole('first') })).toThrow(invalid);
  });
});

describe('every protocol schema', () => {
  type Node = Record<string, unknown>;

  // True only when each character the pattern can consume comes from a literal or a positive class of printable ASCII, so
  // code units, code points and bytes are the same number for every string it admits.
  function admitsOnlyAscii(pattern: unknown): boolean {
    if (typeof pattern !== 'string' || !pattern.startsWith('^') || !pattern.endsWith('$') || /[^\x20-\x7e]/u.test(pattern)) return false;
    const withoutClasses = pattern.replace(/\[(?!\^)(?:\\.|[^\]\\])*\]/gu, '');
    return !/\[\^|\.|\\[sSwWDpPux]/u.test(withoutClasses.replace(/\\[.\\/]/gu, ''));
  }

  function stringSchemas(): Map<string, Node> {
    const found = new Map<string, Node>();
    const visited = new Set<unknown>();
    const walk = (value: unknown, at: string): void => {
      if (value === null || typeof value !== 'object' || visited.has(value)) return;
      visited.add(value);
      const node = value as Node;
      if (node.type === 'string' && (typeof node.maxLength === 'number' || typeof node.minLength === 'number')) found.set(at, node);
      for (const [key, child] of value instanceof Map ? value : Object.entries(node)) walk(child, `${at}.${String(key)}`);
    };
    for (const [name, value] of Object.entries(protocol)) walk(value, name);
    return found;
  }

  it('recognizes ASCII-only patterns conservatively', () => {
    expect(admitsOnlyAscii('^[a-z][a-z0-9._@-]*$')).toBe(true);
    expect(admitsOnlyAscii('^(?:\\d{4}|[+-]\\d{6})-\\d{2}Z$')).toBe(true);
    for (const pattern of ['^.+$', '^[^/]+$', '^\\S+$', '^a\\s$', '[a-z]+', '^[a-z\u00e9]+$', undefined]) expect(admitsOnlyAscii(pattern)).toBe(false);
  });

  it('leaves no string length decision to how the schema library counts characters', () => {
    const schemas = stringSchemas();
    expect(schemas.size).toBeGreaterThan(100);
    const offenders: string[] = [];
    for (const [at, node] of schemas) {
      if (admitsOnlyAscii(node.pattern)) continue;
      const maxBytes = node['x-maxBytes'];
      if (typeof node.maxLength === 'number' && typeof maxBytes !== 'number') offenders.push(`${at}: maxLength ${node.maxLength} without x-maxBytes`);
      if (typeof node.minLength === 'number' && node.minLength > 1 && node.minLength !== maxBytes) offenders.push(`${at}: minLength ${node.minLength} is neither 0, 1 nor the byte limit`);
    }
    expect(offenders, 'Use text(bytes) or add x-maxBytes, so parseSchema enforces the limit itself').toEqual([]);
  });
});

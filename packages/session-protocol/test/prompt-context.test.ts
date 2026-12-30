import { describe, expect, expectTypeOf, it } from 'vitest';
import { ClientKindSchema, MessageSchema, OriginSchema, parseClientEnvelope, parseSchema, parseSessionEvent, type ClientKind } from '../src/index.js';
import { message, request } from './fixtures.js';

describe('client kinds', () => {
  it('reads the voice client and takes a kind it does not know as headless', () => {
    expectTypeOf<ClientKind>().toEqualTypeOf<'tui' | 'acp' | 'headless' | 'voice'>();
    expect(parseSchema(ClientKindSchema, 'voice')).toBe('voice');
    expect(parseSchema(ClientKindSchema, 'watch')).toBe('headless');
    expect(parseClientEnvelope(request('hello', { ...request('hello').params, kind: 'watch' })).params).toMatchObject({ kind: 'headless' });
  });

  it.each(['', 'Voice', 'two words', 'x'.repeat(65), 7])('rejects %j as a client kind', kind => {
    expect(() => parseSchema(ClientKindSchema, kind)).toThrow();
  });

  it('keeps the other origins apart from a client of an unknown kind', () => {
    expect(parseSchema(OriginSchema, { kind: 'watch', attachment: 'a' })).toEqual({ kind: 'headless', attachment: 'a' });
    expect(parseSchema(OriginSchema, { kind: 'web', user: 'u', command: 'c' })).toEqual({ kind: 'web', user: 'u', command: 'c' });
    expect(parseSchema(OriginSchema, { kind: 'automation', source: 'cron' })).toEqual({ kind: 'automation', source: 'cron' });
    expect(() => parseSchema(OriginSchema, { kind: 'watch' })).toThrow();
  });

  it('reads a message from a client of an unknown kind inside a session event', () => {
    const event = parseSessionEvent({ v: 1, session: 'session', rev: 1,
      change: { type: 'message.completed', message: { ...message, role: 'user', origin: { kind: 'watch', attachment: 'a' } } } });
    expect(event.change).toMatchObject({ message: { origin: { kind: 'headless', attachment: 'a' } } });
  });
});

describe('prompt context', () => {
  const context = { from: 'voice', text: 'Said on a call.' };

  it.each(['prompt', 'steer', 'follow_up'] as const)('carries context on %s', op => {
    expect(parseClientEnvelope(request(op, { text: 'Check the build.', context })).params).toEqual({ text: 'Check the build.', context });
  });

  it.each([{ from: 'voice' }, { text: 'Said on a call.' }, { from: 'voice', text: '' }, { from: 'Voice Call', text: 'x' }, 'Said on a call.'])(
    'rejects the context %j', invalid => {
      expect(() => parseClientEnvelope(request('prompt', { text: 'Check the build.', context: invalid }))).toThrow();
    });

  it('keeps context on a message and on a queued prompt', () => {
    const user = { ...message, role: 'user' as const, context };
    expect(parseSchema(MessageSchema, user).context).toEqual(context);
    expect(parseSessionEvent({ v: 1, session: 'session', rev: 2, change: { type: 'queue.updated',
      queue: [{ id: 'item', kind: 'steer', prompt: { text: 'Next', context }, origin: { kind: 'voice', attachment: 'a' } }] } }).change)
      .toMatchObject({ queue: [{ prompt: { context }, origin: { kind: 'voice' } }] });
  });
});

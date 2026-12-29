import { describe, expect, expectTypeOf, it } from 'vitest';
import {
  VOICE_FEATURES, commandFrame, levelFrame, parseCommandFrame, parseLevelFrame, parseStatusFrame, statusFrame,
  type VoiceCommand, type VoiceLevel, type VoiceStatus,
} from '../src/index.js';
import { INITIAL, UPDATE } from './fixtures.js';

const read = (status: unknown) => parseStatusFrame({ type: 'status', status }, VOICE_FEATURES);

describe('voice status validation', () => {
  it('round-trips the initial snapshot and a full status', () => {
    for (const status of [INITIAL, UPDATE]) expect(parseStatusFrame(statusFrame(status, VOICE_FEATURES), VOICE_FEATURES)).toEqual(status);
  });

  it('defaults absent update delivery and language choices', () => {
    const { updates: _, ...settings } = UPDATE.settings!;
    const { languages: __, ...choices } = UPDATE.choices!;
    expect(read({ ...UPDATE, settings, choices })).toEqual({
      ...UPDATE, settings: { ...settings, updates: 'immediate' }, choices: { ...choices, languages: [] },
    });
    for (const updates of ['later', false, null]) expect(read({ ...UPDATE, settings: { ...settings, updates } })).toBeUndefined();
  });

  it('filters non-shared fields and rejects them on input', () => {
    const { settings: _, choices: __, ...base } = UPDATE;
    const frame = statusFrame(UPDATE, ['window']);
    expect(frame).toEqual({ type: 'status', status: base });
    expect(parseStatusFrame(frame, ['window'])).toEqual(base);
    expect(parseStatusFrame({ type: 'status', status: UPDATE }, ['window'])).toBeUndefined();
    expect(statusFrame(UPDATE, ['language', 'updates'])).toEqual({ type: 'status', status: base });
    expect(parseStatusFrame({ ...frame, extra: true }, ['window'])).toBeUndefined();
  });

  it('round-trips every feature combination with only client-side defaults restored', () => {
    for (let mask = 0; mask < 1 << VOICE_FEATURES.length; mask++) {
      const features = VOICE_FEATURES.filter((_, index) => mask & (1 << index));
      const frame = statusFrame(UPDATE, features);
      const result = parseStatusFrame(frame, features)!;
      expect(result).toBeDefined();
      if (!features.includes('settings')) {
        expect(result).not.toHaveProperty('settings');
        expect(result).not.toHaveProperty('choices');
      } else {
        expect(result.settings?.updates).toBe(features.includes('updates') ? 'after-you-speak' : 'immediate');
        expect(result.settings?.language).toBe(features.includes('language') ? 'bg' : undefined);
        expect(result.choices?.languages).toEqual(features.includes('language') ? UPDATE.choices!.languages : []);
        if (!features.includes('language')) {
          expect(frame.status.settings).not.toHaveProperty('language');
          expect(frame.status.choices).not.toHaveProperty('languages');
          expect(parseStatusFrame({ type: 'status', status: { ...frame.status, settings: { ...frame.status.settings, language: 'bg' } } }, features)).toBeUndefined();
          expect(parseStatusFrame({ type: 'status', status: { ...frame.status, choices: { ...frame.status.choices, languages: [] } } }, features)).toBeUndefined();
        }
        if (!features.includes('updates')) {
          expect(frame.status.settings).not.toHaveProperty('updates');
          expect(parseStatusFrame({ type: 'status', status: { ...frame.status, settings: { ...frame.status.settings, updates: 'immediate' } } }, features)).toBeUndefined();
        }
      }
    }
  });

  it.each([
    null, [], {}, { ...INITIAL, phase: 'paused' }, { ...INITIAL, mode: 'other' }, { ...INITIAL, micMuted: 'true' },
    { ...INITIAL, unknown: true }, { ...INITIAL, focus: null }, { ...INITIAL, notice: 1 }, { ...INITIAL, error: false },
    { ...INITIAL, sessions: null }, { ...INITIAL, captions: {} },
    { ...UPDATE, settings: { ...UPDATE.settings, language: 'Bulgarian' } },
    { ...UPDATE, settings: { ...UPDATE.settings, extra: true } },
    { ...UPDATE, settings: { provider: 'openai', model: 'test' } },
    { ...UPDATE, settings: { ...UPDATE.settings, voice: null } },
    { ...UPDATE, choices: { ...UPDATE.choices, models: [{ ...UPDATE.choices!.models[0], token: 'x' }] } },
    { ...UPDATE, choices: { models: [] , languages: [{ id: 'xx', label: 'Unknown' }] } },
    { ...UPDATE, choices: { models: [{ model: 'x', label: 'x', available: true, voices: [1] }], languages: [] } },
    { ...UPDATE, choices: { models: [{ model: 'x', label: 'x', available: 'yes', voices: [] }], languages: [] } },
    { ...INITIAL, sessions: [{ session: 'one', title: 'Session', state: 'closed' }] },
    { ...INITIAL, sessions: [{ session: 'one', title: 'Session', state: 'idle', extra: true }] },
    { ...INITIAL, captions: [{ id: 'one', text: 'Hi', speaker: 'other', final: true }] },
    { ...INITIAL, captions: [{ id: 'one', text: 'Hi', speaker: 'user', final: 'yes' }] },
    { ...INITIAL, captions: [{ id: 'one', text: 'Hi', speaker: 'user', final: true, extra: true }] },
  ])('rejects invalid status %# before encoding or parsing', status => {
    expect(read(status)).toBeUndefined();
    expect(() => statusFrame(status as VoiceStatus, VOICE_FEATURES)).toThrow('Invalid voice control status.');
    expect(() => statusFrame(status as VoiceStatus, [])).toThrow('Invalid voice control status.');
  });
});

describe('voice command validation', () => {
  it('keeps every command variant in the source and published return types', () => {
    type Frame = { readonly type: 'command'; readonly command: VoiceCommand };
    type BuiltCommandFrame = typeof import('@felan-ai/voice-protocol').commandFrame;
    expectTypeOf<ReturnType<typeof commandFrame>>().toEqualTypeOf<Frame>();
    expectTypeOf<ReturnType<BuiltCommandFrame>>().toEqualTypeOf<Frame>();
  });

  it('round-trips every command', () => {
    const commands: VoiceCommand[] = [
      { type: 'key', action: 'down' }, { type: 'key', action: 'up' }, { type: 'key', action: 'tap' }, { type: 'key', action: 'cancel' },
      { type: 'window', focused: true }, { type: 'window', focused: false },
      { type: 'call.start' }, { type: 'call.end' }, { type: 'mute', muted: true }, { type: 'mute', muted: false },
      { type: 'focus', session: 'one' }, { type: 'focus' },
      { type: 'settings', settings: { model: 'openai-codex/gpt-live', voice: null, key: 'f8', language: 'bg', updates: 'immediate' } },
      { type: 'settings', settings: { language: null } }, { type: 'shutdown' },
    ];
    for (const command of commands) expect(parseCommandFrame(commandFrame(command, VOICE_FEATURES), VOICE_FEATURES)).toEqual(command);
    expect(parseCommandFrame({ type: 'command', command: { type: 'shutdown' }, extra: true }, VOICE_FEATURES)).toBeUndefined();
  });

  it('gates commands and settings update fields on shared features', () => {
    const cases: { command: VoiceCommand; features: typeof VOICE_FEATURES[number][] }[] = [
      { command: { type: 'window', focused: true }, features: [] },
      { command: { type: 'mute', muted: true }, features: ['window', 'settings', 'language', 'updates', 'levels'] },
      { command: { type: 'settings', settings: { voice: null } }, features: ['language', 'updates'] },
      { command: { type: 'settings', settings: { key: 'f8' } }, features: ['language', 'updates'] },
      { command: { type: 'settings', settings: { language: 'bg' } }, features: ['settings'] },
      { command: { type: 'settings', settings: { language: null } }, features: ['settings'] },
      { command: { type: 'settings', settings: { updates: 'immediate' } }, features: ['settings'] },
    ];
    for (const { command, features } of cases) {
      expect(() => commandFrame(command, features)).toThrow(`The connected Felan Voice does not support this ${command.type} command.`);
      expect(parseCommandFrame({ type: 'command', command }, features)).toBeUndefined();
    }
    expect(parseCommandFrame(commandFrame({ type: 'mute', muted: true }, ['mute']), ['mute'])).toEqual({ type: 'mute', muted: true });
    const command = { type: 'settings', settings: { model: 'openai/test', voice: null, key: 'f8' } } as const;
    expect(parseCommandFrame(commandFrame(command, ['settings']), ['settings'])).toEqual(command);
    expect(parseCommandFrame(commandFrame({ type: 'call.end' }, []), [])).toEqual({ type: 'call.end' });
  });

  it('accepts settings keys up to 32 UTF-8 bytes and rejects malformed Unicode', () => {
    for (const key of ['', 'f8', 'a'.repeat(32), 'é'.repeat(16), '😀'.repeat(8)]) {
      const command = { type: 'settings', settings: { key } } as const;
      expect(parseCommandFrame(commandFrame(command, ['settings']), ['settings'])).toEqual(command);
    }
    for (const key of ['a'.repeat(33), 'é'.repeat(17), '😀'.repeat(9), '\ud800']) {
      const command = { type: 'settings', settings: { key } } as const;
      expect(parseCommandFrame({ type: 'command', command }, ['settings'])).toBeUndefined();
      expect(() => commandFrame(command, ['settings'])).toThrow('Invalid voice control command.');
    }
  });

  it.each([
    null, [], {}, { type: 'other' }, { type: 'key', action: false }, { type: 'key', action: 'hold' },
    { type: 'call.end', session: 'one' }, { type: 'focus', session: 1 },
    { type: 'mute' }, { type: 'mute', muted: 1 }, { type: 'mute', muted: true, session: 'one' },
    { type: 'window' }, { type: 'window', focused: 'true' }, { type: 'window', focused: true, session: 'one' },
    ...[{}, { language: 'xx' }, { voice: 3 }, { updates: 'later' }, { key: null }, { key: 8 }, { model: null }]
      .map(settings => ({ type: 'settings', settings })),
  ])('rejects invalid command %# before encoding or parsing', command => {
    expect(parseCommandFrame({ type: 'command', command }, VOICE_FEATURES)).toBeUndefined();
    expect(() => commandFrame(command as VoiceCommand, VOICE_FEATURES)).toThrow('Invalid voice control command.');
  });
});

describe('voice level validation', () => {
  it('round-trips levels from silence to full scale', () => {
    for (const level of [{ input: 0, output: 0 }, { input: 0.25, output: 1 }]) {
      expect(levelFrame(level)).toEqual({ type: 'level', ...level });
      expect(parseLevelFrame(levelFrame(level))).toEqual(level);
    }
  });

  it.each([
    {}, { input: 0 }, { input: 0, output: '1' }, { input: null, output: 0 }, { input: -0.1, output: 0 }, { input: 0, output: 1.1 },
    { input: NaN, output: 0 }, { input: 0, output: Infinity },
  ])('rejects invalid level %# before encoding or parsing', level => {
    expect(parseLevelFrame({ type: 'level', ...level })).toBeUndefined();
    expect(() => levelFrame(level as VoiceLevel)).toThrow('Invalid voice control level.');
  });

  it('is a separate frame that never parses as a status', () => {
    expect(parseLevelFrame({ type: 'level', input: 0, output: 0, muted: true })).toBeUndefined();
    expect(parseLevelFrame(statusFrame(INITIAL, VOICE_FEATURES))).toBeUndefined();
    expect(parseStatusFrame(levelFrame({ input: 0, output: 0 }), VOICE_FEATURES)).toBeUndefined();
  });
});

describe('feature set schemas', () => {
  it('builds one schema per feature set, whatever the order', async () => {
    const { commandFrameSchema, statusFrameSchema } = await import('../src/schemas.js');
    expect(statusFrameSchema(['settings', 'window'])).toBe(statusFrameSchema(['window', 'settings']));
    expect(commandFrameSchema(['updates', 'language', 'settings'])).toBe(commandFrameSchema(['settings', 'language', 'updates']));
    expect(statusFrameSchema(['window'])).not.toBe(statusFrameSchema(['window', 'settings']));
  });
});

import { expect, it } from 'vitest';
import { sameVoiceSession, voiceSessionKey, voiceSessionRef } from '../src/contracts.js';

it('identifies a session by its ID alone', () => {
  const work = voiceSessionRef('work');
  expect(work).toEqual({ session: 'work' });
  expect(voiceSessionKey(work)).toBe(voiceSessionKey({ session: 'work' }));
  expect(voiceSessionKey(work)).not.toBe(voiceSessionKey(voiceSessionRef('other')));
  expect(sameVoiceSession(work, voiceSessionRef('work'))).toBe(true);
  expect(sameVoiceSession(work, voiceSessionRef('other'))).toBe(false);
  expect(sameVoiceSession(work, undefined)).toBe(false);
  expect(sameVoiceSession(undefined, undefined)).toBe(true);
});

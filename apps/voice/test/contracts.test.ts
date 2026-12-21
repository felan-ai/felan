import { expect, it } from 'vitest';
import { LOCAL_HOST, localVoiceSession, sameVoiceSession, voiceSessionKey } from '../src/contracts.js';

it('keys refs by host and session without delimiter collisions', () => {
  const local = localVoiceSession('work');
  expect(local).toEqual({ host: LOCAL_HOST, session: 'work' });
  expect(voiceSessionKey(local)).toBe(voiceSessionKey({ session: 'work', host: LOCAL_HOST }));
  expect(voiceSessionKey(local)).not.toBe(voiceSessionKey({ host: 'remote', session: 'work' }));
  expect(voiceSessionKey({ host: 'a:b', session: 'c' })).not.toBe(voiceSessionKey({ host: 'a', session: 'b:c' }));
  expect(sameVoiceSession(local, localVoiceSession('work'))).toBe(true);
  expect(sameVoiceSession(local, { host: 'remote', session: 'work' })).toBe(false);
  expect(sameVoiceSession(local, localVoiceSession('other'))).toBe(false);
  expect(sameVoiceSession(local, undefined)).toBe(false);
  expect(sameVoiceSession(undefined, undefined)).toBe(true);
});

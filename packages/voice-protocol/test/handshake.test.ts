import { describe, expect, it } from 'vitest';
import {
  VOICE_FEATURES, VOICE_PROTOCOL, VOICE_PROTOCOLS, clientHello, engineGreeting, engineHello, legacyClientHello,
  legacyFeatures, mismatchFrame, parseClientHello, parseEngineGreeting, parseEngineHello, sharedFeatures,
} from '../src/index.js';

describe('voice handshake', () => {
  it('keeps the first engine frame identical to the legacy greeting', () => {
    expect(VOICE_PROTOCOL).toBe(2);
    expect(VOICE_PROTOCOLS).toEqual([1, 2]);
    expect(engineGreeting('x')).toEqual({ type: 'hello', protocol: 1, build: 'x-window' });
    expect(engineGreeting('x-window')).toEqual(engineGreeting('x'));
    expect(parseEngineGreeting(engineGreeting('x'))).toEqual({ protocol: 1, build: 'x-window' });
    expect(() => engineGreeting('x'.repeat(250))).toThrow();
  });

  it('accepts a future greeting with any integer major and extra fields', () => {
    for (const protocol of [-1, 0, 1, 2, 3]) {
      expect(parseEngineGreeting({ type: 'hello', protocol, features: ['future'], future: true })).toEqual({ protocol });
    }
    for (const protocol of [1.5, '2', null, NaN, Infinity]) expect(parseEngineGreeting({ type: 'hello', protocol })).toBeUndefined();
    expect(parseEngineGreeting({ type: 'other', protocol: 1 })).toBeUndefined();
  });

  it('accepts the Mac hello and the legacy hello without a build', () => {
    const mac = { type: 'hello', protocol: 1, build: 'felan-mac/1.2.3' };
    expect(legacyClientHello('felan-mac/1.2.3')).toEqual(mac);
    expect(parseClientHello(mac)).toEqual({ protocol: 1, build: mac.build });
    expect(parseClientHello(legacyClientHello())).toEqual({ protocol: 1 });
    expect(parseClientHello(legacyClientHello('x'.repeat(256)))).toEqual({ protocol: 1, build: 'x'.repeat(256) });
    expect(parseClientHello({ ...mac, build: 'x'.repeat(257) })).toBeUndefined();
    expect(parseClientHello({ ...mac, build: 1 })).toBeUndefined();
    expect(parseClientHello({ ...mac, features: [] })).toBeUndefined();
    expect(() => legacyClientHello('x'.repeat(257))).toThrow();
  });

  it.each(['😀', 'a\u0301'])('counts UTF-16 code units rather than graphemes for %s', character => {
    const build = character.repeat(128);
    expect(build.length).toBe(256);
    expect(parseClientHello(legacyClientHello(build))).toEqual({ protocol: 1, build });
    expect(parseEngineGreeting({ type: 'hello', protocol: 1, build })).toEqual({ protocol: 1, build });
    expect(parseClientHello({ type: 'hello', protocol: 1, build: build + 'x' })).toBeUndefined();
    expect(parseEngineGreeting({ type: 'hello', protocol: 1, build: build + 'x' })).toBeUndefined();
    expect(() => legacyClientHello(build + 'x')).toThrow();
    expect(engineGreeting(character.repeat(124) + 'a').build.length).toBe(256);
    expect(() => engineGreeting(character.repeat(125))).toThrow();

    const options = { version: build, build, features: VOICE_FEATURES };
    expect(parseEngineHello(engineHello(options))).toEqual({ protocol: 2, ...options });
    for (const field of ['version', 'build'] as const) {
      expect(() => engineHello({ ...options, [field]: build + 'x' })).toThrow();
      expect(parseEngineHello({ type: 'hello', protocol: 2, ...options, [field]: build + 'x' })).toBeUndefined();
    }
    const hello = { type: 'hello', protocol: 2, features: [character.repeat(32)] };
    expect(parseClientHello(hello)).toEqual({ protocol: 2, features: [] });
    expect(parseClientHello({ ...hello, features: [character.repeat(33)] })).toBeUndefined();
    expect(parseEngineHello({ ...hello, version: '0.1.0', build: 'x', features: [character.repeat(33)] })).toBeUndefined();
  });

  it('ignores unknown features and normalizes shared features in canonical order', () => {
    const features = ['future', 'updates', 'settings', 'window', 'window'];
    expect(parseClientHello({ type: 'hello', protocol: 2, features })).toEqual({ protocol: 2, features: ['window', 'settings', 'updates'] });
    expect(clientHello(['updates', 'window', 'window'])).toEqual({ type: 'hello', protocol: 2, features: ['window', 'updates'] });
    expect(sharedFeatures(features, ['updates', 'language', 'window', 'future'])).toEqual(['window', 'updates']);
    expect(legacyFeatures()).toEqual(['settings', 'language', 'updates']);
    expect(legacyFeatures('x')).toEqual(legacyFeatures());
    expect(legacyFeatures('x-window')).toEqual(['window', 'settings', 'language', 'updates']);
    expect(legacyFeatures('x-window-extra')).toEqual(legacyFeatures());
  });

  it('round-trips the engine reply and ignores its unknown feature names', () => {
    const options = { version: '0.1.0', build: '0.1.0+123', features: VOICE_FEATURES };
    const frame = engineHello(options);
    expect(frame).toEqual({ type: 'hello', protocol: 2, ...options });
    expect(parseEngineHello(frame)).toEqual({ protocol: 2, ...options });
    expect(parseEngineHello({ ...frame, features: ['future', 'language', 'settings'] }))
      .toEqual({ protocol: 2, version: options.version, build: options.build, features: ['settings', 'language'] });
    expect(parseEngineHello(engineGreeting('x'))).toBeUndefined();
    expect(parseEngineHello({ ...frame, extra: true })).toBeUndefined();
    expect(parseEngineHello({ ...frame, version: 1 })).toBeUndefined();
    expect(parseEngineHello({ ...frame, build: 'x'.repeat(257) })).toBeUndefined();
    expect(() => engineHello({ ...options, version: 'x'.repeat(257) })).toThrow();
  });

  it('reports an unsupported major and round-trips the mismatch', () => {
    expect(parseClientHello({ type: 'hello', protocol: 3, features: ['future'], future: true })).toEqual({ protocol: 3, unsupported: true });
    expect(mismatchFrame(VOICE_PROTOCOLS)).toEqual({ type: 'mismatch', supported: [1, 2] });
    expect(parseEngineHello(mismatchFrame(VOICE_PROTOCOLS))).toEqual({ mismatch: true, supported: [1, 2] });
    expect(parseEngineHello({ type: 'mismatch', supported: [1.5] })).toBeUndefined();
    expect(parseEngineHello({ type: 'mismatch', supported: [1, 2], extra: true })).toBeUndefined();
    expect(() => mismatchFrame([1.5])).toThrow();
  });

  it('bounds feature lists and rejects malformed or extra hello fields', () => {
    const valid = { type: 'hello', protocol: 2, features: Array<string>(64).fill('x'.repeat(64)) };
    expect(parseClientHello(valid)).toEqual({ protocol: 2, features: [] });
    expect(parseEngineHello({ ...valid, version: '0.1.0', build: 'x' })).toEqual({ protocol: 2, version: '0.1.0', build: 'x', features: [] });
    for (const features of [undefined, null, {}, [1], ['x'.repeat(65)], Array<string>(65).fill('window')]) {
      expect(parseClientHello({ ...valid, features })).toBeUndefined();
      expect(parseEngineHello({ ...valid, version: '0.1.0', build: 'x', features })).toBeUndefined();
    }
    expect(parseClientHello({ ...valid, extra: true })).toBeUndefined();
    for (const value of [null, [], {}, { type: 'hello' }, { type: 'other', protocol: 3 }]) expect(parseClientHello(value)).toBeUndefined();
    expect(() => clientHello(Array(65).fill('window'))).toThrow();
  });
});

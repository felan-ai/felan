import { Value } from 'typebox/value';
import { sharedFeatures, VOICE_FEATURES, VOICE_PROTOCOL, type VoiceFeature } from './features.js';
import { VOICE_PROTOCOL_SCHEMAS as schemas } from './schemas.js';

const fitsBuild = (value: string | undefined) => value === undefined || value.length <= 256;
const fitsFeatures = (features: readonly string[]) => features.every(feature => feature.length <= 64);

/**
 * The engine speaks first with a protocol 1 greeting and a build ending in -window.
 * A protocol 1 client answers with its legacy hello, then receives the initial status directly.
 * A protocol 2 client answers with its features, then receives the engine hello and initial status.
 * For any other integer major, the engine sends a mismatch and closes the connection.
 * Keep the first frame unchanged while protocol 1 clients require it. An existing suffix is not repeated.
 */
export function engineGreeting(build: string) {
  const frame = { type: 'hello', protocol: 1, build: build.endsWith('-window') ? build : `${build}-window` } as const;
  if (!Value.Check(schemas.legacyClientHello, frame) || !fitsBuild(frame.build)) throw new Error('Invalid voice engine greeting.');
  return frame;
}

/**
 * Protocol 2 clients accept any integer greeting major before sending their hello.
 * Extra greeting fields are ignored so a later engine can change its greeting.
 * @see engineGreeting for the full exchange, including the legacy and mismatch paths.
 */
export function parseEngineGreeting(value: unknown): { protocol: number; build?: string } | undefined {
  if (!Value.Check(schemas.greeting, value) || !fitsBuild(value.build)) return undefined;
  return { protocol: value.protocol, ...(value.build === undefined ? {} : { build: value.build }) };
}

/**
 * After the greeting, send this hello and await the engine's protocol 2 hello, then its initial status.
 * @see engineGreeting for the legacy and mismatch paths.
 */
export function clientHello(features: readonly VoiceFeature[]) {
  const frame = { type: 'hello', protocol: VOICE_PROTOCOL, features: [...features] } as const;
  if (!Value.Check(schemas.clientHello, frame) || !fitsFeatures(frame.features)) throw new Error('Invalid voice client hello.');
  return { ...frame, features: sharedFeatures(VOICE_FEATURES, features) };
}

/**
 * After the greeting, a legacy client sends this hello and receives the initial status without another hello.
 * @see engineGreeting for the full exchange.
 */
export function legacyClientHello(build?: string) {
  const frame = { type: 'hello', protocol: 1, ...(build === undefined ? {} : { build }) } as const;
  if (!Value.Check(schemas.legacyClientHello, frame) || !fitsBuild(frame.build)) throw new Error('Invalid legacy voice client hello.');
  return frame;
}

/**
 * The engine reads the client's answer to its greeting. Unknown feature names are ignored.
 * Grant protocol 1 clients the `legacyFeatures` of the greeting's build. Send a mismatch and close for an unsupported integer major.
 * @see engineGreeting for the full exchange.
 */
export function parseClientHello(value: unknown):
  | { protocol: 1; build?: string }
  | { protocol: 2; features: VoiceFeature[] }
  | { protocol: number; unsupported: true }
  | undefined {
  if (!Value.Check(schemas.greeting, value) || !fitsBuild(value.build)) return undefined;
  if (value.protocol === 1) {
    if (!Value.Check(schemas.legacyClientHello, value)) return undefined;
    return { protocol: 1, ...(value.build === undefined ? {} : { build: value.build }) };
  }
  if (value.protocol === 2) {
    if (!Value.Check(schemas.clientHello, value) || !fitsFeatures(value.features)) return undefined;
    return { protocol: 2, features: sharedFeatures(VOICE_FEATURES, value.features) };
  }
  return { protocol: value.protocol, unsupported: true };
}

/**
 * Answer a protocol 2 client hello with the app version, build and engine features, then send the initial status.
 * Protocol 1 clients receive the status directly, without this frame.
 * @see engineGreeting for the full exchange.
 */
export function engineHello(options: { readonly version: string; readonly build: string; readonly features: readonly VoiceFeature[] }) {
  const frame = { type: 'hello', protocol: VOICE_PROTOCOL, ...options, features: [...options.features] } as const;
  if (!Value.Check(schemas.engineHello, frame) || !fitsBuild(frame.version) || !fitsBuild(frame.build) || !fitsFeatures(frame.features)) {
    throw new Error('Invalid voice engine hello.');
  }
  return { ...frame, features: sharedFeatures(VOICE_FEATURES, options.features) };
}

/**
 * A protocol 2 client reads this reply after sending its hello, before the initial status.
 * On mismatch the engine closes the connection. Unknown feature names are ignored.
 * @see engineGreeting for the full exchange.
 */
export function parseEngineHello(value: unknown):
  | { protocol: 2; version: string; build: string; features: VoiceFeature[] }
  | { mismatch: true; supported: number[] }
  | undefined {
  if (Value.Check(schemas.mismatch, value)) return { mismatch: true, supported: [...value.supported] };
  if (!Value.Check(schemas.engineHello, value) || !fitsBuild(value.version) || !fitsBuild(value.build) || !fitsFeatures(value.features)) return undefined;
  return { protocol: 2, version: value.version, build: value.build, features: sharedFeatures(VOICE_FEATURES, value.features) };
}

/** Send this for an unsupported client major, then close. @see engineGreeting */
export function mismatchFrame(supported: readonly number[]) {
  const frame = { type: 'mismatch', supported: [...supported] } as const;
  if (!Value.Check(schemas.mismatch, frame)) throw new Error('Invalid voice protocol mismatch.');
  return frame;
}

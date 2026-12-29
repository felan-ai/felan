import { Type } from 'typebox';
import { VOICE_FEATURES, type VoiceFeature } from './features.js';
import { VOICE_LANGUAGES } from './languages.js';

const strict = { additionalProperties: false } as const;
// TypeBox counts graphemes. Legacy clients limit UTF-16 code units, which the handshake also checks.
const helloText = (maxLength: number) => Type.String({ maxLength, 'x-maxUtf16CodeUnits': maxLength });
const build = helloText(256);
const featureNames = Type.Array(helloText(64), { maxItems: 64 });
const language = Type.Enum(VOICE_LANGUAGES.map(item => item.id));
const updates = Type.Enum(['immediate', 'after-you-speak']);
const hello = { type: Type.Literal('hello') };

const greeting = Type.Object({ ...hello, protocol: Type.Integer(), build: Type.Optional(build) }, { additionalProperties: true });
const legacyClientHello = Type.Object({ ...hello, protocol: Type.Literal(1), build: Type.Optional(build) }, strict);
const clientHello = Type.Object({ ...hello, protocol: Type.Literal(2), features: featureNames }, strict);
const engineHello = Type.Object({
  ...hello, protocol: Type.Literal(2), version: helloText(256), build, features: featureNames,
}, strict);
const mismatch = Type.Object({ type: Type.Literal('mismatch'), supported: Type.Array(Type.Integer()) }, strict);
const level = Type.Number({ minimum: 0, maximum: 1 });
const levelFrame = Type.Object({ type: Type.Literal('level'), input: level, output: level }, strict);

function buildCommandFrameSchema(features: readonly VoiceFeature[]) {
  const command = Type.Union([
    Type.Object({ type: Type.Literal('key'), action: Type.Enum(['down', 'up', 'cancel', 'tap']) }, strict),
    Type.Object({ type: Type.Literal('call.start') }, strict),
    Type.Object({ type: Type.Literal('call.end') }, strict),
    Type.Object({ type: Type.Literal('focus'), session: Type.Optional(Type.String()) }, strict),
    ...(features.includes('window') ? [Type.Object({ type: Type.Literal('window'), focused: Type.Boolean() }, strict)] : []),
    ...(features.includes('mute') ? [Type.Object({ type: Type.Literal('mute'), muted: Type.Boolean() }, strict)] : []),
    ...(features.includes('settings') ? [Type.Object({
      type: Type.Literal('settings'),
      settings: Type.Object({
        model: Type.Optional(Type.String()), voice: Type.Optional(Type.Union([Type.String(), Type.Null()])),
        key: Type.Optional(Type.String({ minLength: 0, maxLength: 32, 'x-maxBytes': 32 })),
        ...(features.includes('language') ? { language: Type.Optional(Type.Union([language, Type.Null()])) } : {}),
        ...(features.includes('updates') ? { updates: Type.Optional(updates) } : {}),
      }, { ...strict, minProperties: 1 }),
    }, strict)] : []),
    Type.Object({ type: Type.Literal('shutdown') }, strict),
  ]);
  return Type.Object({ type: Type.Literal('command'), command }, strict);
}

function buildStatusFrameSchema(features: readonly VoiceFeature[]) {
  const settings = Type.Object({
    provider: Type.String(), model: Type.String(), key: Type.String(), voice: Type.Optional(Type.String()),
    ...(features.includes('language') ? { language: Type.Optional(language) } : {}),
    ...(features.includes('updates') ? { updates: Type.Optional(updates) } : {}),
  }, strict);
  const choices = Type.Object({
    models: Type.Array(Type.Object({
      model: Type.String(), label: Type.String(), available: Type.Boolean(), reason: Type.Optional(Type.String()),
      voices: Type.Array(Type.String()), defaultVoice: Type.Optional(Type.String()),
    }, strict)),
    ...(features.includes('language') ? {
      languages: Type.Optional(Type.Array(Type.Object({ id: language, label: Type.String() }, strict))),
    } : {}),
  }, strict);
  const status = Type.Object({
    phase: Type.Enum(['off', 'connecting', 'listening', 'speaking']), mode: Type.Enum(['idle', 'push-to-talk', 'call']),
    micMuted: Type.Boolean(), focus: Type.Optional(Type.String()), notice: Type.Optional(Type.String()), error: Type.Optional(Type.String()),
    ...(features.includes('settings') ? { settings: Type.Optional(settings), choices: Type.Optional(choices) } : {}),
    sessions: Type.Array(Type.Object({
      session: Type.String(), title: Type.String(), state: Type.Enum(['idle', 'working', 'waiting']), detail: Type.Optional(Type.String()),
    }, strict)),
    captions: Type.Array(Type.Object({
      id: Type.String(), speaker: Type.Enum(['user', 'felan', 'action']), text: Type.String(), final: Type.Boolean(),
    }, strict)),
  }, strict);
  return Type.Object({ type: Type.Literal('status'), status }, strict);
}

// The engine encodes a status for every caption update. Build each feature set's schema once; there are at most 64 sets.
function byFeatureSet<S>(build: (features: readonly VoiceFeature[]) => S): (features: readonly VoiceFeature[]) => S {
  const cache = new Map<string, S>();
  return features => {
    const known = VOICE_FEATURES.filter(feature => features.includes(feature));
    const key = known.join(',');
    let schema = cache.get(key);
    if (!schema) cache.set(key, schema = build(known));
    return schema;
  };
}

export const commandFrameSchema = byFeatureSet(buildCommandFrameSchema);
export const statusFrameSchema = byFeatureSet(buildStatusFrameSchema);

export const VOICE_PROTOCOL_SCHEMAS = {
  greeting, legacyClientHello, clientHello, engineHello, mismatch,
  commandFrame: commandFrameSchema(VOICE_FEATURES), statusFrame: statusFrameSchema(VOICE_FEATURES), levelFrame,
};

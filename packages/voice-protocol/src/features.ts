export const VOICE_PROTOCOL = 2;
export const VOICE_PROTOCOLS = [1, 2] as const;
export const VOICE_FEATURES = ['window', 'settings', 'language', 'updates', 'mute', 'levels'] as const;
export type VoiceFeature = typeof VOICE_FEATURES[number];

// Protocol 1 has no negotiation, so features added after it never belong here.
const LEGACY_FEATURES: readonly VoiceFeature[] = ['window', 'settings', 'language', 'updates'];

export function sharedFeatures(a: readonly string[], b: readonly string[]): VoiceFeature[] {
  return VOICE_FEATURES.filter(feature => a.includes(feature) && b.includes(feature));
}

/** The features of a protocol 1 connection. Both peers infer them from the build in the engine's greeting. */
export function legacyFeatures(build?: string): VoiceFeature[] {
  return LEGACY_FEATURES.filter(feature => feature !== 'window' || build?.endsWith('-window') === true);
}
